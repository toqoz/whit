//! A host can drop any future of the awaited path at any point where it
//! waits: a timeout around a step, a closed tab, a core that is replaced.
//! These tests drop one at every such point in turn, and then let the
//! sync go on until nothing is left to do.
//!
//! Whatever was dropped:
//!
//! - every queued request is sent in the end, so none sits in the store
//!   with nothing scheduled to send it,
//! - the engine does not claim to be syncing when it is not,
//! - and a request is frozen once: every send of it has the same body.
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;
use whit_sync::memory::{AsyncMemory, DeclaredTx};
use whit_sync::{
    AsyncEngine, AsyncHandle, AsyncHandler, Backoff, Batch, Decision, Declare, Declared, Error,
    Failure, Instant, JobKind, Options, Outbox, Prepare, Pull, PullOutcome, Push, Report, Revision,
    Sleep, Store, SyncTx,
};

const NOTES: Outbox<String, String> = Outbox::new("notes");
const COMMANDS: Outbox<String, String> = Outbox::new("commands");
const FEED: Pull = Pull::new("feed");
const SECOND: Duration = Duration::from_secs(1);

type Db = AsyncMemory<String>;

/// Counts the waits of the futures it guards, and drops the future that
/// begins the `at`-th wait overall, at that wait.
struct Cut {
    at: usize,
    waits: Cell<usize>,
    cut: Cell<bool>,
}

impl Cut {
    fn at(at: usize) -> Rc<Self> {
        Rc::new(Self {
            at,
            waits: Cell::new(0),
            cut: Cell::new(false),
        })
    }

    /// `None` if the future was dropped where it waited.
    async fn guard<T>(&self, future: impl Future<Output = T>) -> Option<T> {
        let mut future = pin!(future);
        std::future::poll_fn(|context| {
            if let Poll::Ready(value) = future.as_mut().poll(context) {
                return Poll::Ready(Some(value));
            }
            let wait = self.waits.replace(self.waits.get() + 1);
            if wait == self.at {
                self.cut.set(true);
                return Poll::Ready(None);
            }
            Poll::Pending
        })
        .await
    }
}

/// What a step does after one of its futures was dropped.
#[derive(Clone, Copy, Debug, PartialEq)]
enum After {
    /// Go on with the same scan.
    GoOn,
    /// Fail the step, as for a timeout.
    Fail,
    /// End the step as if it had finished, and say nothing.
    Quiet,
}

#[derive(Default)]
struct Seen {
    /// Every request sent, as (key, body).
    sent: Vec<(String, String)>,
    /// How often each key was prepared.
    prepared: BTreeMap<String, u32>,
    /// Between `started` and `finished`.
    in_job: bool,
    jobs: u32,
}

struct Remote(Rc<RefCell<Seen>>);

impl Push<Db, String, String> for Remote {
    type Error = Error;
    type Reply = bool;
    fn owner(&self) -> &str {
        "user"
    }
    fn prepare(&self, _: &DeclaredTx<'_, String>, key: &String) -> Result<Prepare<String>, Error> {
        let mut seen = self.0.borrow_mut();
        let count = seen.prepared.entry(key.clone()).or_default();
        *count += 1;
        Ok(match key.as_str() {
            "skip" => Prepare::Skip,
            "reject" => Prepare::Reject("edit.invalid"),
            // A body that shows which preparation it came from.
            _ => Prepare::Ready(format!("{key} #{count}")),
        })
    }
    fn apply(
        &self,
        _: &DeclaredTx<'_, String>,
        _: &String,
        _: &String,
        accepted: bool,
        _: Revision,
    ) -> Result<Decision<Error>, Error> {
        Ok(if accepted {
            Decision::Done
        } else {
            Decision::Retry
        })
    }
}

impl Declare<String, String, bool> for Remote {
    type Needs = Vec<String>;
    fn prepare_needs(&self, _: &String) -> Declared<Vec<String>> {
        Declared::default()
    }
    fn apply_needs(&self, _: &String, _: &String, _: &bool) -> Declared<Vec<String>> {
        Declared::default()
    }
}

