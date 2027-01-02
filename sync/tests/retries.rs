//! The real `Runner`, `Driver` and outbox under random faults, on a
//! simulated clock. Unlike the model in `tests/driver.rs`, nothing about
//! the runner's retry bookkeeping is imitated here.
//!
//! The simulation knows no storage. It runs on every [`Fixture`]: a SQLite
//! file and rows in memory. It also runs on a store whose transactions are
//! awaited, and must take the same path there.
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use whit_sync::memory::{AsyncMemory, DeclaredTx, Memory, MemoryTx};
use whit_sync::{
    AsyncStore, Backend, Backoff, Batch, Decision, Declare, Declared, Driver, Error, Event,
    Failure, Key, Next, Outbox, Prepare, Pull, Push, Report, Revision, Runner, Step, StepFailure,
    Store, SyncTx, Tx,
};

const NOTES: Outbox<String, String> = Outbox::new("notes");
const FEED: Pull = Pull::new("feed");
const SECOND: Duration = Duration::from_secs(1);
/// Faults stop here. Credentials are renewed at the same time.
const FAULTS: Duration = Duration::from_secs(10 * 60);
/// `Backoff::default().max()`, plus time for the last jobs.
const SETTLE: Duration = Duration::from_secs(300 + 10);
/// Further jobs that start at one instant without any progress. The
/// driver may retry once at once, for example after a stale outage. A
/// deadline in the past must not start more.
const STALL: u32 = 2;

/// A store that can refuse to save acknowledgements, which are the
/// removals of delivered rows.
trait Fixture: Store<Backend: Faults, Error = Fault<Self>> + Sized {
    fn open(dir: &tempfile::TempDir) -> Self;
    fn ack_fault(&self) -> bool;
    fn set_ack_fault(&self, on: bool);
}

type Fault<S> = <<S as Store>::Backend as Backend>::Error;

trait Faults: Backend {
    /// Whether `apply` has to fail the acknowledgement itself, because
    /// the storage has no way to refuse the removal.
    fn refuses_ack(tx: &Self::Tx<'_>) -> bool;
}

/// The application data is the fault switch.
impl Faults for Memory<bool> {
    fn refuses_ack(tx: &MemoryTx<bool>) -> bool {
        *tx.app()
    }
}

impl Fixture for Memory<bool> {
    fn open(_: &tempfile::TempDir) -> Self {
        Self::default()
    }
    fn ack_fault(&self) -> bool {
        self.read(|tx| Ok(*tx.app())).unwrap()
    }
    fn set_ack_fault(&self, on: bool) {
        self.write(|tx| {
            *tx.app_mut()? = on;
            Ok(())
        })
        .unwrap();
    }
}

#[cfg(feature = "sqlite")]
mod sqlite {
    use super::{Faults, Fixture};
    use whit_sqlite::{Config, Database, Session};
    use whit_sync::{SCHEMA, Sqlite};

    /// A SQLite trigger refuses acknowledgements while `faults.ack` is set.
    const ACK_FAULT: &str = "CREATE TABLE faults(ack INTEGER NOT NULL);
    INSERT INTO faults VALUES(0);
    CREATE TRIGGER fail_ack BEFORE DELETE ON sync_outbox WHEN (SELECT ack FROM faults)
    BEGIN SELECT RAISE(ABORT, 'cannot save acknowledgement'); END;";

    impl Faults for Sqlite {
        fn refuses_ack(_: &Session<'_>) -> bool {
            false
        }
    }

