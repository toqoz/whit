//! A host can drop any future of the awaited path at any point where it
//! waits: a timeout around a step, a closed tab, a core that is replaced.
//! These tests drop futures at every such point in turn, and at random
//! ones, and then let the sync go on until nothing is left to do.
//!
//! Whatever was dropped:
//!
//! - every queued request is sent in the end, with no help from outside:
//!   none sits in the store with nothing scheduled to send it,
//! - a handle says that a job is running exactly while one is,
//! - a request is frozen once: every send of it has the same body,
//! - and a scan that goes on after a dropped `next` decides what it would
//!   have decided: the same sends at the same times, the same counts and
//!   the same reports to the driver.
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::num::NonZeroU32;
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;
use whit_sync::memory::{AsyncMemory, DeclaredTx};
use whit_sync::{
    AsyncEngine, AsyncHandle, AsyncHandler, Backoff, Batch, Decision, Declare, Declared, Error,
    Failure, Instant, JobKind, Options, Outbox, Prepare, Pull, PullOutcome, Push, Report, Revision,
    Sleep, StepFailure, Store, SyncTx,
};

/// Drained in this order in every push step.
const QUEUES: [Outbox<String, String>; 3] = [
    Outbox::new("commands"),
    Outbox::new("notes"),
    Outbox::new("images"),
];
const FEED: Pull = Pull::new("feed");
const SECOND: Duration = Duration::from_secs(1);

type Db = AsyncMemory<String>;

/// Counts the waits of the futures it guards, and drops each future that
/// begins one of the waits in `at`, at that wait.
#[derive(Default)]
struct Cut {
    at: BTreeSet<usize>,
    waits: Cell<usize>,
    cuts: Cell<usize>,
}

impl Cut {
    fn at(at: impl IntoIterator<Item = usize>) -> Rc<Self> {
        Rc::new(Self {
            at: at.into_iter().collect(),
            ..Self::default()
        })
    }

    fn never() -> Rc<Self> {
        Self::at([])
    }