struct Notes {
    db: Rc<Db>,
    seen: Rc<RefCell<Seen>>,
    cut: Rc<Cut>,
    after: After,
    /// The server refuses the first request for "b" once.
    refused: Rc<Cell<bool>>,
}

impl Notes {
    async fn drain(
        &self,
        queue: &Outbox<String, String>,
        batch: &mut Batch,
    ) -> Result<(), Failure> {
        let remote = Remote(self.seen.clone());
        let mut pending = queue.deliveries_async(&*self.db, &remote, batch);
        loop {
            let Some(next) = self.cut.guard(pending.next()).await else {
                match self.after {
                    After::GoOn => continue,
                    After::Fail => return Err(Failure::Transient),
                    After::Quiet => return Ok(()),
                }
            };
            let Some(delivery) = next.map_err(|_| Failure::Transient)? else {
                return Ok(());
            };
            let (key, body) = delivery.request();
            let (key, body) = (key.clone(), body.clone());
            self.seen.borrow_mut().sent.push((key.clone(), body));
            if key == "a" {
                // Progress of a request in several parts. A dropped read
                // or write of it is tried again with the next send.
                let loaded = self.cut.guard(delivery.load_checkpoint::<u32>(1)).await;
                assert!(loaded.is_none_or(|loaded| loaded.is_ok()));
                let save = delivery.checkpoint(1, &7_u32, Declared::default(), |_| Ok(()));
                let saved = self.cut.guard(save).await;
                assert!(saved.is_none_or(|saved| saved.is_ok()));
            }
            let accepted = key != "b" || self.refused.replace(true);
            match self.cut.guard(delivery.settle(accepted)).await {
                Some(settled) => settled.map_err(|_| Failure::Transient)?,
                None => match self.after {
                    After::GoOn => {}
                    After::Fail => return Err(Failure::Transient),
                    After::Quiet => return Ok(()),
                },
            }
        }
    }
}

impl AsyncHandler for Notes {
    fn started(&mut self, _: JobKind) {
        let mut seen = self.seen.borrow_mut();
        assert!(!seen.in_job, "a job started inside another");
        seen.in_job = true;
        seen.jobs += 1;
    }

    async fn push(&mut self, batch: &mut Batch) -> Result<(), Failure> {
        self.drain(&COMMANDS, batch).await?;
        self.drain(&NOTES, batch).await
    }

    async fn pull(&mut self, _: &Batch) -> Result<PullOutcome, Failure> {
        let position = self.cut.guard(FEED.position_async(&*self.db)).await;
        let from = position.ok_or(Failure::Transient)?;
        let from = from.map_err(|_| Failure::Transient)?;
        let commit = FEED.commit_async(&*self.db, from, from + 1, Declared::default(), |_| Ok(()));
        let committed = self.cut.guard(commit).await.ok_or(Failure::Transient)?;
        committed.map_err(|_| Failure::Transient)?;
        Ok(PullOutcome::Committed)
    }

    fn finished(&mut self, _: Report, _: &Batch) {
        self.seen.borrow_mut().in_job = false;
    }
}

/// Simulated time. A sleep is pending until the test moves the clock.
#[derive(Clone)]
struct Time {
    now: Arc<Mutex<Instant>>,
    next: Rc<Cell<Option<Instant>>>,
}

impl Time {
    fn new() -> Self {
        Self {
            now: Arc::new(Mutex::new(Instant::now())),
            next: Rc::default(),
        }
    }

    fn options(&self) -> Options {
        let clock = self.now.clone();
        Options {
            backoff: Backoff::new(SECOND, 4 * SECOND).unwrap(),
            clock: Arc::new(move || *clock.lock().unwrap()),
            ..Options::default()
        }
    }
}

impl Sleep for Time {
    fn until(&self, deadline: Instant) -> impl Future<Output = ()> {
        std::future::poll_fn(move |_| {
            if *self.now.lock().unwrap() >= deadline {
                return Poll::Ready(());
            }
            self.next.set(Some(deadline));
            Poll::Pending
        })
    }
}

struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn queued(db: &Db) -> usize {
    let rows = db.memory().read(|tx| {
        let notes = tx.page("notes", 0, i64::MAX, 64)?;
        Ok(notes.len() + tx.page("commands", 0, i64::MAX, 64)?.len())
    });
    rows.unwrap()
}

/// Two edits, one the server refuses once, two the application no longer
/// wants, and a command.
fn seeded() -> Db {
    let db = Db::default();
    let seeded = db.memory().write(|tx| {
        for key in ["a", "skip", "b", "reject"] {
            NOTES.schedule(tx, key.to_string(), "user")?;
        }
        COMMANDS.enqueue(tx, "print".to_string(), "user", &"print #0".to_string())
    });
    seeded.unwrap();
    db
}

/// Poll the engine, moving the clock to each deadline it sleeps for,
/// until it ends or has nothing left to wait for. Returns whether it
/// ended. While it only waits, it must not claim to be syncing.
fn drive(
    running: &mut Pin<&mut dyn Future<Output = ()>>,
    time: &Time,
    handle: &AsyncHandle,
    seen: &RefCell<Seen>,
) -> bool {
    let woken = Arc::new(Woken(AtomicBool::new(false)));
    let waker = Waker::from(woken.clone());
    let mut context = Context::from_waker(&waker);
    for _ in 0..10_000 {
        woken.0.store(false, Ordering::SeqCst);
        time.next.set(None);
        if running.as_mut().poll(&mut context).is_ready() {
            return true;
        }
        if woken.0.load(Ordering::SeqCst) {
            continue;
        }
        assert_eq!(handle.is_syncing(), seen.borrow().in_job);
        match time.next.take() {
            Some(deadline) => *time.now.lock().unwrap() = deadline,
            None => return false,
        }
    }
    panic!("the engine never comes to rest");
}

/// The three promises, once the sync has come to rest.
fn check(db: &Db, handle: &AsyncHandle, seen: &Seen, what: &str) {
    assert_eq!(
        queued(db),
        0,
        "{what}: requests are left with nothing to send them"
    );
    assert!(!handle.is_syncing(), "{what}: still syncing at rest");
    assert!(!seen.in_job, "{what}: a job never finished");
    let mut bodies = BTreeMap::new();
    for (key, body) in &seen.sent {
        let first = bodies.entry(key).or_insert(body);
        assert_eq!(*first, body, "{what}: {key} was frozen twice");
    }
    let sent: Vec<&String> = bodies.into_keys().collect();
    assert_eq!(sent, ["a", "b", "print"], "{what}");
    for key in ["a", "b", "skip", "reject"] {
        assert_eq!(seen.prepared.get(key), Some(&1), "{what}: {key}");
    }
}

/// One whole sync with the future at poll `at` dropped. Whether that
/// point exists.
fn step_dropped(at: usize, after: After) -> bool {
    let time = Time::new();
    let engine = AsyncEngine::new(time.options());
    let handle = engine.handle();
    let db = Rc::new(seeded());
    db.notify(engine.waker());
    let seen = Rc::new(RefCell::new(Seen::default()));
    let cut = Cut::at(at);
    let handler = Notes {
        db: db.clone(),
        seen: seen.clone(),
        cut: cut.clone(),
        after,
        refused: Rc::default(),
    };
    // A refresh, so the pull is part of the job.
    handle.refresh();
    let mut running: Pin<&mut dyn Future<Output = ()>> = pin!(engine.run(time.clone(), handler));
    assert!(!drive(&mut running, &time, &handle, &seen));
    check(&db, &handle, &seen.borrow(), &format!("{after:?} at {at}"));
    cut.cut.get()
}

#[test]
fn a_step_can_drop_any_of_its_futures() {
    for after in [After::GoOn, After::Fail, After::Quiet] {
        let mut points = 0;
        while step_dropped(points, after) {
            points += 1;
        }
        println!("{after:?}: {points} points");
        // Each transaction waits at least once, and there are many.
        assert!(points > 40, "{after:?}: only {points} points");
    }
}