    impl Fixture for Database {
        fn open(dir: &tempfile::TempDir) -> Self {
            let migrations = [SCHEMA, ACK_FAULT];
            Database::open(dir.path().join("test.db"), Config::default(), &migrations).unwrap()
        }
        fn ack_fault(&self) -> bool {
            self.read(|tx| tx.one("SELECT ack FROM faults", [], |r| r.get(0)))
                .unwrap()
        }
        fn set_ack_fault(&self, on: bool) {
            self.write(|tx| tx.execute("UPDATE faults SET ack=?1", [on]))
                .unwrap();
        }
    }
}

/// What the simulation does with a store, each call to its end. A store
/// with awaited transactions is driven until each call resolves.
trait Lane: Sized {
    fn open(dir: &tempfile::TempDir) -> Self;
    fn ack_fault(&self) -> bool;
    fn set_ack_fault(&self, on: bool);
    fn schedule(&self, key: String);
    fn pending(&self) -> usize;
    /// Commit one pulled range, which can remove the request of `victim`.
    fn import(&self, from: i64, victim: Option<String>);
    /// Send every delivery of one push step. `answer` returns the reply
    /// to the next request and the time of that reply. Returns what was
    /// sent, and the answer whose settlement failed, which ends the step.
    fn drain(
        &self,
        batch: &mut Batch,
        answer: &mut dyn FnMut() -> (Answer, Duration),
    ) -> (Vec<(Duration, String, bool)>, Option<Answer>);
}

impl<S: Fixture> Lane for S {
    fn open(dir: &tempfile::TempDir) -> Self {
        Fixture::open(dir)
    }
    fn ack_fault(&self) -> bool {
        Fixture::ack_fault(self)
    }
    fn set_ack_fault(&self, on: bool) {
        Fixture::set_ack_fault(self, on);
    }
    fn schedule(&self, key: String) {
        let scheduled = |tx: &Tx<'_, S>| NOTES.schedule(tx, key, "user");
        assert!(self.write(scheduled).is_ok());
    }
    fn pending(&self) -> usize {
        let rows = |tx: &Tx<'_, S>| tx.page("notes", 0, i64::MAX, usize::MAX);
        self.read(rows).map_or_else(|_| panic!(), |rows| rows.len())
    }
    fn import(&self, from: i64, victim: Option<String>) {
        let imported = FEED.commit(self, from, from + 1, |tx| {
            if let Some(victim) = victim
                && let Some(row) = tx.find("notes", &Key::Text(victim))?
            {
                tx.remove(row.seq)?;
            }
            Ok(())
        });
        assert!(imported.is_ok());
    }
    fn drain(
        &self,
        batch: &mut Batch,
        answer: &mut dyn FnMut() -> (Answer, Duration),
    ) -> (Vec<(Duration, String, bool)>, Option<Answer>) {
        let mut sent = Vec::new();
        let mut pending = NOTES.deliveries(self, &Remote, batch);
        while let Some(delivery) = pending.next().unwrap_or_else(|_| panic!()) {
            let (answer, at) = answer();
            let key = delivery.request().0.clone();
            let saved = delivery.settle(answer).is_ok();
            sent.push((at, key, saved));
            if !saved {
                return (sent, Some(answer));
            }
        }
        (sent, None)
    }
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
    }
}

/// Rows behind awaited transactions. The fault switch is the value "ack".
struct Awaited(AsyncMemory<bool>);

impl Faults for AsyncMemory<bool> {
    fn refuses_ack(tx: &DeclaredTx<'_, bool>) -> bool {
        matches!(tx.value("ack"), Ok(Some(true)))
    }
}

/// Only `apply` reads the switch.
impl Declare<String, String, Answer> for Remote {
    type Needs = Vec<String>;
    fn prepare_needs(&self, _: &String) -> Declared<Vec<String>> {
        Declared::default()
    }
    fn apply_needs(&self, _: &String, _: &String, _: &Answer) -> Declared<Vec<String>> {
        Declared::app(vec!["ack".into()])
    }
}

