//! One push job over an awaited store, in which the host may drop the
//! scan's future at any wait, the store may undo a write after running
//! its callback, and the application may schedule a key again, in every
//! order a small budget allows and at random with a larger one.
//!
//! The README is the contract:
//!
//! - Only a committed rejection is counted, and `on_prepare_rejected`
//!   runs once a rejection commits. So at no time does a run count or
//!   announce more rejections than the store holds.
//! - A run that reports progress made some: it sent a request, or the
//!   store holds a rejection it committed.
//! - No request is left with nothing to send it. After the job, with no
//!   further drop and no notice from outside except those of the writes
//!   themselves, the driver's jobs empty the queue.
//!
//! Nothing here is copied from the code under test: what the store holds
//! is read from the store, and the rejections that committed are counted
//! by the marker that `prepare` writes in the same transaction.
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;
use whit_sync::memory::{AsyncMemory, DeclaredTx};
use whit_sync::{
    AsyncStore, Backend, Backoff, Batch, Decision, Declare, Declared, Driver, Error, Event,
    Failure, Instant, Next, Outbox, Prepare, Push, Read, Report, Revision, Runner, StepFailure,
    Store, SyncTx,
};

const NOTES: Outbox<String, String> = Outbox::new("notes");
/// "r" is rejected by `prepare`, which records that in the store. "n"
/// and "m" are sent.
const KEYS: [&str; 3] = ["r", "n", "m"];
const SECOND: Duration = Duration::from_secs(1);

/// What happens at one wait of the scan, before it is polled again.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    /// The application schedules this key again.
    Schedule(usize),
    /// The store undoes its next write after running the callback.
    Undo,
    /// The host drops `next` and calls it again on the same scan.
    DropNext,
    /// The host drops the scan too and starts another with the same batch.
    DropScan,
    /// The host drops the scan and ends the step without a word.
    EndStep,
}

impl Act {
    fn drops(self) -> bool {
        matches!(self, Act::DropNext | Act::DropScan | Act::EndStep)
    }
}

/// An awaited store that can undo a write after its callback ran, as a
/// transaction that aborts at its commit.
struct Flaky {
    store: AsyncMemory<u32>,
    undo: Cell<bool>,
}

impl Backend for Flaky {
    type Error = Error;
    type Tx<'a> = DeclaredTx<'a, u32>;
}

impl AsyncStore for Flaky {
    type Backend = Self;
    type Error = Error;
    type Needs = Vec<String>;

