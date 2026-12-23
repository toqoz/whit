//! Synchronous write boundary shared by native command handles.
use crate::changes::{ChangeBus, Changes};
use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Arc, Condvar, Mutex, Weak},
    thread::{self, ThreadId},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Concurrency {
    Serial,
    Reject,
    Parallel,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CommandError<E> {
    Busy,
    Failed(E),
}

type Outcome<O, E> = Result<O, CommandError<E>>;
type Start<I, O, E> = dyn Fn(I) -> Option<Invocation<O, E>> + Send + Sync;
struct Writer<I, O, E> {
    bus: ChangeBus,
    mark: Mark<I>,
    write: Box<dyn Fn(I) -> Result<O, E> + Send + Sync>,
}
enum Mark<I> {
    All(fn(&mut Changes)),
    Scoped(fn(&mut Changes, &I)),
}
type LaneSelector<I> = Box<dyn Fn(&I) -> Arc<Lane> + Send + Sync>;

/// A standard admission policy, optionally partitioned by input key.
pub struct Policy<I> {
    concurrency: Concurrency,
    lane: LaneSelector<I>,
}

impl<I> From<Concurrency> for Policy<I> {
    fn from(concurrency: Concurrency) -> Self {
        let lane = Arc::new(Lane::default());
        Self {
            concurrency,
            lane: Box::new(move |_| lane.clone()),
        }
    }
}

impl Concurrency {
    /// Equal keys share a gate. Unused lanes are reclaimed on the next admission.
    pub fn by_key<I, K: Hash + Eq + Send + 'static>(
        self,
        key: impl Fn(&I) -> K + Send + Sync + 'static,
    ) -> Policy<I> {
        let lanes = Mutex::new(HashMap::<K, Weak<Lane>>::new());
        let lane = Box::new(move |input: &I| {
            let key = key(input);
            let mut lanes = lanes.lock().unwrap();
            lanes.retain(|_, lane| lane.strong_count() > 0);
            let slot = lanes.entry(key).or_default();
            slot.upgrade().unwrap_or_else(|| {
                let lane = Arc::new(Lane::default());
                *slot = Arc::downgrade(&lane);
                lane
            })
        });
        Policy {
            concurrency: self,
            lane,
        }
    }
}

/// One reusable operation. The writer must commit before returning success.
/// A successful begin is local admission only. It provides no durability.
pub struct Command<I, O, E>(Handler<I, O, E>);

enum Handler<I, O, E> {
    Standard(Policy<I>, Arc<Writer<I, O, E>>),
    Custom(Box<Start<I, O, E>>),
}

/// One accepted operation. Execution consumes it. Drop cancels unstarted work.
#[must_use = "execute the invocation, or drop it to cancel"]
pub struct Invocation<O, E> {
    run: Box<dyn FnOnce() -> Outcome<O, E> + Send>,
    // Drop captured work (including any permit) before running cleanup.
    release: Release,
}

#[derive(Default)]
struct Release(Option<Box<dyn FnOnce() + Send>>);

impl Drop for Release {
    fn drop(&mut self) {
        if let Some(finish) = self.0.take() {
            finish();
        }
    }
}

impl<O, E> Invocation<O, E> {
    pub fn new(run: impl FnOnce() -> Outcome<O, E> + Send + 'static) -> Self {
        Self {
            run: Box::new(run),
            release: Release::default(),
        }
    }

    /// Runs once after execution, on unwind, or when unstarted work is dropped.
    /// Keep it short, thread-safe and non-panicking.
    pub fn on_release(mut self, finish: impl FnOnce() + Send + 'static) -> Self {
        let previous = self.release.0.take();
        self.release.0 = Some(Box::new(move || {
            if let Some(f) = previous {
                f()
            }
            finish()
        }));
        self
    }

    pub fn execute(self) -> Outcome<O, E> {
        (self.run)()
    }
}

