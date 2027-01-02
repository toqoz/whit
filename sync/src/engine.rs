//! Sync for a host without threads, such as a Web worker: one future per
//! account that owns the [`Runner`] and the [`Driver`]. It follows the
//! rules of the thread-based [`Engine`](crate::Engine). Where that one
//! blocks a thread, this one awaits.
use crate::{
    Batch, Driver, Event, Failure, Instant, Job, JobKind, Next, Options, PullOutcome, Report,
    Runner, Step, StepFailure,
};
use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Poll, Waker};

/// How the engine waits for a time. On the Web this is `setTimeout`.
/// The engine stops waiting by itself when a request arrives, so the
/// future only has to resolve at `deadline` or later, and is dropped when
/// it is no longer needed.
pub trait Sleep {
    fn until(&self, deadline: Instant) -> impl Future<Output = ()>;
}

/// The application side of one account's sync, as [`Handler`](crate::Handler)
/// with steps that are awaited. The engine runs one step at a time.
pub trait AsyncHandler {
    /// Once per actual job, before any steps. Coalesced requests share it.
    fn started(&mut self, _kind: JobKind) {}

    /// Drain the outboxes. A job can have multiple push passes.
    fn push(&mut self, batch: &mut Batch) -> impl Future<Output = Result<(), Failure>>;

    /// Import remote changes, or defer the import based on the preceding pushes.
    fn pull(&mut self, batch: &Batch) -> impl Future<Output = Result<PullOutcome, Failure>>;

    /// Once per started job, after the driver has processed its result.
    fn finished(&mut self, _report: Report, _batch: &Batch) {}
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lifecycle {
    Running,
    Paused,
    /// A stop was asked for. The step in progress finishes, its job is
    /// reported, and nothing else starts.
    Stopping,
    /// The future of `run` has ended or was dropped. Nothing runs.
    Stopped,
}

impl Lifecycle {
    /// No further request is taken.
    fn ending(self) -> bool {
        matches!(self, Self::Stopping | Self::Stopped)
    }
}

enum Todo {
    Run(Job, JobKind),
    /// Until a request arrives, or until this time if that is sooner.
    Wait(Option<Instant>),
    End,
}

struct State {
    driver: Driver,
    lifecycle: Lifecycle,
    /// Counts requests, so a wait notices one that arrived before it began.
    requests: u64,
    waiting: Option<Waker>,
}

struct Shared {
    state: Mutex<State>,
    runner: Runner,
    options: Options,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Record a request and end the engine's wait. The waker is called
    /// outside the lock, since it may poll the engine at once.
    fn request(&self, change: impl FnOnce(&mut State, Instant)) {
        let mut state = self.lock();
        if state.lifecycle.ending() {
            return;
        }
        change(&mut state, self.options.clock.now());
        state.requests += 1;
        let waiting = state.waiting.take();
        drop(state);
        if let Some(waker) = waiting {
            waker.wake();
        }
    }

    /// What to do now, and the count of requests this answer has seen.
    fn next(&self) -> (Todo, u64) {
        let mut state = self.lock();
        let todo = match state.lifecycle {
            Lifecycle::Stopping | Lifecycle::Stopped => Todo::End,
            Lifecycle::Paused => Todo::Wait(None),
            Lifecycle::Running => match state.driver.poll(self.options.clock.now()) {
                Next::Push(job) => Todo::Run(job, JobKind::Push),
                Next::Sync(job) => Todo::Run(job, JobKind::Sync),
                Next::WaitUntil(deadline) => Todo::Wait(Some(deadline)),
                Next::Idle => Todo::Wait(None),
            },
        };
        (todo, state.requests)
    }

    fn send(&self, event: Event) {
        self.request(|state, now| state.driver.on_event(event, now));
    }

    /// Resolves at `deadline`, or as soon as a request follows `seen`.
    async fn wait(&self, seen: u64, deadline: Option<Instant>, sleep: &impl Sleep) {
        let mut timer = pin!(deadline.map(|deadline| sleep.until(deadline)));
        std::future::poll_fn(|context| {
            let mut state = self.lock();
            if state.requests != seen {
                return Poll::Ready(());
            }
            state.waiting = Some(context.waker().clone());
            drop(state);
            match timer.as_mut().as_pin_mut() {
                Some(timer) => timer.poll(context),
                None => Poll::Pending,
            }
        })
        .await;
    }
}

/// An account's sync before it runs. Create it before the store, so the
/// notice of new work reaches it from the first write.
///
/// The deadlines of failed deliveries and jobs live in memory. A new
/// engine starts with a push, which sends every request an earlier one
/// left frozen, as a new process does. Give the new engine's
/// [`waker`](Self::waker) to the store again: the store still holds the
/// one of the engine that is gone.
pub struct AsyncEngine {
    shared: Arc<Shared>,
}

impl Default for AsyncEngine {
    fn default() -> Self {
        Self::new(Options::default())
    }
}

impl AsyncEngine {
    /// The first job pushes, to recover work left by an earlier engine.
    pub fn new(options: Options) -> Self {
        let mut driver = Driver::new(options.backoff);
        driver.on_event(Event::Resumed, options.clock.now());
        let lifecycle = if options.start_paused {
            Lifecycle::Paused
        } else {
            Lifecycle::Running
        };
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    driver,
                    lifecycle,
                    requests: 0,
                    waiting: None,
                }),
                runner: Runner::with_clock(options.backoff, options.clock.clone()),
                options,
            }),
        }
    }

    /// Requests a push. Pass it to the store's notice of new work, such as
    /// [`Memory::on_scheduled`](crate::memory::Memory::on_scheduled).
    pub fn waker(&self) -> impl Fn() + Send + Sync + 'static {
        let handle = self.handle();
        move || handle.wake()
    }

    pub fn handle(&self) -> AsyncHandle {
        AsyncHandle(self.shared.clone())
    }

    /// Run the account's sync until [`AsyncHandle::stop`]. Spawn the
    /// future on the host's executor.
    ///
    /// A failed step ends its job, and the driver decides when the next
    /// one starts. A panic is not caught here: many hosts of this engine
    /// cannot unwind. Build a new engine after one, on the same store.
    /// Dropping the future ends the sync as a stop does, except that a
    /// step in progress is abandoned where it waits. The handles then
    /// report no job and ignore requests.
    pub async fn run(self, sleep: impl Sleep, mut handler: impl AsyncHandler) {
        let shared = &*self.shared;
        // However this future ends, nothing runs afterwards.
        let _ended = Ended(shared);
        loop {
            let (job, kind) = match shared.next() {
                (Todo::End, _) => return,
                (Todo::Run(job, kind), _) => (job, kind),
                (Todo::Wait(deadline), seen) => {
                    shared.wait(seen, deadline, &sleep).await;
                    continue;
                }
            };
            handler.started(kind);
            let (report, batch) = run_job(shared, kind, &mut handler).await;
            let now = shared.options.clock.now();
            shared
                .lock()
                .driver
                .on_event(Event::Completed(job, report), now);
            handler.finished(report, &batch);
        }
    }
}