    async fn read<T>(
        &self,
        rows: Vec<Read>,
        f: impl FnOnce(&DeclaredTx<'_, u32>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.store.read(rows, f).await
    }

    async fn write<T>(
        &self,
        needs: Declared<Vec<String>>,
        f: impl FnOnce(&DeclaredTx<'_, u32>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let undo = &self.undo;
        let write = self.store.write(needs, |tx| {
            let value = f(tx)?;
            if undo.replace(false) {
                return Err(Error::Invalid("the store undid the write"));
            }
            Ok(value)
        });
        write.await
    }
}

#[derive(Default)]
struct Seen {
    /// Every request sent, as its key.
    sent: Vec<String>,
    /// Calls of `on_prepare_rejected`.
    announced: u32,
}

struct Remote(Rc<RefCell<Seen>>);

impl Push<Flaky, String, String> for Remote {
    type Error = Error;
    type Reply = ();
    fn owner(&self) -> &str {
        "user"
    }
    fn prepare(&self, tx: &DeclaredTx<'_, u32>, key: &String) -> Result<Prepare<String>, Error> {
        if key != "r" {
            return Ok(Prepare::Ready(key.clone()));
        }
        // The rejection is stored with the row's removal, or not at all.
        let rejected = tx.value("rejected")?.unwrap_or(0);
        tx.set_value("rejected", Some(rejected + 1))?;
        Ok(Prepare::Reject("edit.invalid"))
    }
    fn on_prepare_rejected(&self, _: &'static str) {
        self.0.borrow_mut().announced += 1;
    }
    fn apply(
        &self,
        _: &DeclaredTx<'_, u32>,
        _: &String,
        _: &String,
        (): (),
        _: Revision,
    ) -> Result<Decision<Error>, Error> {
        Ok(Decision::Done)
    }
}

impl Declare<String, String, ()> for Remote {
    type Needs = Vec<String>;
    fn prepare_needs(&self, _: &String) -> Declared<Vec<String>> {
        Declared::app(vec!["rejected".into()])
    }
    fn apply_needs(&self, _: &String, _: &String, _: &()) -> Declared<Vec<String>> {
        Declared::default()
    }
}

/// One account on a simulated clock.
struct World {
    db: Flaky,
    seen: Rc<RefCell<Seen>>,
    clock: Arc<Mutex<Instant>>,
    driver: RefCell<Driver>,
    runner: Runner,
    /// The acts still to come, as (wait, act), in order.
    plan: RefCell<Vec<(usize, Act)>>,
    waits: Cell<usize>,
    /// Acts of the plan that found their wait.
    used: Cell<usize>,
    what: String,
}

impl World {
    fn new(initial: &[usize], plan: &[(usize, Act)]) -> Self {
        let clock = Arc::new(Mutex::new(Instant::now()));
        let time = clock.clone();
        let backoff = Backoff::new(SECOND, 4 * SECOND).unwrap();
        let world = Self {
            db: Flaky {
                store: AsyncMemory::default(),
                undo: Cell::new(false),
            },
            seen: Rc::default(),
            clock,
            driver: RefCell::new(Driver::new(backoff)),
            runner: Runner::with_clock(backoff, Arc::new(move || *time.lock().unwrap())),
            plan: RefCell::new(plan.iter().rev().copied().collect()),
            waits: Cell::new(0),
            used: Cell::new(0),
            what: format!("{initial:?} with {plan:?}"),
        };
        world.event(Event::Resumed);
        for key in initial {
            world.schedule(*key);
        }
        world
    }

    fn now(&self) -> Instant {
        *self.clock.lock().unwrap()
    }

    fn event(&self, event: Event) {
        self.driver.borrow_mut().on_event(event, self.now());
    }

    /// A write of the application. Its notice reaches the driver, as the
    /// store's notice of new work does.
    fn schedule(&self, key: usize) {
        let memory = self.db.store.memory();
        let written = memory.write(|tx| NOTES.schedule(tx, KEYS[key].to_string(), "user"));
        written.unwrap();
        self.event(Event::Scheduled);
    }

    fn queued(&self) -> usize {
        let memory = self.db.store.memory();
        memory
            .read(|tx| tx.page("notes", 0, i64::MAX, 64))
            .unwrap()
            .len()
    }

    /// The rejections the store holds.
    fn rejected(&self) -> u32 {
        let memory = self.db.store.memory();
        let rejected = memory.read(|tx| Ok(tx.app().get("rejected").copied()));
        rejected.unwrap().unwrap_or(0)
    }

    /// Wait for `future`, applying the plan's acts at each of its waits.
    /// `Err` with the act that dropped it.
    async fn guard<T>(&self, future: impl Future<Output = T>) -> Result<T, Act> {
        let mut future = pin!(future);
        std::future::poll_fn(|context| {
            if let Poll::Ready(value) = future.as_mut().poll(context) {
                return Poll::Ready(Ok(value));
            }
            let wait = self.waits.replace(self.waits.get() + 1);
            loop {
                let next = self.plan.borrow().last().copied();
                let Some((at, act)) = next.filter(|(at, _)| *at <= wait) else {
                    return Poll::Pending;
                };
                self.plan.borrow_mut().pop();
                if at < wait {
                    // Its wait never came.
                    continue;
                }
                self.used.set(self.used.get() + 1);
                match act {
                    Act::Schedule(key) => self.schedule(key),
                    Act::Undo => self.db.undo.set(true),
                    _ => return Poll::Ready(Err(act)),
                }
            }
        })
        .await
    }

    /// One push step. The host drains the queue as the README asks, with
    /// the drops of the plan.
    async fn push(&self, batch: &mut Batch) -> Result<(), Failure> {
        let remote = Remote(self.seen.clone());
        'scans: loop {
            let mut pending = NOTES.deliveries_async(&self.db, &remote, batch);
            loop {
                let delivery = match self.guard(pending.next()).await {
                    Ok(Ok(Some(delivery))) => delivery,
                    Ok(Ok(None)) => return Ok(()),
                    // The store failed. The step says so.
                    Ok(Err(_)) => return Err(Failure::Transient),
                    Err(Act::DropNext) => continue,
                    Err(Act::DropScan) => continue 'scans,
                    Err(_) => return Ok(()),
                };
                let key = delivery.request().0.clone();
                let settled = delivery.settle(()).await;
                settled.map_err(|_| Failure::Transient)?;
                // Sent and acknowledged in the store.
                self.seen.borrow_mut().sent.push(key);
            }
        }
    }

    /// One job of the driver, checked against what the store holds.
    async fn job(&self, scan_limit: Option<u32>) -> bool {
        let now = self.now();
        let polled = self.driver.borrow_mut().poll(now);
        let job = match polled {
            Next::Push(job) | Next::Sync(job) => job,
            Next::WaitUntil(deadline) => {
                *self.clock.lock().unwrap() = deadline;
                return true;
            }
            Next::Idle => return false,
        };
        let before = (self.rejected(), self.seen.borrow().sent.len());
        let mut run = self.runner.start();
        if let Some(limit) = scan_limit {
            run.limit_scans(limit);
        }
        let mut failure = None;
        while let Some(batch) = run.next_push() {
            if let Err(failed) = self.push(batch).await {
                failure = Some(StepFailure::Push(failed));
                break;
            }
        }
        let mut report = Report::from_batch(&run.batch);
        if let Some(failure) = failure {
            report = report.failed(failure);
        }
        let batch = match failure {
            Some(failure) => run.fail(failure.failure()),
            None => std::mem::take(&mut run.batch),
        };

        let what = &self.what;
        let committed = self.rejected() - before.0;
        let sent = self.seen.borrow().sent.len() - before.1;
        assert!(
            batch.rejected <= committed,
            "{what}: the run counts {} rejections, and the store holds {committed}",
            batch.rejected
        );
        assert!(
            self.seen.borrow().announced <= self.rejected(),
            "{what}: {} rejections were announced, and the store holds {}",
            self.seen.borrow().announced,
            self.rejected()
        );
        assert_eq!(batch.sent as usize, sent, "{what}: the sends of the run");
        assert!(
            !report.push.progressed || sent + committed as usize > 0,
            "{what}: the run reports progress, and nothing of it is in the store"
        );
        self.event(Event::Completed(job, report));
        true
    }

    /// The job with the plan's acts, then the driver's jobs until it has
    /// nothing to do. Nothing may be left then.
    async fn sync(&self, scan_limit: Option<u32>) {
        for _ in 0..200 {
            if !self.job(scan_limit).await {
                let what = &self.what;
                assert_eq!(
                    self.queued(),
                    0,
                    "{what}: the driver idles with requests left"
                );
                return;
            }
        }
        panic!("{}: the driver never comes to rest", self.what);
    }
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
    }
}