#[derive(Default)]
struct Tickets {
    next: u64,
    serving: u64,
    owner: Option<ThreadId>,
}
#[derive(Default)]
struct Lane {
    tickets: Mutex<Tickets>,
    ready: Condvar,
}

struct Permit(Arc<Lane>);
impl Drop for Permit {
    fn drop(&mut self) {
        let mut t = self.0.tickets.lock().unwrap();
        t.serving = t.serving.wrapping_add(1);
        t.owner = None;
        self.0.ready.notify_all();
    }
}
impl Lane {
    fn enter(self: Arc<Self>, policy: Concurrency) -> Option<Permit> {
        #[cfg(feature = "tracing")]
        let _wait = tracing::debug_span!(target: "whit_query", "command.gate").entered();
        let mut t = self.tickets.lock().unwrap();
        let caller = thread::current().id();
        if t.owner == Some(caller) || (policy == Concurrency::Reject && t.next != t.serving) {
            return None;
        }
        let ticket = t.next;
        t.next = t.next.wrapping_add(1);
        while ticket != t.serving {
            t = self.ready.wait(t).unwrap();
        }
        t.owner = (policy == Concurrency::Serial).then_some(caller);
        drop(t);
        Some(Permit(self))
    }
}

enum Admission {
    Parallel,
    Reject(Permit),
    Serial(Arc<Lane>),
}

impl Admission {
    fn acquire<I>(policy: &Policy<I>, input: &I) -> Option<Self> {
        match policy.concurrency {
            Concurrency::Parallel => Some(Self::Parallel),
            Concurrency::Reject => Some(Self::Reject(
                (policy.lane)(input).enter(Concurrency::Reject)?,
            )),
            Concurrency::Serial => Some(Self::Serial((policy.lane)(input))),
        }
    }

    fn run<I, O, E>(self, input: I, write: &Writer<I, O, E>) -> Outcome<O, E> {
        let _permit = match self {
            Self::Parallel => None,
            Self::Reject(permit) => Some(permit),
            Self::Serial(lane) => Some(lane.enter(Concurrency::Serial).ok_or(CommandError::Busy)?),
        };
        write.bus.commit(|changes| {
            match write.mark {
                Mark::All(mark) => mark(changes),
                Mark::Scoped(mark) => mark(changes, &input),
            }
            (write.write)(input).map_err(CommandError::Failed)
        })
    }
}

impl<I, O, E> Command<I, O, E> {
    pub fn new(
        bus: ChangeBus,
        policy: impl Into<Policy<I>>,
        mark: fn(&mut Changes),
        write: impl Fn(I) -> Result<O, E> + Send + Sync + 'static,
    ) -> Self {
        Self::standard(
            policy,
            Writer {
                bus,
                mark: Mark::All(mark),
                write: Box::new(write),
            },
        )
    }

    pub fn scoped(
        bus: ChangeBus,
        policy: impl Into<Policy<I>>,
        mark: fn(&mut Changes, &I),
        write: impl Fn(I) -> Result<O, E> + Send + Sync + 'static,
    ) -> Self {
        Self::standard(
            policy,
            Writer {
                bus,
                mark: Mark::Scoped(mark),
                write: Box::new(write),
            },
        )
    }

    fn standard(policy: impl Into<Policy<I>>, write: Writer<I, O, E>) -> Self {
        Self(Handler::Standard(policy.into(), Arc::new(write)))
    }

    /// The domain owns admission and publication. Capture inputs and claim the
    /// right to act in one short critical section. Return None to decline.
    pub fn from_begin(
        start: impl Fn(I) -> Option<Invocation<O, E>> + Send + Sync + 'static,
    ) -> Self {
        Self(Handler::Custom(Box::new(start)))
    }

    /// Capture input on the caller. Reject holds its key immediately, while
    /// Serial joins the FIFO on the executing worker. No write waits here.
    pub fn begin(&self, input: I) -> Option<Invocation<O, E>>
    where
        I: Send + 'static,
        O: 'static,
        E: 'static,
    {
        match &self.0 {
            Handler::Custom(start) => start(input),
            Handler::Standard(policy, write) => {
                let admission = Admission::acquire(policy, &input)?;
                let write = write.clone();
                Some(Invocation::new(move || admission.run(input, &write)))
            }
        }
    }