/// The host drops the whole engine at poll `at` of its future, and
/// starts a new one on the same store. Whether that point exists.
fn engine_dropped(at: usize) -> bool {
    let time = Time::new();
    let db = Rc::new(seeded());
    let seen = Rc::new(RefCell::new(Seen::default()));
    let refused = Rc::new(Cell::new(false));
    let handler = |cut: &Rc<Cut>| Notes {
        db: db.clone(),
        seen: seen.clone(),
        cut: cut.clone(),
        after: After::GoOn,
        refused: refused.clone(),
    };
    let never = Cut::at(usize::MAX);

    let first = AsyncEngine::new(time.options());
    let old = first.handle();
    db.notify(first.waker());
    old.refresh();
    let cut = Cut::at(at);
    let dropped = {
        let run = first.run(time.clone(), handler(&never));
        let mut running: Pin<&mut dyn Future<Output = ()>> = pin!(async {
            cut.guard(run).await;
        });
        assert!(drive(&mut running, &time, &old, &seen) || !cut.cut.get());
        cut.cut.get()
    };
    if dropped {
        // Nothing runs any more, whatever the engine was doing.
        assert!(!old.is_syncing(), "dropped at {at}: still syncing");
        seen.borrow_mut().in_job = false;
        old.wake();
        assert!(!old.is_syncing(), "dropped at {at}: a request revived it");
    }

    let second = AsyncEngine::new(time.options());
    let handle = second.handle();
    db.notify(second.waker());
    handle.refresh();
    let mut running: Pin<&mut dyn Future<Output = ()>> =
        pin!(second.run(time.clone(), handler(&never)));
    assert!(!drive(&mut running, &time, &handle, &seen));
    check(
        &db,
        &handle,
        &seen.borrow(),
        &format!("engine dropped at {at}"),
    );
    dropped
}

#[test]
fn a_host_can_drop_the_engine_at_any_wait() {
    let mut points = 0;
    while engine_dropped(points) {
        points += 1;
    }
    println!("engine: {points} points");
    assert!(points > 40, "only {points} points");
}

/// The store goes on to another engine, and tells that one of new work.
#[test]
fn a_store_tells_the_engine_it_was_last_given() {
    let time = Time::new();
    let db = Rc::new(Db::default());
    let seen = Rc::new(RefCell::new(Seen::default()));
    let handler = || Notes {
        db: db.clone(),
        seen: seen.clone(),
        cut: Cut::at(usize::MAX),
        after: After::GoOn,
        refused: Rc::new(Cell::new(true)),
    };
    let write = |key: &str| {
        let key = key.to_string();
        let written = db.memory().write(|tx| NOTES.schedule(tx, key, "user"));
        written.unwrap();
    };

    let first = AsyncEngine::new(time.options());
    let old = first.handle();
    db.notify(first.waker());
    {
        let mut running: Pin<&mut dyn Future<Output = ()>> =
            pin!(first.run(time.clone(), handler()));
        assert!(!drive(&mut running, &time, &old, &seen));
        write("a");
        assert!(!drive(&mut running, &time, &old, &seen));
        assert_eq!(seen.borrow().sent.len(), 1);
    }

    let second = AsyncEngine::new(time.options());
    let handle = second.handle();
    db.notify(second.waker());
    let mut running: Pin<&mut dyn Future<Output = ()>> = pin!(second.run(time.clone(), handler()));
    assert!(!drive(&mut running, &time, &handle, &seen));
    // Only the store's notice tells the second engine of this write.
    write("c");
    assert!(!drive(&mut running, &time, &handle, &seen));
    let sent: Vec<String> = seen
        .borrow()
        .sent
        .iter()
        .map(|sent| sent.0.clone())
        .collect();
    assert_eq!(sent, ["a", "c"]);
    assert_eq!(queued(&db), 0);
}