/// Run one plan. Whether each of its acts found its wait, and how many
/// waits the plan's job had.
fn run(initial: &[usize], plan: &[(usize, Act)], scan_limit: Option<u32>) -> (bool, usize) {
    let world = World::new(initial, plan);
    block_on(world.sync(scan_limit));
    (world.used.get() == plan.len(), world.waits.get())
}

/// With `WHIT_COUNT_FAILURES` set, a plan that breaks a promise is
/// counted instead of ending the test.
fn attempt(failed: &mut usize, case: impl FnOnce() -> (bool, usize)) -> (bool, usize) {
    if std::env::var_os("WHIT_COUNT_FAILURES").is_none() {
        return case();
    }
    std::panic::set_hook(Box::new(|_| {}));
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(case));
    outcome.unwrap_or_else(|_| {
        *failed += 1;
        (true, 0)
    })
}

const DROPS: [Act; 3] = [Act::DropNext, Act::DropScan, Act::EndStep];

/// Every plan with one undone write, one drop and one new schedule of
/// "r", at any waits and in any order that differs in effect.
#[test]
fn every_order_of_an_undone_write_a_drop_and_a_new_schedule() {
    let (_, waits) = run(&[0, 1], &[], Some(8));
    assert!(waits > 6, "only {waits} waits");
    // A dropped scan starts over, so a plan can have more waits.
    let last = waits + 4;
    let mut plans = 0;
    let mut failed = 0;
    let mut tried = |plan: &[(usize, Act)]| {
        let (used, _) = attempt(&mut failed, || run(&[0, 1], plan, Some(8)));
        plans += usize::from(used);
    };
    for drop_at in 0..last {
        for drop in DROPS {
            tried(&[(drop_at, drop)]);
            for undo_at in 0..=drop_at {
                tried(&[(undo_at, Act::Undo), (drop_at, drop)]);
                for schedule_at in undo_at..last {
                    // At the same wait, the schedule comes after the
                    // undo is armed and before a drop.
                    let mut plan = vec![
                        (undo_at, Act::Undo),
                        (schedule_at, Act::Schedule(0)),
                        (drop_at, drop),
                    ];
                    plan.sort_by_key(|(at, _)| *at);
                    tried(&plan);
                    // And right after the drop, before the scan goes on.
                    if schedule_at == drop_at {
                        plan = vec![
                            (undo_at, Act::Undo),
                            (drop_at, drop),
                            (drop_at + 1, Act::Schedule(0)),
                        ];
                        tried(&plan);
                    }
                }
            }
            for schedule_at in 0..last {
                let mut plan = vec![(schedule_at, Act::Schedule(0)), (drop_at, drop)];
                plan.sort_by_key(|(at, _)| *at);
                tried(&plan);
            }
        }
    }
    println!("every order: {plans} plans, {failed} failed");
    assert!(plans > 1000, "only {plans} plans");
    assert_eq!(failed, 0);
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

/// Longer plans at random: several drops, undone writes and schedules of
/// three keys, with and without a scan budget.
#[test]
fn random_drops_undone_writes_and_schedules() {
    let mut acts = 0;
    let mut dropped = 0;
    let mut failed = 0;
    let seeds: u64 = 20_000;
    for seed in 0..seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let initial: Vec<usize> = (0..1 + rng.below(3))
            .map(|_| rng.below(3) as usize)
            .collect();
        let mut plan: Vec<(usize, Act)> = (0..1 + rng.below(7))
            .map(|_| {
                let act = match rng.below(8) {
                    0 | 1 => Act::Schedule(rng.below(3) as usize),
                    2 | 3 => Act::Undo,
                    4 | 5 => Act::DropNext,
                    6 => Act::DropScan,
                    _ => Act::EndStep,
                };
                (rng.below(24) as usize, act)
            })
            .collect();
        plan.sort_by_key(|(at, _)| *at);
        let scan_limit = [Some(1), Some(2), Some(8), None][rng.below(4) as usize];
        attempt(&mut failed, || run(&initial, &plan, scan_limit));
        acts += plan.len();
        dropped += plan.iter().filter(|(_, act)| act.drops()).count();
    }
    println!("random: {seeds} plans with {acts} acts, {dropped} of them drops, {failed} failed");
    assert_eq!(failed, 0);
}

