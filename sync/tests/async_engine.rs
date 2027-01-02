//! The engine for hosts without threads, on a simulated clock. The test
//! polls the engine by hand, so every wait is visible: no test here
//! sleeps, spawns a thread or reads the real clock after setup.
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;
use whit_sync::memory::{AsyncMemory, DeclaredTx};
use whit_sync::{
    AsyncEngine, AsyncHandler, AsyncStore, Backoff, Batch, Decision, Declare, Declared, Error,
    Failure, Instant, JobKind, Key, Options, Outbox, Prepare, Pull, PullOutcome, Push, Report,
    Revision, Sleep, StepFailure, Store, SyncTx,
};

const NOTES: Outbox<String, String> = Outbox::new("notes");
const FEED: Pull = Pull::new("feed");
const SECOND: Duration = Duration::from_secs(1);

type Db = AsyncMemory<String>;

/// Set when the engine asked to be polled again.
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Simulated time, and the deadlines the engine is sleeping for.
#[derive(Clone)]
struct Time {
    now: Arc<Mutex<Instant>>,
    sleeping: Rc<RefCell<Vec<(Instant, Waker)>>>,
    /// Every deadline asked for, as the time from the start.
    asked: Rc<RefCell<Vec<Duration>>>,
    start: Instant,
}

impl Time {
    fn new() -> Self {
        let start = Instant::now();
        Self {
            now: Arc::new(Mutex::new(start)),
            sleeping: Rc::default(),
            asked: Rc::default(),
            start,
        }
    }

    fn now(&self) -> Instant {
        *self.now.lock().unwrap()
    }

    fn advance(&self, by: Duration) {
        *self.now.lock().unwrap() += by;
        let now = self.now();
        let mut sleeping = self.sleeping.borrow_mut();
        let (due, rest) = sleeping.drain(..).partition(|(at, _)| *at <= now);
        *sleeping = rest;
        let due: Vec<(Instant, Waker)> = due;
        for (_, waker) in due {
            waker.wake();
        }
    }
}

impl Sleep for Time {
    fn until(&self, deadline: Instant) -> impl Future<Output = ()> {
        self.asked.borrow_mut().push(deadline - self.start);
        std::future::poll_fn(move |context| {
            if self.now() >= deadline {
                return Poll::Ready(());
            }
            let waker = context.waker().clone();
            self.sleeping.borrow_mut().push((deadline, waker));
            Poll::Pending
        })
    }
}

/// A request on the wire: pending until the test lets the reply through.
#[derive(Clone, Default)]
struct Wire {
    open: Rc<Cell<bool>>,
    waiting: Rc<RefCell<Option<Waker>>>,
}

impl Wire {
    fn hold(&self) {
        self.open.set(false);
    }

    fn release(&self) {
        self.open.set(true);
        if let Some(waker) = self.waiting.borrow_mut().take() {
            waker.wake();
        }
    }