impl Lane for Awaited {
    fn open(_: &tempfile::TempDir) -> Self {
        Self(AsyncMemory::default())
    }
    fn ack_fault(&self) -> bool {
        let read = self.0.memory().read(|tx| Ok(tx.app().get("ack").copied()));
        read == Ok(Some(true))
    }
    fn set_ack_fault(&self, on: bool) {
        let needs = Declared::app(vec!["ack".into()]);
        let set = self.0.write(needs, |tx| tx.set_value("ack", Some(on)));
        assert!(block_on(set).is_ok());
    }
    fn schedule(&self, key: String) {
        let needs = Declared::default().and(NOTES.row(&key));
        let scheduled = self.0.write(needs, |tx| NOTES.schedule(tx, key, "user"));
        assert!(block_on(scheduled).is_ok());
    }
    fn pending(&self) -> usize {
        let rows = self
            .0
            .memory()
            .read(|tx| tx.page("notes", 0, i64::MAX, usize::MAX));
        rows.map_or_else(|_| panic!(), |rows| rows.len())
    }
    fn import(&self, from: i64, victim: Option<String>) {
        // The import says which request it may remove before it opens.
        let mut needs = Declared::default();
        if let Some(victim) = &victim {
            needs = needs.and(NOTES.row(victim));
        }
        let imported = FEED.commit_async(&self.0, from, from + 1, needs, |tx| {
            if let Some(victim) = victim
                && let Some(row) = tx.find("notes", &Key::Text(victim))?
            {
                tx.remove(row.seq)?;
            }
            Ok(())
        });
        assert!(block_on(imported).is_ok());
    }
    fn drain(
        &self,
        batch: &mut Batch,
        answer: &mut dyn FnMut() -> (Answer, Duration),
    ) -> (Vec<(Duration, String, bool)>, Option<Answer>) {
        block_on(async {
            let mut sent = Vec::new();
            let mut pending = NOTES.deliveries_async(&self.0, &Remote, batch);
            while let Some(delivery) = pending.next().await.unwrap_or_else(|_| panic!()) {
                let (answer, at) = answer();
                let key = delivery.request().0.clone();
                let saved = delivery.settle(answer).await.is_ok();
                sent.push((at, key, saved));
                if !saved {
                    return (sent, Some(answer));
                }
            }
            (sent, None)
        })
    }
}

#[derive(Clone, Copy, Debug)]
enum Answer {
    Done,
    Retry,
    Stop(Failure),
}

struct Remote;
impl<B: Faults> Push<B, String, String> for Remote {
    type Error = B::Error;
    type Reply = Answer;
    fn owner(&self) -> &str {
        "user"
    }
    fn prepare(&self, _: &B::Tx<'_>, key: &String) -> Result<Prepare<String>, B::Error> {
        Ok(Prepare::Ready(key.clone()))
    }
    fn apply(
        &self,
        tx: &B::Tx<'_>,
        _: &String,
        _: &String,
        answer: Answer,
        revision: Revision,
    ) -> Result<Decision<B::Error>, B::Error> {
        Ok(match answer {
            // Only the acknowledgement of a current edit removes its row.
            Answer::Done if revision == Revision::Current && B::refuses_ack(tx) => {
                return Err(Error::Invalid("cannot save acknowledgement").into());
            }
            Answer::Done => Decision::Done,
            Answer::Retry => Decision::Retry,
            Answer::Stop(_) => Decision::Stop(Error::Invalid("stop").into()),
        })
    }
}

/// xorshift64*, so every seed replays exactly.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

struct World<S> {
    db: std::rc::Rc<S>,
    runner: Runner,
    driver: Driver,
    rng: Rng,
    start: Instant,
    clock: Arc<Mutex<Instant>>,
    cursor: i64,
    jobs: u32,
    /// Every request sent: when, for which key, and whether its reply
    /// was saved.
    sent: Vec<(Duration, String, bool)>,
    /// Hold every pull back, as for a request in a newer format.
    hold_pulls: bool,
}