/// A `Push` whose `prepare` reads a row it did not declare, ignores the
/// error and rejects. The store undoes such a write.
struct Careless(Cell<u32>);

impl Push<Flaky, String, String> for Careless {
    type Error = Error;
    type Reply = ();
    fn owner(&self) -> &str {
        "user"
    }
    fn prepare(&self, tx: &DeclaredTx<'_, u32>, _: &String) -> Result<Prepare<String>, Error> {
        assert!(tx.value("missing").is_err());
        Ok(Prepare::Reject("edit.invalid"))
    }
    fn on_prepare_rejected(&self, _: &'static str) {
        self.0.set(self.0.get() + 1);
    }
    fn apply(
        &self,
        _: &DeclaredTx<'_, u32>,
        _: &String,
        _: &String,
        (): (),
        _: Revision,
    ) -> Result<Decision<Error>, Error> {
        unreachable!("nothing is sent")
    }
}

impl Declare<String, String, ()> for Careless {
    type Needs = Vec<String>;
    fn prepare_needs(&self, _: &String) -> Declared<Vec<String>> {
        Declared::default()
    }
    fn apply_needs(&self, _: &String, _: &String, _: &()) -> Declared<Vec<String>> {
        Declared::default()
    }
}

/// How a reservation's write comes to nothing.
#[derive(Clone, Copy, Debug)]
enum Undone {
    /// The callback read what it had not declared.
    Undeclared,
    /// The store aborted the transaction at its commit.
    Aborted,
}