    /// Execute immediately without requiring owned, transferable input.
    pub fn execute(&self, input: I) -> Outcome<O, E> {
        match &self.0 {
            Handler::Custom(start) => start(input).ok_or(CommandError::Busy)?.execute(),
            Handler::Standard(policy, write) => Admission::acquire(policy, &input)
                .ok_or(CommandError::Busy)?
                .run(input, write),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        any::TypeId,
        sync::{Arc, Mutex, mpsc},
        time::Duration,
    };

    struct Products;
    struct Counts;

    #[test]
    fn only_successful_writes_notify_once_and_release_the_gate() {
        let bus = ChangeBus::default();
        let (tx, rx) = mpsc::channel();
        let _registration = bus.listen(
            &[TypeId::of::<Products>(), TypeId::of::<Counts>()],
            move || tx.send(()).unwrap(),
        );
        let command = Command::new(
            bus,
            Concurrency::Reject,
            |c| {
                c.mark::<Products>();
                c.mark::<Counts>();
            },
            |result: Result<u32, &str>| result,
        );
        assert_eq!(
            command.execute(Err("rollback")),
            Err(CommandError::Failed("rollback"))
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(command.execute(Ok(42)), Ok(42));
        assert_eq!(rx.try_recv(), Ok(()));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn overlapping_calls_obey_the_shared_handle_policy() {
        for policy in [Concurrency::Reject, Concurrency::Parallel] {
            let (started, ready) = mpsc::channel();
            let (release, wait) = mpsc::channel();
            let wait = Mutex::new(wait);
            let timeout = Duration::from_secs(5);
            let command = Arc::new(Command::new(
                ChangeBus::default(),
                policy,
                |_| {},
                move |block| {
                    if block {
                        started.send(()).unwrap();
                        wait.lock().unwrap().recv_timeout(timeout).unwrap();
                    }
                    Ok::<_, ()>(())
                },
            ));
            let other = command.clone();
            let thread = std::thread::spawn(move || other.execute(true));
            ready.recv_timeout(timeout).unwrap();
            let second = command.execute(false);
            release.send(()).unwrap();
            assert_eq!(thread.join().unwrap(), Ok(()));
            assert_eq!(
                second,
                if policy == Concurrency::Reject {
                    Err(CommandError::Busy)
                } else {
                    Ok(())
                }
            );
            assert_eq!(command.execute(false), Ok(()));
        }
    }
}

#[test]
fn serial_lanes_block_only_the_same_key_and_release_on_failure() {
    use std::{sync::mpsc, time::Duration};
    let (tx, rx) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let gate = Mutex::new(gate);
    let timeout = Duration::from_secs(4);
    let cmd = Command::new(
        ChangeBus::default(),
        Concurrency::Serial.by_key(|&(key, _)| key),
        |_| {},
        move |(key, n)| {
            tx.send((key, n)).unwrap();
            if n == 0 {
                gate.lock().unwrap().recv_timeout(timeout).unwrap();
                return Err(());
            }
            Ok(())
        },
    );
    std::thread::scope(|scope| {
        let first = scope.spawn(|| cmd.execute((1, 0)));
        assert_eq!(rx.recv_timeout(timeout).unwrap(), (1, 0));
        let second = scope.spawn(|| cmd.execute((1, 1)));
        assert_eq!(cmd.execute((2, 2)), Ok(()));
        assert_eq!(rx.recv_timeout(timeout).unwrap(), (2, 2));
        release.send(()).unwrap();
        assert_eq!(first.join().unwrap(), Err(CommandError::Failed(())));
        assert_eq!(second.join().unwrap(), Ok(()));
        assert_eq!(rx.recv_timeout(timeout).unwrap(), (1, 1));
    });
}