impl<S: Lane> World<S> {
    fn new(dir: &tempfile::TempDir, seed: u64) -> Self {
        let start = Instant::now();
        let clock = Arc::new(Mutex::new(start));
        let time = clock.clone();
        Self {
            db: std::rc::Rc::new(S::open(dir)),
            runner: Runner::with_clock(Backoff::default(), Arc::new(move || *time.lock().unwrap())),
            driver: Driver::default(),
            rng: Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1),
            start,
            clock,
            cursor: 0,
            jobs: 0,
            sent: Vec::new(),
            hold_pulls: false,
        }
    }

    fn now(&self) -> Instant {
        *self.clock.lock().unwrap()
    }

    fn elapsed(&self) -> Duration {
        self.now() - self.start
    }

    fn faulty(&self) -> bool {
        self.elapsed() < FAULTS
    }

    fn advance(&self, by: Duration) {
        *self.clock.lock().unwrap() += by;
    }

    fn event(&mut self, event: Event) {
        if event == Event::Resumed {
            self.runner.retry_now();
        }
        let now = self.now();
        self.driver.on_event(event, now);
    }

    fn pending(&self) -> usize {
        self.db.pending()
    }

    /// Something outside the sync loop happens.
    fn outside(&mut self) {
        match self.rng.below(10) {
            0..=4 => {
                let key = format!("k{}", self.rng.below(6));
                self.schedule(key);
                self.event(Event::Scheduled);
            }
            5 => self.event(Event::Refresh),
            6 if self.faulty() => self.event(Event::Resumed),
            7 if self.faulty() => self.event(Event::Authorized),
            8 if self.faulty() => self.hold_pulls = !self.hold_pulls,
            _ => {}
        }
    }

    /// The server's answer to one request.
    fn answer(&mut self) -> Answer {
        if !self.faulty() {
            return Answer::Done;
        }
        match self.rng.below(10) {
            0..=3 => Answer::Done,
            4..=6 => Answer::Retry,
            7 => Answer::Stop(Failure::Transient),
            8 => Answer::Stop(Failure::Outage),
            _ => Answer::Stop(Failure::Unauthorized),
        }
    }

    fn schedule(&self, key: String) {
        self.db.schedule(key);
    }

    /// The pull imports a remote deletion of a request, frozen or not.
    fn pull(&mut self) -> Result<(), Failure> {
        if self.faulty() && self.rng.chance(20) {
            return Err(Failure::Transient);
        }
        let victim = format!("k{}", self.rng.below(6));
        let remove = self.rng.chance(30);
        let from = self.cursor;
        // Only acknowledgements fail, not the import.
        let ack_fault = self.db.ack_fault();
        if ack_fault {
            self.db.set_ack_fault(false);
        }
        self.db.import(from, remove.then_some(victim));
        if ack_fault {
            self.db.set_ack_fault(true);
        }
        self.cursor += 1;
        // A slow pull lets retry deadlines pass during the job.
        let took = SECOND * self.rng.below(3) as u32;
        self.advance(took);
        Ok(())
    }

    /// Run one job the way a host would, with the real runner.
    fn job(&mut self, sync: bool) -> Report {
        self.jobs += 1;
        let runner = std::mem::take(&mut self.runner);
        let mut run = runner.start();
        if self.rng.chance(30) {
            run.limit_scans(1);
        }
        let mut failure = None;
        let mut pulled = false;
        if self.faulty() && self.rng.chance(5) {
            // The step fails before it opens the queue.
            let _ = run.next_push();
            failure = Some(StepFailure::Push(Failure::Transient));
        }
        let ack_fault = self.faulty() && self.rng.chance(10);
        if ack_fault {
            self.db.set_ack_fault(true);
        }
        let db = self.db.clone();
        'steps: while failure.is_none() {
            let step = if sync {
                run.next_step()
            } else {
                run.next_push().map(Step::Push)
            };
            match step {
                None => break,
                Some(Step::Push(batch)) => {
                    let mut answer = || {
                        let took = SECOND * self.rng.below(2) as u32;
                        self.advance(took);
                        (self.answer(), self.elapsed())
                    };
                    let (sent, failed) = db.drain(batch, &mut answer);
                    self.sent.extend(sent);
                    if let Some(answer) = failed {
                        let f = match answer {
                            Answer::Stop(f) => f,
                            // The acknowledgement rolled back.
                            _ => Failure::Transient,
                        };
                        failure = Some(StepFailure::Push(f));
                        break 'steps;
                    }
                }
                Some(Step::Pull(_)) => {
                    // The host may also hold the pull back on purpose,
                    // which neither pulls nor fails.
                    if !self.hold_pulls {
                        match self.pull() {
                            Ok(()) => pulled = true,
                            Err(f) => failure = Some(StepFailure::Pull(f)),
                        }
                    }
                    if self.faulty() && self.rng.chance(30) {
                        // A write during the pull asks this run for
                        // another push through a concurrent `Runner::start` alone, so
                        // the driver does not hear of it.
                        let key = format!("k{}", self.rng.below(6));
                        self.schedule(key);
                        drop(runner.start());
                    }
                }
            }
        }
        if ack_fault {
            self.db.set_ack_fault(false);
        }
        let mut report = Report::from_batch(&run.batch);
        if pulled {
            report = report.pulled();
        }
        if let Some(f) = failure {
            report = report.failed(f);
        }
        drop(run);
        self.runner = runner;
        report
    }
}