    /// `None` if the future was dropped where it waited.
    async fn guard<T>(&self, future: impl Future<Output = T>) -> Option<T> {
        let mut future = pin!(future);
        std::future::poll_fn(|context| {
            if let Poll::Ready(value) = future.as_mut().poll(context) {
                return Poll::Ready(Some(value));
            }
            let wait = self.waits.replace(self.waits.get() + 1);
            if self.at.contains(&wait) {
                self.cuts.set(self.cuts.get() + 1);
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

/// What the driver was told of one job.
#[derive(Clone, Debug, PartialEq)]
struct Job {
    kind: String,
    /// sent, retried, rejected, parked, quarantined, unsupported.
    counts: [u32; 6],
    progressed: bool,
    exhausted: bool,
    pulled: bool,
    failure: Option<StepFailure>,
    /// From the start of the test.
    next_retry: Option<Duration>,
    ended: Duration,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Seen {
    /// Every request sent: when, which key and which body.
    sent: Vec<(Duration, String, String)>,
    /// How often each key was prepared.
    prepared: BTreeMap<String, u32>,
    /// The reasons given to `on_prepare_rejected`.
    rejections: Vec<&'static str>,
    jobs: Vec<Job>,
    /// Between `started` and `finished`.
    in_job: bool,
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
            key if key.starts_with("skip") => Prepare::Skip,
            key if key.starts_with("reject") => Prepare::Reject("edit.invalid"),
            // A body that shows which preparation it came from.
            _ => Prepare::Ready(format!("{key} #{count}")),
        })
    }
    fn on_prepare_rejected(&self, reason: &'static str) {
        self.0.borrow_mut().rejections.push(reason);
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
    time: Time,
    /// Guards every `next`.
    scans: Rc<Cut>,
    /// Guards everything else that waits.
    rest: Rc<Cut>,
    after: After,
    /// The keys the server has refused once. It refuses each key that
    /// starts with "b" the first time.
    refused: Rc<RefCell<BTreeSet<String>>>,
    kind: Option<JobKind>,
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
            let Some(next) = self.scans.guard(pending.next()).await else {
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
            let sent = (self.time.elapsed(), key.clone(), body);
            self.seen.borrow_mut().sent.push(sent);
            if key == "a" {
                // Progress of a request in several parts. A dropped read
                // or write of it is tried again with the next send.
                let loaded = self.rest.guard(delivery.load_checkpoint::<u32>(1)).await;
                assert!(loaded.is_none_or(|loaded| loaded.is_ok()));
                let save = delivery.checkpoint(1, &7_u32, Declared::default(), |_| Ok(()));
                let saved = self.rest.guard(save).await;
                assert!(saved.is_none_or(|saved| saved.is_ok()));
            }
            let accepted = !key.starts_with('b') || !self.refused.borrow_mut().insert(key);
            match self.rest.guard(delivery.settle(accepted)).await {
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
    fn started(&mut self, kind: JobKind) {
        let mut seen = self.seen.borrow_mut();
        assert!(!seen.in_job, "a job started inside another");
        seen.in_job = true;
        self.kind = Some(kind);
    }

    async fn push(&mut self, batch: &mut Batch) -> Result<(), Failure> {
        // Every queue in each step, also after an earlier one gave up.
        let mut result = Ok(());
        for queue in &QUEUES {
            let drained = self.drain(queue, batch).await;
            result = result.and(drained);
        }
        result
    }

    async fn pull(&mut self, _: &Batch) -> Result<PullOutcome, Failure> {
        let position = self.rest.guard(FEED.position_async(&*self.db)).await;
        let from = position.ok_or(Failure::Transient)?;
        let from = from.map_err(|_| Failure::Transient)?;
        let commit = FEED.commit_async(&*self.db, from, from + 1, Declared::default(), |_| Ok(()));
        let committed = self.rest.guard(commit).await.ok_or(Failure::Transient)?;
        committed.map_err(|_| Failure::Transient)?;
        Ok(PullOutcome::Committed)
    }

    fn finished(&mut self, report: Report, batch: &Batch) {
        let start = self.time.start;
        let job = Job {
            kind: format!("{:?}", self.kind.take().expect("a job that started")),
            counts: [
                batch.sent,
                batch.retried,
                batch.rejected,
                batch.parked,
                batch.quarantined,
                batch.unsupported,
            ],
            progressed: report.push.progressed,
            exhausted: report.push.exhausted,
            pulled: report.pulled,
            failure: report.failure,
            next_retry: report.next_retry.map(|at| at - start),
            ended: self.time.elapsed(),
        };
        let mut seen = self.seen.borrow_mut();
        seen.jobs.push(job);
        seen.in_job = false;
    }
}

/// Simulated time. A sleep is pending until the test moves the clock.
#[derive(Clone)]
struct Time {
    now: Arc<Mutex<Instant>>,
    start: Instant,
    next: Rc<Cell<Option<Instant>>>,
}

impl Time {
    fn new() -> Self {
        let start = Instant::now();
        Self {
            now: Arc::new(Mutex::new(start)),
            start,
            next: Rc::default(),
        }
    }

    fn elapsed(&self) -> Duration {
        *self.now.lock().unwrap() - self.start
    }

    fn options(&self, scan_limit: Option<u32>) -> Options {
        let clock = self.now.clone();
        Options {
            backoff: Backoff::new(SECOND, 4 * SECOND).unwrap(),
            clock: Arc::new(move || *clock.lock().unwrap()),
            scan_limit: scan_limit.and_then(NonZeroU32::new),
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

/// The waker of a test. It is the only thing the engine can hold on to.
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn woken() -> Arc<Woken> {
    Arc::new(Woken(AtomicBool::new(false)))
}

fn queued(db: &Db) -> usize {
    let rows = db.memory().read(|tx| {
        let mut rows = 0;
        for queue in ["commands", "notes", "images"] {
            rows += tx.page(queue, 0, i64::MAX, 64)?.len();
        }
        Ok(rows)
    });
    rows.unwrap()
}

/// The rows of a scenario, as (queue, key). A key that starts with
/// "skip" or "reject" is consumed by `prepare`, and one that starts with
/// "b" is refused by the server once.
type Rows = &'static [(usize, &'static str)];

/// Two edits, one the server refuses once, two the application no longer
/// wants, and a command that is frozen from the start.
const MIXED: Rows = &[(1, "a"), (1, "skip"), (1, "b"), (1, "reject")];
/// Work in the first queue only. The queues after it are empty, so
/// nothing but the first scan can ask for another job.
const FIRST_ONLY: Rows = &[(0, "x"), (0, "y")];
/// A rejected edit before one that the server refuses.
const REJECT_THEN_RETRY: Rows = &[(1, "reject"), (1, "b")];
const ALL_QUEUES: Rows = &[
    (0, "x"),
    (1, "a"),
    (2, "b1"),
    (0, "skip"),
    (2, "i"),
    (1, "b"),
];

fn seeded(rows: Rows, command: bool) -> Db {
    let db = Db::default();
    let seeded = db.memory().write(|tx| {
        for (queue, key) in rows {
            QUEUES[*queue].schedule(tx, key.to_string(), "user")?;
        }
        if command {
            let body = "print #0".to_string();
            QUEUES[0].enqueue(tx, "print".to_string(), "user", &body)?;
        }
        Ok(())
    });
    seeded.unwrap();
    db
}

/// The keys of a scenario that reach the server.
fn sendable(rows: Rows, command: bool) -> BTreeSet<String> {
    let sent = |key: &&str| !key.starts_with("skip") && !key.starts_with("reject");
    let keys = rows.iter().map(|row| row.1).filter(sent);
    let command = command.then_some("print");
    keys.chain(command).map(String::from).collect()
}

/// Poll the engine, moving the clock to each deadline it sleeps for,
/// until it ends or has nothing left to wait for. Returns whether it
/// ended. Whenever it waits, a handle must tell the truth about the job.
fn drive(
    running: &mut Pin<&mut dyn Future<Output = ()>>,
    woken: &Arc<Woken>,
    time: &Time,
    handle: &AsyncHandle,
    seen: &RefCell<Seen>,
) -> bool {
    let waker = Waker::from(woken.clone());
    let mut context = Context::from_waker(&waker);
    for _ in 0..10_000 {
        woken.0.store(false, Ordering::SeqCst);
        time.next.set(None);
        if running.as_mut().poll(&mut context).is_ready() {
            return true;
        }
        assert_eq!(handle.is_syncing(), seen.borrow().in_job);
        if woken.0.load(Ordering::SeqCst) {
            continue;
        }
        match time.next.take() {
            Some(deadline) => *time.now.lock().unwrap() = deadline,
            None => return false,
        }
    }
    panic!("the engine never comes to rest");
}

/// The promises about requests, once the sync has come to rest.
fn check(db: &Db, handle: &AsyncHandle, seen: &Seen, rows: Rows, command: bool, what: &str) {
    assert_eq!(
        queued(db),
        0,
        "{what}: requests are left with nothing to send them"
    );
    assert!(!handle.is_syncing(), "{what}: still syncing at rest");
    assert!(!seen.in_job, "{what}: a job never finished");
    let mut bodies = BTreeMap::new();
    for (_, key, body) in &seen.sent {
        let first = bodies.entry(key.clone()).or_insert(body);
        assert_eq!(*first, body, "{what}: {key} was frozen twice");
    }
    let sent: BTreeSet<String> = bodies.into_keys().collect();
    assert_eq!(sent, sendable(rows, command), "{what}");
    for (_, key) in rows {
        assert_eq!(seen.prepared.get(*key), Some(&1), "{what}: {key}");
    }
}

/// One whole sync of a scenario, with the futures at the given waits
/// dropped. Nothing outside the engine asks for work after the start.
struct Run {
    rows: Rows,
    command: bool,
    scan_limit: Option<u32>,
    refresh: bool,
    scans: Rc<Cut>,
    rest: Rc<Cut>,
    after: After,
}

impl Run {
    fn of(rows: Rows) -> Self {
        Self {
            rows,
            command: false,
            scan_limit: Some(8),
            refresh: false,
            scans: Cut::never(),
            rest: Cut::never(),
            after: After::GoOn,
        }
    }

    /// Drop every kind of future at these waits.
    fn cut(mut self, at: impl IntoIterator<Item = usize>, after: After) -> Self {
        self.scans = Cut::at(at);
        self.rest = self.scans.clone();
        self.after = after;
        self
    }

    /// Drop only `next`, and go on with the same scan.
    fn cut_scans(mut self, at: impl IntoIterator<Item = usize>) -> Self {
        self.scans = Cut::at(at);
        self
    }

    /// What was seen, and how many futures were dropped.
    fn go(self, what: &str) -> (Seen, usize) {
        let time = Time::new();
        let engine = AsyncEngine::new(time.options(self.scan_limit));
        let handle = engine.handle();
        let db = Rc::new(seeded(self.rows, self.command));
        db.notify(engine.waker());
        let seen = Rc::new(RefCell::new(Seen::default()));
        let handler = Notes {
            db: db.clone(),
            seen: seen.clone(),
            time: time.clone(),
            scans: self.scans.clone(),
            rest: self.rest.clone(),
            after: self.after,
            refused: Rc::default(),
            kind: None,
        };
        if self.refresh {
            handle.refresh();
        }
        let woken = woken();
        {
            let mut running: Pin<&mut dyn Future<Output = ()>> =
                pin!(engine.run(time.clone(), handler));
            assert!(!drive(&mut running, &woken, &time, &handle, &seen));
            check(&db, &handle, &seen.borrow(), self.rows, self.command, what);
        }
        assert_eq!(Arc::strong_count(&woken), 1, "{what}: a waker is kept");
        let dropped = if Rc::ptr_eq(&self.scans, &self.rest) {
            self.scans.cuts.get()
        } else {
            self.scans.cuts.get() + self.rest.cuts.get()
        };
        let seen = seen.borrow().clone();
        (seen, dropped)
    }
}

/// With `WHIT_COUNT_FAILURES` set, a case that fails is counted instead
/// of ending the test, to see how many cases a change breaks.
static TRIED: AtomicUsize = AtomicUsize::new(0);
static FAILED: AtomicUsize = AtomicUsize::new(0);

/// `None` for a counted failure.
fn attempt<T>(case: impl FnOnce() -> T) -> Option<T> {
    TRIED.fetch_add(1, Ordering::SeqCst);
    if std::env::var_os("WHIT_COUNT_FAILURES").is_none() {
        return Some(case());
    }
    std::panic::set_hook(Box::new(|_| {}));
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(case));
    if outcome.is_err() {
        FAILED.fetch_add(1, Ordering::SeqCst);
    }
    outcome.ok()
}

/// Try `case` at each wait in turn, until it says that no such wait
/// exists. A counted failure says nothing, so it has a limit.
fn every_wait(mut case: impl FnMut(usize) -> bool) -> usize {
    let mut points = 0;
    while attempt(|| case(points)).unwrap_or(points < 120) {
        points += 1;
    }
    points
}

fn tally(what: &str) {
    let (tried, failed) = (TRIED.load(Ordering::SeqCst), FAILED.load(Ordering::SeqCst));
    println!("{what}: {failed} of {tried} cases failed so far");
}

/// Drop one future at each wait in turn. How many waits there are.
fn each_wait(run: impl Fn(usize) -> Run, what: &str) -> usize {
    every_wait(|at| run(at).go(&format!("{what} at {at}")).1 > 0)
}

#[test]
fn a_step_can_drop_any_of_its_futures() {
    for after in [After::GoOn, After::Fail, After::Quiet] {
        let mixed = |at| {
            let mut run = Run::of(MIXED).cut([at], after);
            (run.command, run.refresh) = (true, true);
            run
        };
        let points = each_wait(mixed, &format!("{after:?}"));
        println!("{after:?}: {points} waits");
        tally("a step");
        // Each transaction waits at least once, and there are many.
        assert!(points > 40, "{after:?}: only {points} waits");
    }
}

/// The scan of one queue is dropped, and the step goes on to the others
/// with the same batch. What the first scan left must not depend on them:
/// they are empty here, so only the first scan can ask for another job.
#[test]
fn a_dropped_scan_is_not_forgotten_when_another_queue_is_scanned() {
    for after in [After::GoOn, After::Fail, After::Quiet] {
        for scan_limit in [Some(8), Some(1), None] {
            let first_only = |at| {
                let mut run = Run::of(FIRST_ONLY).cut([at], after);
                run.scan_limit = scan_limit;
                run
            };
            let points = each_wait(first_only, &format!("{after:?} with {scan_limit:?}"));
            assert!(points > 10, "{after:?}: only {points} waits");
        }
        let all = |at| Run::of(ALL_QUEUES).cut([at], after);
        let points = each_wait(all, &format!("{after:?} in all queues"));
        println!("{after:?}: {points} waits in three queues");
        tally("queues");
        assert!(points > 30, "{after:?}: only {points} waits");
    }
}

/// A caller that drops `next` and calls it again changes nothing: not
/// what is sent or when, not what is counted, and not what the driver is
/// told, so not when it retries either.
///
/// There is one exception, which the README states. If the dropped call
/// was the one whose answer would have said that the store saved a
/// rejection, nobody has that answer, so the rejection is neither counted
/// nor announced. The same requests are still sent with the same bodies.
#[test]
fn a_resumed_scan_decides_as_if_nothing_was_dropped() {
    let scenarios = [
        ("mixed", MIXED, true, Some(8), true),
        (
            "reject then retry",
            REJECT_THEN_RETRY,
            false,
            Some(1),
            false,
        ),
        (
            "reject then retry",
            REJECT_THEN_RETRY,
            false,
            Some(8),
            false,
        ),
        ("all queues", ALL_QUEUES, true, Some(1), true),
        ("all queues", ALL_QUEUES, false, None, false),
    ];
    let mut total = 0;
    let mut uncounted = 0;
    for (name, rows, command, scan_limit, refresh) in scenarios {
        let run = || {
            let mut run = Run::of(rows);
            (run.command, run.scan_limit, run.refresh) = (command, scan_limit, refresh);
            run
        };
        let (whole, _) = run().go(name);
        assert!(!whole.jobs.is_empty() && !whole.sent.is_empty());
        let waits = every_wait(|at| {
            let (seen, dropped) = run().cut_scans([at]).go(&format!("{name} at {at}"));
            let what = format!("{name} with {scan_limit:?}: `next` dropped at {at}");
            if dropped > 0 && seen.rejections.len() == whole.rejections.len() {
                assert_eq!(seen, whole, "{what}");
            } else if dropped > 0 {
                // The answer for one saved rejection was dropped.
                uncounted += 1;
                let rejected =
                    |seen: &Seen| -> u32 { seen.jobs.iter().map(|job| job.counts[2]).sum() };
                assert_eq!(seen.rejections.len() + 1, whole.rejections.len(), "{what}");
                assert_eq!(rejected(&seen) + 1, rejected(&whole), "{what}");
                let requests = |seen: &Seen| -> BTreeSet<(String, String)> {
                    let sent = seen.sent.iter();
                    sent.map(|(_, key, body)| (key.clone(), body.clone()))
                        .collect()
                };
                assert_eq!(requests(&seen), requests(&whole), "{what}");
                assert_eq!(seen.prepared, whole.prepared, "{what}");
            }
            dropped > 0
        });
        assert!(waits > 8, "{name}: only {waits} waits");
        total += waits;
    }
    println!("resumed: {total} waits, {uncounted} of them after a saved rejection");
    // One wait for the one rejection of three of the scenarios.
    assert_eq!(uncounted, 3);
    tally("resumed");
}

/// xorshift64*, so every seed replays exactly.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) % n
    }
}

/// Several futures dropped in one sync, at waits chosen at random.
#[test]
fn random_drops_leave_nothing_behind() {
    let mut dropped = 0;
    for seed in 0..400_u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let rows = [MIXED, FIRST_ONLY, REJECT_THEN_RETRY, ALL_QUEUES][rng.below(4) as usize];
        let after = [After::GoOn, After::Fail, After::Quiet][rng.below(3) as usize];
        let cuts = 1 + rng.below(6);
        let at: Vec<usize> = (0..cuts).map(|_| rng.below(70) as usize).collect();
        let mut run = Run::of(rows).cut(at.clone(), after);
        run.command = rng.below(2) == 0;
        run.refresh = rng.below(2) == 0;
        run.scan_limit = [Some(1), Some(2), Some(8), None][rng.below(4) as usize];
        let what = format!("seed {seed}: {after:?} at {at:?} with {:?}", run.scan_limit);
        dropped += attempt(|| run.go(&what).1).unwrap_or(1);
    }
    println!("random: {dropped} futures dropped in 400 syncs");
    tally("random");
    assert!(dropped > 400);
}

/// The parts of a sync that outlive one engine.
struct Account {
    time: Time,
    db: Rc<Db>,
    seen: Rc<RefCell<Seen>>,
    refused: Rc<RefCell<BTreeSet<String>>>,
}

impl Account {
    fn new(rows: Rows, command: bool) -> Self {
        Self {
            time: Time::new(),
            db: Rc::new(seeded(rows, command)),
            seen: Rc::default(),
            refused: Rc::default(),
        }
    }

    fn handler(&self) -> Notes {
        Notes {
            db: self.db.clone(),
            seen: self.seen.clone(),
            time: self.time.clone(),
            scans: Cut::never(),
            rest: Cut::never(),
            after: After::GoOn,
            refused: self.refused.clone(),
            kind: None,
        }
    }

    /// A new engine on the same store, run until it rests.
    fn finish(&self, what: &str) {
        let engine = AsyncEngine::new(self.time.options(Some(8)));
        let handle = engine.handle();
        self.db.notify(engine.waker());
        handle.refresh();
        let woken = woken();
        let mut running: Pin<&mut dyn Future<Output = ()>> =
            pin!(engine.run(self.time.clone(), self.handler()));
        assert!(!drive(
            &mut running,
            &woken,
            &self.time,
            &handle,
            &self.seen
        ));
        check(&self.db, &handle, &self.seen.borrow(), MIXED, true, what);
    }
}

/// The host drops the whole engine at one of its waits and starts a new
/// one on the same store. Whether that wait exists.
fn engine_dropped(at: usize) -> bool {
    let account = Account::new(MIXED, true);
    let first = AsyncEngine::new(account.time.options(Some(8)));
    let old = first.handle();
    account.db.notify(first.waker());
    old.refresh();
    let cut = Cut::at([at]);
    let woken = woken();
    {
        let run = first.run(account.time.clone(), account.handler());
        let mut running: Pin<&mut dyn Future<Output = ()>> = pin!(async {
            cut.guard(run).await;
        });
        let ended = drive(&mut running, &woken, &account.time, &old, &account.seen);
        assert_eq!(ended, cut.cuts.get() == 1);
    }
    let dropped = cut.cuts.get() == 1;
    // Nothing is left of the engine, whatever it was doing.
    assert_eq!(
        Arc::strong_count(&woken),
        1,
        "dropped at {at}: a waker is kept"
    );
    if dropped {
        assert!(!old.is_syncing(), "dropped at {at}: still syncing");
        account.seen.borrow_mut().in_job = false;
        old.wake();
        old.refresh();
        assert!(!old.is_syncing(), "dropped at {at}: a request revived it");
    }
    account.finish(&format!("engine dropped at {at}"));
    dropped
}

#[test]
fn a_host_can_drop_the_engine_at_any_wait() {
    let points = every_wait(engine_dropped);
    println!("engine dropped: {points} waits");
    tally("engine dropped");
    assert!(points > 40, "only {points} waits");
}

/// The host stops the engine while it is at one of its waits. Whether
/// that wait exists. A stop lets the step in progress finish, and until
/// the job has ended, the handle goes on saying that it runs.
fn engine_stopped(at: usize) -> bool {
    let account = Account::new(MIXED, true);
    let engine = AsyncEngine::new(account.time.options(Some(8)));
    let handle = engine.handle();
    account.db.notify(engine.waker());
    handle.refresh();
    let woken = woken();
    let stopped = {
        let mut running: Pin<&mut dyn Future<Output = ()>> =
            pin!(engine.run(account.time.clone(), account.handler()));
        let waker = Waker::from(woken.clone());
        let mut context = Context::from_waker(&waker);
        let mut stopped = false;
        let mut ended = false;
        for waits in 0..10_000 {
            account.time.next.set(None);
            if running.as_mut().poll(&mut context).is_ready() {
                ended = true;
                break;
            }
            let in_job = account.seen.borrow().in_job;
            assert_eq!(handle.is_syncing(), in_job, "stop at {at}: before it");
            if waits == at && !stopped {
                handle.stop();
                stopped = true;
                // The job did not end because a stop was asked for.
                assert_eq!(handle.is_syncing(), in_job, "stop at {at}: right after it");
            }
            if !stopped && !woken.0.swap(false, Ordering::SeqCst) {
                match account.time.next.take() {
                    Some(deadline) => *account.time.now.lock().unwrap() = deadline,
                    None => break,
                }
            }
        }
        assert_eq!(
            ended, stopped,
            "stop at {at}: the engine must end, and only then"
        );
        stopped
    };
    assert!(
        !handle.is_syncing(),
        "stop at {at}: still syncing after the end"
    );
    assert!(
        !account.seen.borrow().in_job,
        "stop at {at}: a job never finished"
    );
    assert_eq!(
        Arc::strong_count(&woken),
        1,
        "stop at {at}: a waker is kept"
    );
    handle.wake();
    assert!(!handle.is_syncing(), "stop at {at}: a request revived it");
    account.finish(&format!("engine stopped at {at}"));
    stopped
}

#[test]
fn a_host_can_stop_the_engine_at_any_wait() {
    let points = every_wait(engine_stopped);
    println!("engine stopped: {points} waits");
    tally("engine stopped");
    assert!(points > 40, "only {points} waits");
}

/// The store goes on to another engine, and tells that one of new work.
#[test]
fn a_store_tells_the_engine_it_was_last_given() {
    let account = Account::new(&[], false);
    let write = |key: &str| {
        let key = key.to_string();
        let memory = account.db.memory();
        let written = memory.write(|tx| QUEUES[1].schedule(tx, key, "user"));
        written.unwrap();
    };
    let sent = || -> Vec<String> {
        let seen = account.seen.borrow();
        seen.sent.iter().map(|sent| sent.1.clone()).collect()
    };

    let first = AsyncEngine::new(account.time.options(Some(8)));
    let old = first.handle();
    account.db.notify(first.waker());
    let woken = woken();
    {
        let mut running: Pin<&mut dyn Future<Output = ()>> =
            pin!(first.run(account.time.clone(), account.handler()));
        assert!(!drive(
            &mut running,
            &woken,
            &account.time,
            &old,
            &account.seen
        ));
        write("a");
        assert!(!drive(
            &mut running,
            &woken,
            &account.time,
            &old,
            &account.seen
        ));
        assert_eq!(sent(), ["a"]);
        // The engine holds the waker while it waits for a request.
        assert!(Arc::strong_count(&woken) > 1);
    }
    assert_eq!(Arc::strong_count(&woken), 1);

    let second = AsyncEngine::new(account.time.options(Some(8)));
    let handle = second.handle();
    let waker = second.waker();
    let mut running: Pin<&mut dyn Future<Output = ()>> =
        pin!(second.run(account.time.clone(), account.handler()));
    assert!(!drive(
        &mut running,
        &woken,
        &account.time,
        &handle,
        &account.seen
    ));
    // The store still tells the first engine, which is gone.
    write("c");
    assert!(!drive(
        &mut running,
        &woken,
        &account.time,
        &handle,
        &account.seen
    ));
    assert_eq!(sent(), ["a"]);
    account.db.notify(waker);
    write("d");
    assert!(!drive(
        &mut running,
        &woken,
        &account.time,
        &handle,
        &account.seen
    ));
    assert_eq!(sent(), ["a", "c", "d"]);
    assert_eq!(queued(&account.db), 0);
}