/// Poll `next` until the store has run the reservation of "r" and undone
/// it, and drop the call before its answer. Then `after` acts on the
/// scan. Returns the batch's count of rejections, the calls of
/// `on_prepare_rejected` and the report of the run.
fn undone_then<P>(
    undone: Undone,
    push: &P,
    announced: impl Fn() -> u32,
    resume: bool,
) -> (u32, u32, Report)
where
    P: Push<Flaky, String, String, Error = Error, Reply = ()>
        + Declare<String, String, (), Needs = Vec<String>>,
{
    let world = World::new(&[0], &[]);
    let mut batch = Batch::default();
    {
        let mut scan = NOTES.deliveries_async(&world.db, push, &mut batch);
        {
            let mut next = pin!(scan.next());
            let mut context = Context::from_waker(Waker::noop());
            // The boundary, the page, and the write up to its answer.
            for poll in 0..4 {
                if poll == 3 {
                    world.db.undo.set(matches!(undone, Undone::Aborted));
                }
                assert!(next.as_mut().poll(&mut context).is_pending());
            }
        }
        assert_eq!(world.queued(), 1, "{undone:?}: the write was undone");
        if resume {
            // Another edit of the same key, which is not this scan's doing.
            world.schedule(0);
            let next = block_on(scan.next());
            assert!(
                matches!(next, Ok(None) | Err(_)),
                "{undone:?}: nothing to send"
            );
        }
    }
    (batch.rejected, announced(), Report::from_batch(&batch))
}

/// Dropping the scan must not count a rejection that the store undid.
#[test]
fn a_dropped_scan_does_not_count_a_rejection_that_was_undone() {
    let careless = Careless(Cell::new(0));
    let (rejected, announced, report) =
        undone_then(Undone::Undeclared, &careless, || careless.0.get(), false);
    assert_eq!((rejected, announced), (0, 0));
    assert!(!report.push.progressed && report.push.exhausted);

    let seen = Rc::new(RefCell::new(Seen::default()));
    let remote = Remote(seen.clone());
    let (rejected, announced, report) =
        undone_then(Undone::Aborted, &remote, || seen.borrow().announced, false);
    assert_eq!((rejected, announced), (0, 0));
    assert!(!report.push.progressed && report.push.exhausted);
}

/// A scan that goes on after a dropped `next` must not take another edit
/// of the row for proof that its own reservation was saved.
#[test]
fn a_resumed_scan_does_not_take_another_edit_for_its_own_commit() {
    let careless = Careless(Cell::new(0));
    let (rejected, announced, report) =
        undone_then(Undone::Undeclared, &careless, || careless.0.get(), true);
    assert_eq!((rejected, announced), (0, 0));
    assert!(!report.push.progressed);

    // With a store that undoes only once, the second reservation commits,
    // and that one is counted and announced.
    let seen = Rc::new(RefCell::new(Seen::default()));
    let remote = Remote(seen.clone());
    let (rejected, announced, report) =
        undone_then(Undone::Aborted, &remote, || seen.borrow().announced, true);
    assert_eq!((rejected, announced), (1, 1));
    assert!(report.push.progressed);
}