    async fn reply(&self) {
        std::future::poll_fn(|context| {
            if self.open.get() {
                return Poll::Ready(());
            }
            *self.waiting.borrow_mut() = Some(context.waker().clone());
            Poll::Pending
        })
        .await;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Reply {
    Done,
    Retry,
}

struct Remote;

impl Push<Db, String, String> for Remote {
    type Error = Error;
    type Reply = Reply;
    fn owner(&self) -> &str {
        "user"
    }
    fn prepare(&self, _: &DeclaredTx<'_, String>, key: &String) -> Result<Prepare<String>, Error> {
        Ok(Prepare::Ready(format!("body of {key}")))
    }
    fn apply(
        &self,
        _: &DeclaredTx<'_, String>,
        _: &String,
        _: &String,
        reply: Reply,
        _: Revision,
    ) -> Result<Decision<Error>, Error> {
        Ok(match reply {
            Reply::Done => Decision::Done,
            Reply::Retry => Decision::Retry,
        })
    }
}

impl Declare<String, String, Reply> for Remote {
    type Needs = Vec<String>;
    fn prepare_needs(&self, _: &String) -> Declared<Vec<String>> {
        Declared::default()
    }
    fn apply_needs(&self, _: &String, _: &String, _: &Reply) -> Declared<Vec<String>> {
        Declared::default()
    }
}

/// The application's steps. Everything that happens goes to `log`.
struct Notes {
    db: Rc<Db>,
    wire: Wire,
    log: Rc<RefCell<Vec<String>>>,
    /// Replies in order. `Done` once they run out.
    replies: Rc<RefCell<VecDeque<Reply>>>,
    pull_fails: Rc<Cell<bool>>,
}

impl AsyncHandler for Notes {
    fn started(&mut self, kind: JobKind) {
        self.log.borrow_mut().push(format!("start {kind:?}"));
    }

    async fn push(&mut self, batch: &mut Batch) -> Result<(), Failure> {
        self.log.borrow_mut().push("push".into());
        let mut pending = NOTES.deliveries_async(&*self.db, &Remote, batch);
        while let Some(delivery) = pending.next().await.map_err(|_| Failure::Transient)? {
            let (key, body) = delivery.request();
            self.log.borrow_mut().push(format!("send {key}: {body}"));
            self.wire.reply().await;
            let reply = self.replies.borrow_mut().pop_front();
            let settled = delivery.settle(reply.unwrap_or(Reply::Done)).await;
            settled.map_err(|_| Failure::Transient)?;
        }
        Ok(())
    }

    async fn pull(&mut self, _: &Batch) -> Result<PullOutcome, Failure> {
        self.log.borrow_mut().push("pull".into());
        if self.pull_fails.get() {
            return Err(Failure::Transient);
        }
        let from = FEED.position_async(&*self.db).await;
        let from = from.map_err(|_| Failure::Transient)?;
        let imported =
            FEED.commit_async(&*self.db, from, from + 1, Declared::default(), |_| Ok(()));
        imported.await.map_err(|_| Failure::Transient)?;
        Ok(PullOutcome::Committed)
    }

    fn finished(&mut self, report: Report, batch: &Batch) {
        let end = match report.failure {
            None => "ok".to_string(),
            Some(failure) => format!("{failure:?}"),
        };
        let line = format!("end sent={} retried={} {end}", batch.sent, batch.retried);
        self.log.borrow_mut().push(line);
    }
}

/// One account: a store, a clock and everything the test can observe.
struct World {
    db: Rc<Db>,
    wire: Wire,
    log: Rc<RefCell<Vec<String>>>,
    replies: Rc<RefCell<VecDeque<Reply>>>,
    pull_fails: Rc<Cell<bool>>,
    woken: Arc<Woken>,
}

type Running<'a> = Pin<&'a mut dyn Future<Output = ()>>;

impl World {
    /// The store tells `engine` of new work, as a host wires it.
    fn new(engine: &AsyncEngine) -> Self {
        let wire = Wire::default();
        wire.release();
        Self {
            db: Rc::new(Db::default().on_scheduled(engine.waker())),
            wire,
            log: Rc::default(),
            replies: Rc::default(),
            pull_fails: Rc::default(),
            woken: Arc::new(Woken(AtomicBool::new(false))),
        }
    }

    fn handler(&self) -> Notes {
        Notes {
            db: self.db.clone(),
            wire: self.wire.clone(),
            log: self.log.clone(),
            replies: self.replies.clone(),
            pull_fails: self.pull_fails.clone(),
        }
    }

    /// Poll the engine until it waits for something the test controls.
    /// Whether it has ended.
    fn turn(&self, running: &mut Running<'_>) -> bool {
        let waker = Waker::from(self.woken.clone());
        let mut context = Context::from_waker(&waker);
        loop {
            self.woken.0.store(false, Ordering::SeqCst);
            if running.as_mut().poll(&mut context).is_ready() {
                return true;
            }
            if !self.woken.0.load(Ordering::SeqCst) {
                return false;
            }
        }
    }

    /// An ordinary write of the application, outside any job.
    fn write(&self, key: &str) {
        let key = key.to_string();
        let memory = self.db.memory();
        memory.write(|tx| NOTES.schedule(tx, key, "user")).unwrap();
    }

    fn queued(&self) -> Vec<Key> {
        let rows = self
            .db
            .memory()
            .read(|tx| tx.page("notes", 0, i64::MAX, 64));
        rows.unwrap().into_iter().map(|row| row.target).collect()
    }

    /// What happened since the last call.
    fn seen(&self) -> Vec<String> {
        std::mem::take(&mut self.log.borrow_mut())
    }
}

fn options(time: &Time) -> Options {
    let clock = time.now.clone();
    Options {
        backoff: Backoff::new(SECOND, 4 * SECOND).unwrap(),
        clock: Arc::new(move || *clock.lock().unwrap()),
        ..Options::default()
    }
}

fn lines(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| line.to_string()).collect()
}

#[test]
fn the_first_job_recovers_and_a_write_starts_the_next() {
    let time = Time::new();
    let engine = AsyncEngine::new(options(&time));
    let world = World::new(&engine);
    world.write("a");
    world.write("b");
    let mut running: Running<'_> = pin!(engine.run(time.clone(), world.handler()));

    assert!(!world.turn(&mut running));
    assert_eq!(
        world.seen(),
        lines(&[
            "start Push",
            "push",
            "send a: body of a",
            "send b: body of b",
            "end sent=2 retried=0 ok"
        ])
    );
    // Nothing is owed: the engine waits without a deadline.
    assert!(!world.turn(&mut running));
    assert!(world.seen().is_empty());
    assert!(time.asked.borrow().is_empty());

    // The store's notice of a committed write is the only wake-up.
    world.write("c");
    assert!(!world.turn(&mut running));
    assert_eq!(
        world.seen(),
        lines(&[
            "start Push",
            "push",
            "send c: body of c",
            "end sent=1 retried=0 ok"
        ])
    );
    assert!(world.queued().is_empty());
}

#[test]
fn a_failed_delivery_waits_for_its_deadline_through_the_sleep() {
    let time = Time::new();
    let engine = AsyncEngine::new(options(&time));
    let world = World::new(&engine);
    world.write("a");
    world.replies.borrow_mut().push_back(Reply::Retry);
    let mut running: Running<'_> = pin!(engine.run(time.clone(), world.handler()));

    assert!(!world.turn(&mut running));
    assert_eq!(world.seen().last().unwrap(), "end sent=0 retried=1 ok");
    // The engine asked to sleep until the delivery's backoff ends.
    assert_eq!(*time.asked.borrow(), [SECOND]);

    // Polling again before that sends nothing.
    time.advance(SECOND / 2);
    assert!(!world.turn(&mut running));
    assert!(world.seen().is_empty());

    time.advance(SECOND / 2);
    assert!(!world.turn(&mut running));
    assert_eq!(
        world.seen(),
        lines(&[
            "start Push",
            "push",
            "send a: body of a",
            "end sent=1 retried=0 ok"
        ])
    );

    // New work does not wait behind a failure, and does not resend it.
    world.write("b");
    world.replies.borrow_mut().push_back(Reply::Retry);
    assert!(!world.turn(&mut running));
    world.seen();
    world.write("c");
    assert!(!world.turn(&mut running));
    assert_eq!(
        world.seen(),
        lines(&[
            "start Push",
            "push",
            "send c: body of c",
            "end sent=1 retried=0 ok"
        ])
    );
    assert_eq!(world.queued(), [Key::Text("b".into())]);
}

#[test]
fn writes_during_a_job_share_one_more_pass() {
    let time = Time::new();
    let engine = AsyncEngine::new(options(&time));
    let handle = engine.handle();
    let world = World::new(&engine);
    world.write("a");
    world.wire.hold();
    let mut running: Running<'_> = pin!(engine.run(time.clone(), world.handler()));

    assert!(!world.turn(&mut running));
    assert_eq!(
        world.seen(),
        lines(&["start Push", "push", "send a: body of a"])
    );
    assert!(handle.is_syncing());

    // Three requests arrive while the reply is on its way.
    world.write("b");
    world.write("c");
    handle.wake();
    assert!(!world.turn(&mut running));
    assert!(world.seen().is_empty());

    world.wire.release();
    assert!(!world.turn(&mut running));
    assert_eq!(
        world.seen(),
        lines(&[
            "send b: body of b",
            "send c: body of c",
            "end sent=3 retried=0 ok",
            // The driver heard of the writes too. Its job finds nothing.
            "start Push",
            "push",
            "end sent=0 retried=0 ok"
        ])
    );
    assert!(!handle.is_syncing());
    assert!(!world.turn(&mut running));
    assert!(world.seen().is_empty());
}

#[test]
fn a_refresh_pushes_pulls_and_retries_a_failed_pull() {
    let time = Time::new();
    let engine = AsyncEngine::new(options(&time));
    let handle = engine.handle();
    let world = World::new(&engine);
    let mut running: Running<'_> = pin!(engine.run(time.clone(), world.handler()));
    assert!(!world.turn(&mut running));
    world.seen();

    world.write("a");
    handle.refresh();
    assert!(!world.turn(&mut running));
    assert_eq!(
        world.seen(),
        lines(&[
            "start Sync",
            "push",
            "send a: body of a",
            "pull",
            "end sent=1 retried=0 ok"
        ])
    );
    let position = world.db.memory().read(|tx| tx.position("feed"));
    assert_eq!(position, Ok(Some(1)));

    // A failed pull is retried by a sync after the backoff.
    world.pull_fails.set(true);
    handle.refresh();
    assert!(!world.turn(&mut running));
    let failed = format!(
        "end sent=0 retried=0 {:?}",
        StepFailure::Pull(Failure::Transient)
    );
    assert_eq!(
        world.seen(),
        lines(&["start Sync", "push", "pull", &failed])
    );
    world.pull_fails.set(false);
    assert!(!world.turn(&mut running));
    assert!(world.seen().is_empty());
    time.advance(SECOND);
    assert!(!world.turn(&mut running));
    assert_eq!(
        world.seen(),
        lines(&["start Sync", "push", "pull", "end sent=0 retried=0 ok"])
    );
}

#[test]
fn a_paused_engine_records_requests_and_resume_retries_now() {
    let time = Time::new();
    let engine = AsyncEngine::new(Options {
        start_paused: true,
        ..options(&time)
    });
    let handle = engine.handle();
    let world = World::new(&engine);
    world.write("a");
    world.replies.borrow_mut().push_back(Reply::Retry);
    let mut running: Running<'_> = pin!(engine.run(time.clone(), world.handler()));

    assert!(!world.turn(&mut running));
    assert!(world.seen().is_empty());
    handle.resume();
    assert!(!world.turn(&mut running));
    assert_eq!(world.seen().last().unwrap(), "end sent=0 retried=1 ok");

    // A tab became visible again: the failed delivery is due at once.
    handle.pause();
    handle.resume();
    assert!(!world.turn(&mut running));
    assert_eq!(world.seen().last().unwrap(), "end sent=1 retried=0 ok");

    handle.pause();
    world.write("b");
    assert!(!world.turn(&mut running));
    assert!(world.seen().is_empty());
    handle.resume();
    assert!(!world.turn(&mut running));
    assert_eq!(world.seen().last().unwrap(), "end sent=1 retried=0 ok");
}

#[test]
fn a_stop_runs_no_further_step() {
    let time = Time::new();
    let engine = AsyncEngine::new(options(&time));
    let handle = engine.handle();
    let world = World::new(&engine);
    let mut running: Running<'_> = pin!(engine.run(time.clone(), world.handler()));
    assert!(!world.turn(&mut running));
    world.seen();

    world.write("a");
    world.wire.hold();
    handle.refresh();
    assert!(!world.turn(&mut running));
    assert_eq!(
        world.seen(),
        lines(&["start Sync", "push", "send a: body of a"])
    );

    // The step in progress finishes. The pull after it does not start.
    handle.stop();
    assert!(!world.turn(&mut running));
    world.wire.release();
    assert!(world.turn(&mut running));
    let stopped = format!(
        "end sent=1 retried=0 {:?}",
        StepFailure::Pull(Failure::Interrupted)
    );
    assert_eq!(world.seen(), lines(&[&stopped]));

    // Requests after the stop are ignored.
    handle.wake();
    assert!(!handle.is_syncing());
}

/// A stop waits for the step in progress. Until that step has ended and
/// the job is reported, a handle says that the job runs.
#[test]
fn a_stopped_engine_is_syncing_until_its_job_has_ended() {
    let time = Time::new();
    let engine = AsyncEngine::new(options(&time));
    let handle = engine.handle();
    let world = World::new(&engine);
    world.write("a");
    world.wire.hold();
    let mut running: Running<'_> = pin!(engine.run(time.clone(), world.handler()));
    assert!(!world.turn(&mut running));
    assert!(handle.is_syncing());

    handle.stop();
    assert!(handle.is_syncing());
    assert!(!world.turn(&mut running));
    assert!(handle.is_syncing());
    // A second stop and a request change nothing.
    handle.stop();
    handle.refresh();
    assert!(handle.is_syncing());

    world.wire.release();
    assert!(world.turn(&mut running));
    assert!(!handle.is_syncing());
    assert_eq!(world.seen().last().unwrap(), "end sent=1 retried=0 ok");
    assert!(world.queued().is_empty());
}

#[test]
fn a_new_engine_sends_what_the_last_one_left_frozen() {
    let time = Time::new();
    let first = AsyncEngine::new(options(&time));
    let world = World::new(&first);
    world.write("a");
    world.write("b");
    world.replies.borrow_mut().push_back(Reply::Retry);
    world.wire.release();
    {
        let mut running: Running<'_> = pin!(first.run(time.clone(), world.handler()));
        // `a` fails and waits for its backoff. Then `b` is on the wire.
        assert!(!world.turn(&mut running));
        world.seen();
        world.wire.hold();
        world.write("c");
        assert!(!world.turn(&mut running));
        assert_eq!(
            world.seen(),
            lines(&["start Push", "push", "send c: body of c"])
        );
        // The core is gone: its future is dropped where it waits.
    }
    let frozen = world.db.memory().read(|tx| {
        let rows = tx.page("notes", 0, i64::MAX, 64)?;
        Ok(rows
            .into_iter()
            .map(|row| (row.target, row.frozen))
            .collect::<Vec<_>>())
    });
    let key = |key: &str| Key::Text(key.into());
    assert_eq!(frozen.unwrap(), [(key("a"), Some(1)), (key("c"), Some(1))]);

    // The deadlines were in memory. The next engine sends both at once,
    // with the requests exactly as they were frozen.
    let second = AsyncEngine::new(options(&time));
    world.wire.release();
    let mut running: Running<'_> = pin!(second.run(time.clone(), world.handler()));
    assert!(!world.turn(&mut running));
    assert_eq!(
        world.seen(),
        lines(&[
            "start Push",
            "push",
            "send a: body of a",
            "send c: body of c",
            "end sent=2 retried=0 ok"
        ])
    );
    assert!(world.queued().is_empty());
}

#[test]
fn an_awaited_write_wakes_the_engine_too() {
    let time = Time::new();
    let engine = AsyncEngine::new(options(&time));
    let world = World::new(&engine);
    let mut running: Running<'_> = pin!(engine.run(time.clone(), world.handler()));
    assert!(!world.turn(&mut running));
    world.seen();

    // The application's own awaited write, as a command of a tab.
    let key = "a".to_string();
    let needs = Declared::default().and(NOTES.row(&key));
    let write = world.db.write(needs, |tx| NOTES.schedule(tx, key, "user"));
    let mut write = pin!(write);
    let waker = Waker::noop();
    let mut context = Context::from_waker(waker);
    while write.as_mut().poll(&mut context).is_pending() {}
    assert!(!world.turn(&mut running));
    assert_eq!(world.seen().last().unwrap(), "end sent=1 retried=0 ok");
}