/// Marks the engine as stopped when its future ends or is dropped, so
/// that no handle reports a job that nothing is running.
struct Ended<'a>(&'a Shared);

impl Drop for Ended<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.lifecycle = Lifecycle::Stopped;
        state.waiting = None;
    }
}

async fn run_job(
    shared: &Shared,
    kind: JobKind,
    handler: &mut impl AsyncHandler,
) -> (Report, Batch) {
    let mut run = shared.runner.start();
    // Only the engine starts its private runner.
    debug_assert!(run.owns());
    if let Some(limit) = shared.options.scan_limit {
        run.limit_scans(limit.get());
    }
    let mut pulled = false;
    let mut failure = None;
    loop {
        let next = match kind {
            JobKind::Sync => run.next_step(),
            JobKind::Push => run.next_push().map(Step::Push),
        };
        let Some(next) = next else { break };
        let phase = match next {
            Step::Push(_) => StepFailure::Push,
            Step::Pull(_) => StepFailure::Pull,
        };
        if shared.lock().lifecycle.ending() {
            failure = Some(phase(Failure::Interrupted));
            break;
        }
        let result = match next {
            Step::Push(batch) => handler.push(batch).await,
            Step::Pull(batch) => handler.pull(batch).await.map(|outcome| {
                pulled = outcome == PullOutcome::Committed;
            }),
        };
        if let Err(f) = result {
            failure = Some(phase(f));
            break;
        }
    }
    let report = Report {
        pulled,
        failure,
        ..Report::from_batch(&run.batch)
    };
    let batch = match failure {
        Some(failure) => run.fail(failure.failure()),
        None => std::mem::take(&mut run.batch),
    };
    (report, batch)
}

/// Requests work from an [`AsyncEngine`]. Each call only records the
/// request and never waits for a running job.
#[derive(Clone)]
pub struct AsyncHandle(Arc<Shared>);

impl AsyncHandle {
    /// Push now. The store's notice of new work does this. Call it also
    /// when another writer changes the same store.
    pub fn wake(&self) {
        self.0.send(Event::Scheduled);
    }

    /// Push, pull once, then push anything scheduled meanwhile. An explicit
    /// refresh gets one attempt even during an outage backoff.
    pub fn refresh(&self) {
        self.0.send(Event::Refresh);
    }

    /// New credentials are in place: resume after an authorization failure.
    pub fn authorized(&self) {
        self.0.send(Event::Authorized);
    }

    /// Start no new job, for example while every tab is hidden. A running
    /// job finishes. Requests are still recorded.
    pub fn pause(&self) {
        self.0
            .request(|state, _| state.lifecycle = Lifecycle::Paused);
    }

    /// Undo [`Self::pause`]. Also call it when a tab becomes visible or
    /// the network returns: it pushes now and makes every failed delivery
    /// and job due.
    pub fn resume(&self) {
        self.0.request(|state, now| {
            self.0.runner.retry_now();
            state.lifecycle = Lifecycle::Running;
            state.driver.on_event(Event::Resumed, now);
        });
    }

    /// End [`AsyncEngine::run`] after the running step, without another
    /// step. Whit does not interrupt the transport. An unsettled delivery
    /// stays frozen and is replayed by the next engine.
    pub fn stop(&self) {
        let mut state = self.0.lock();
        if state.lifecycle.ending() {
            return;
        }
        // The engine is stopped once its future has ended. Until then a
        // job can still be running, and the handles say so.
        state.lifecycle = Lifecycle::Stopping;
        state.requests += 1;
        let waiting = state.waiting.take();
        drop(state);
        if let Some(waker) = waiting {
            waker.wake();
        }
    }

    /// A job is running. Memory-only, for the UI. After [`Self::stop`]
    /// this stays true until the step in progress has finished and its
    /// job is reported. It is false once the future of `run` has ended
    /// or was dropped.
    pub fn is_syncing(&self) -> bool {
        let state = self.0.lock();
        state.lifecycle != Lifecycle::Stopped && state.driver.is_syncing()
    }

    /// Waiting for [`Self::authorized`].
    pub fn is_unauthorized(&self) -> bool {
        let state = self.0.lock();
        state.lifecycle != Lifecycle::Stopped && state.driver.is_unauthorized()
    }
}