fn simulate<S: Lane>(seed: u64) -> Vec<(Duration, String, bool)> {
    let dir = tempfile::tempdir().unwrap();
    let mut world = World::<S>::new(&dir, seed);
    world.event(Event::Resumed);
    let mut stalled = (world.now(), 0);
    let mut renewed = false;
    while world.elapsed() < FAULTS + SETTLE {
        if !renewed && !world.faulty() {
            // Faults are over. New credentials replace refused ones.
            renewed = true;
            world.hold_pulls = false;
            world.event(Event::Authorized);
        }
        // Outside events arrive at random times between jobs.
        let gap = Duration::from_millis(world.rng.below(4000));
        let now = world.now();
        let next = world.driver.poll(now);
        let (job, sync) = match next {
            Next::Push(job) => (job, false),
            Next::Sync(job) => (job, true),
            Next::WaitUntil(at) => {
                world.advance((at - now).min(gap));
                if world.faulty() {
                    world.outside();
                }
                continue;
            }
            Next::Idle => {
                // Only a delivery the runner can attempt again may use up
                // an alarm, so idling leaves nothing behind unless the
                // driver waits for new credentials.
                assert!(
                    world.driver.is_unauthorized() || world.pending() == 0,
                    "seed {seed}: idle with requests left at {:?}",
                    world.elapsed()
                );
                world.advance(gap);
                if world.faulty() {
                    world.outside();
                }
                continue;
            }
        };
        let report = world.job(sync);
        let end = world.now();
        world.driver.on_event(Event::Completed(job, report), end);
        if report.push.progressed || report.pulled || end != stalled.0 {
            stalled = (end, 0);
        } else {
            stalled.1 += 1;
            assert!(
                stalled.1 <= STALL,
                "seed {seed}: jobs repeat without progress at {:?}",
                world.elapsed()
            );
        }
    }
    assert_eq!(
        world.pending(),
        0,
        "seed {seed}: requests left {SETTLE:?} after the faults ended"
    );
    assert!(world.jobs > 10, "seed {seed}: only {} jobs", world.jobs);
    world.sent
}

fn random_faults_with_the_real_runner_still_deliver_everything<S: Lane>() {
    // Each seed is independent and mostly waits on its store.
    const THREADS: u64 = 4;
    std::thread::scope(|scope| {
        for first in 0..THREADS {
            scope.spawn(move || {
                for seed in (first..100).step_by(THREADS as usize) {
                    simulate::<S>(seed);
                }
            });
        }
    });
}

#[test]
fn random_faults_in_memory() {
    random_faults_with_the_real_runner_still_deliver_everything::<Memory<bool>>();
}

#[cfg(feature = "sqlite")]
#[test]
fn random_faults_in_sqlite() {
    random_faults_with_the_real_runner_still_deliver_everything::<whit_sqlite::Database>();
}

#[test]
fn random_faults_in_an_awaited_store() {
    random_faults_with_the_real_runner_still_deliver_everything::<Awaited>();
}

/// Awaiting the store changes nothing: every seed sends the same requests
/// at the same times and saves the same replies as without.
#[test]
fn an_awaited_store_sends_the_same_requests() {
    for seed in 0..100 {
        let awaited = simulate::<Awaited>(seed);
        assert!(
            awaited.len() > 10,
            "seed {seed}: only {} requests",
            awaited.len()
        );
        assert!(
            awaited == simulate::<Memory<bool>>(seed),
            "seed {seed}: the stores took different paths"
        );
    }
}

/// The decisions do not depend on the store: the same seed sends the same
/// requests at the same times and saves the same replies.
#[cfg(feature = "sqlite")]
#[test]
fn both_stores_send_the_same_requests() {
    for seed in 0..16 {
        let memory = simulate::<Memory<bool>>(seed);
        assert!(
            memory.len() > 10,
            "seed {seed}: only {} requests",
            memory.len()
        );
        assert!(
            memory == simulate::<whit_sqlite::Database>(seed),
            "seed {seed}: the stores took different paths"
        );
    }
}
