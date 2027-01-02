//! The real Driver, Runner and outbox together, run the way the standard
//! Worker runs a job: over SQLite, over rows in memory, and over rows in
//! memory behind awaited transactions. Reports come from the actual batch, not from
//! a chosen outcome. Two keys, one second per tick, backoffs of one and two
//! seconds for deliveries and jobs, and budgets for every external input.
//!
//! A job is replayed from its start, so events can arrive while a delivery
//! waits for its reply or a pull runs. Between jobs the state is a snapshot
//! of the outbox rows, the Driver and the Runner's retries.
use super::super::*;
use crate::memory::{AsyncMemory, Memory, Rows};
use crate::{AsyncStore, Backend, Batch, Decision, Declare, Declared, Error, Key as Target};
use crate::{Outbox, Prepare, Push, Revision, Runner, Step, Store, SyncTx, Tx};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use whit_machine::{Graph, explore};

const NOTES: Outbox<String, String> = Outbox::new("notes");
const KEYS: [&str; 2] = ["a", "b"];
const SECOND: u64 = 1000;
// Jobs at one instant beyond what the inputs can explain mean a spin.
const SAME_INSTANT_JOBS: u8 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Reply {
    Done,
    Retry,
    Transient,
    Outage,
    /// The step drops the delivery without settling it and goes on.
    Drop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Pulled {
    Commit,
    Fail,
    /// The import deletes this key's request, frozen or not.
    Remove(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Action {
    Write(usize),
    Refresh,
    /// `Worker::resume`: the runner retries now, then the driver resumes.
    Resumed,
    Tick,
    Start,
    Reply(Reply),
    Pull(Pulled),
}
use Action::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Budget {
    writes: u8,
    faults: u8,
    pull_faults: u8,
    removals: u8,
    refreshes: u8,
    resumes: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Limits {
    budget: Budget,
    scan_limit: Option<u32>,
    ticks_per_job: u8,
}

/// Obligations from inputs and replies alone, never from the outbox rows,
/// the runner or the driver.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct History {
    /// A write that no `Done` for that write or a remote removal covers.
    owed: [bool; 2],
    writes: [u8; 2],
    /// The write a delivery froze, until a final decision or removal.
    frozen: [Option<u8>; 2],
    /// Consecutive `Retry` replies or drops and when the next attempt may start.
    failures: [u8; 2],
    not_before: [Option<u64>; 2],
    refresh_owed: bool,
    refresh_in_job: bool,
    jobs_at_instant: u8,
    ticks_in_job: u8,
}

impl History {
    fn forget(&mut self, k: usize) {
        self.frozen[k] = None;
        self.failures[k] = 0;
        self.not_before[k] = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Await {
    Reply(usize),
    Pull,
}

/// What a push step tells the model, and what the model answers.
enum Told {
    /// A request for this key is ready to send.
    Request(usize),
    /// The reply was settled, or the delivery dropped, with this result.
    Settled(Reply, bool),
}

enum Answer {
    Reply(Reply),
    /// No reply yet: the job waits here.
    Pause,
    Continue,
    /// The step failed.
    Stop,
}

/// A store whose outbox the model can copy and put back, driven to the
/// end of each call. A store with awaited transactions is polled until
/// the call resolves.
trait Rewind: Sized {
    type Saved: Clone + Default;
    fn open(dir: &std::path::Path) -> Self;
    fn save(&self) -> Self::Saved;
    fn restore(&self, saved: &Self::Saved);
    /// Each row as its `seq`, its target, and everything that decides its
    /// future. The numbers a row happened to get are left out of the last.
    fn rows(saved: &Self::Saved) -> Vec<(i64, String, String)>;
    fn schedule(&self, k: usize);
    /// A pull imports the removal of this key's request, frozen or not.
    fn remove(&self, k: usize);
    /// One push step. Whether the model paused or stopped it.
    fn deliver(&self, batch: &mut Batch, model: &mut dyn FnMut(Told) -> Answer) -> bool;
}

fn key_of(request: &str) -> usize {
    KEYS.iter().position(|k| *k == request).unwrap()
}

/// [`Rewind::schedule`], [`Rewind::remove`] and [`Rewind::deliver`] for
/// any synchronous store.
fn schedule<S: Store>(db: &S, k: usize) {
    let write = |tx: &Tx<'_, S>| Ok(NOTES.schedule(tx, KEYS[k].to_string(), "user")?);
    assert!(db.write(write).is_ok());
}

fn remove<S: Store>(db: &S, k: usize) {
    let remove = |tx: &Tx<'_, S>| {
        if let Some(row) = tx.find("notes", &Target::Text(KEYS[k].into()))? {
            tx.remove(row.seq)?;
        }
        Ok(())
    };
    assert!(db.write(remove).is_ok());
}

fn deliver<S>(db: &S, batch: &mut Batch, model: &mut dyn FnMut(Told) -> Answer) -> bool
where
    S: Store<Error = <<S as Store>::Backend as Backend>::Error>,
{
    let mut pending = NOTES.deliveries(db, &Remote, batch);
    while let Some(delivery) = pending.next().unwrap_or_else(|_| panic!("scan")) {
        let reply = match model(Told::Request(key_of(delivery.request().0))) {
            Answer::Reply(reply) => reply,
            _ => return true,
        };
        let saved = reply == Reply::Drop || delivery.settle(reply).is_ok();
        if !matches!(model(Told::Settled(reply, saved)), Answer::Continue) {
            return true;
        }
    }
    false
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

fn describe(saved: &Rows) -> Vec<(i64, String, String)> {
    let row = |(seq, row): (&i64, &crate::memory::Stored)| {
        let entry = &row.entry;
        let rest = (entry.revision, &entry.owner, &entry.frozen, entry.immutable);
        let future = format!("{:?}", (&row.target, rest, &row.checkpoint));
        (*seq, format!("{:?}", row.target), future)
    };
    saved.outbox.iter().map(row).collect()
}

/// The callbacks of [`Remote`] read no application data.
impl Declare<String, String, Reply> for Remote {
    type Needs = Vec<String>;
    fn prepare_needs(&self, _: &String) -> Declared<Vec<String>> {
        Declared::default()
    }
    fn apply_needs(&self, _: &String, _: &String, _: &Reply) -> Declared<Vec<String>> {
        Declared::default()
    }
}

impl Rewind for AsyncMemory<()> {
    type Saved = Rows;
    fn open(_: &std::path::Path) -> Self {
        Self::default()
    }
    fn save(&self) -> Rows {
        self.memory().rows()
    }
    fn restore(&self, saved: &Rows) {
        self.memory().set_rows(saved.clone());
    }
    fn rows(saved: &Rows) -> Vec<(i64, String, String)> {
        describe(saved)
    }
    fn schedule(&self, k: usize) {
        let key = KEYS[k].to_string();
        let needs = Declared::default().and(NOTES.row(&key));
        let write = self.write(needs, |tx| NOTES.schedule(tx, key, "user"));
        assert!(block_on(write).is_ok());
    }
    fn remove(&self, k: usize) {
        let target = Target::Text(KEYS[k].into());
        let needs = Declared::default().and(NOTES.row(&KEYS[k].to_string()));
        let write = self.write(needs, |tx| {
            if let Some(row) = tx.find("notes", &target)? {
                tx.remove(row.seq)?;
            }
            Ok(())
        });
        assert!(block_on(write).is_ok());
    }
    fn deliver(&self, batch: &mut Batch, model: &mut dyn FnMut(Told) -> Answer) -> bool {
        block_on(async {
            let mut pending = NOTES.deliveries_async(self, &Remote, batch);
            while let Some(delivery) = pending.next().await.unwrap_or_else(|_| panic!("scan")) {
                let reply = match model(Told::Request(key_of(delivery.request().0))) {
                    Answer::Reply(reply) => reply,
                    _ => return true,
                };
                let saved = reply == Reply::Drop || delivery.settle(reply).await.is_ok();
                if !matches!(model(Told::Settled(reply, saved)), Answer::Continue) {
                    return true;
                }
            }
            false
        })
    }
}

impl Rewind for Memory {
    type Saved = Rows;
    fn open(_: &std::path::Path) -> Self {
        Self::default()
    }
    fn save(&self) -> Rows {
        self.rows()
    }
    fn restore(&self, saved: &Rows) {
        self.set_rows(saved.clone());
    }
    fn rows(saved: &Rows) -> Vec<(i64, String, String)> {
        describe(saved)
    }
    fn schedule(&self, k: usize) {
        schedule(self, k);
    }
    fn remove(&self, k: usize) {
        remove(self, k);
    }
    fn deliver(&self, batch: &mut Batch, model: &mut dyn FnMut(Told) -> Answer) -> bool {
        deliver(self, batch, model)
    }
}

#[cfg(feature = "sqlite")]
mod sqlite {
    use super::Rewind;
    use crate::SCHEMA;
    use whit_sqlite::rusqlite::{params_from_iter, types::Value};
    use whit_sqlite::{Config, Database};

    impl Rewind for Database {
        type Saved = (Vec<Vec<Value>>, i64);

        fn open(dir: &std::path::Path) -> Self {
            let config = Config {
                readers: 1,
                ..Config::default()
            };
            Database::open(dir.join("model.db"), config, &[SCHEMA]).unwrap()
        }

        fn save(&self) -> Self::Saved {
            self.read(|tx| {
                let rows = tx.query(
                    "SELECT seq,queue,target,revision,owner,frozen,payload,immutable,
                            payload_version,checkpoint,checkpoint_version
                     FROM sync_outbox ORDER BY seq",
                    [],
                    |r| (0..11).map(|i| r.get::<_, Value>(i)).collect(),
                )?;
                let seq = tx.one(
                    "SELECT coalesce((SELECT seq FROM sqlite_sequence WHERE name='sync_outbox'), 0)",
                    [],
                    |r| r.get(0),
                )?;
                Ok((rows, seq))
            })
            .unwrap()
        }

        fn restore(&self, (rows, seq): &Self::Saved) {
            self.write(|tx| {
                tx.execute("DELETE FROM sync_outbox", [])?;
                tx.execute("DELETE FROM sqlite_sequence WHERE name='sync_outbox'", [])?;
                for row in rows {
                    tx.execute(
                        "INSERT INTO sync_outbox(seq,queue,target,revision,owner,frozen,payload,
                            immutable,payload_version,checkpoint,checkpoint_version)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                        params_from_iter(row.iter()),
                    )?;
                }
                if *seq > 0 {
                    tx.execute(
                        "INSERT INTO sqlite_sequence(name,seq) VALUES('sync_outbox',?1)",
                        [seq],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        }

        fn rows((rows, _): &Self::Saved) -> Vec<(i64, String, String)> {
            let row = |r: &Vec<Value>| {
                let Value::Integer(seq) = r[0] else {
                    panic!("seq is an integer");
                };
                (seq, format!("{:?}", r[2]), format!("{:?}", &r[2..]))
            };
            rows.iter().map(row).collect()
        }

        fn schedule(&self, k: usize) {
            super::schedule(self, k);
        }
        fn remove(&self, k: usize) {
            super::remove(self, k);
        }
        fn deliver(
            &self,
            batch: &mut super::Batch,
            model: &mut dyn FnMut(super::Told) -> super::Answer,
        ) -> bool {
            super::deliver(self, batch, model)
        }
    }
}

struct World<S: Rewind> {
    saved: S::Saved,
    driver: Driver,
    runner: Runner,
    clock: Arc<AtomicU64>,
    history: History,
    budget: Budget,
    job: Option<Paused<S>>,
}

/// A job waiting at `waiting`, after `actions` since the state in `start`.
struct Paused<S: Rewind> {
    start: Box<World<S>>,
    actions: Vec<Action>,
    waiting: Await,
}

#[derive(Clone)]
struct SimClock {
    base: Instant,
    ms: Arc<AtomicU64>,
}

impl Clock for SimClock {
    fn now(&self) -> Instant {
        self.base + Duration::from_millis(self.ms.load(Ordering::SeqCst))
    }
}

fn base() -> Instant {
    static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

fn backoff() -> Backoff {
    Backoff::new(Duration::from_secs(1), Duration::from_secs(2)).unwrap()
}

struct Remote;

impl<B: Backend> Push<B, String, String> for Remote {
    type Error = B::Error;
    type Reply = Reply;

    fn owner(&self) -> &str {
        "user"
    }

    fn prepare(&self, _: &B::Tx<'_>, key: &String) -> Result<Prepare<String>, B::Error> {
        Ok(Prepare::Ready(key.clone()))
    }

    fn apply(
        &self,
        _: &B::Tx<'_>,
        _: &String,
        _: &String,
        reply: Reply,
        _: Revision,
    ) -> Result<Decision<B::Error>, B::Error> {
        Ok(match reply {
            Reply::Done => Decision::Done,
            Reply::Retry => Decision::Retry,
            Reply::Transient | Reply::Outage => Decision::Stop(Error::Invalid("stop").into()),
            Reply::Drop => unreachable!("never settled"),
        })
    }
}

impl<S: Rewind> World<S> {
    fn new(limits: &Limits) -> Self {
        let ms = Arc::new(AtomicU64::new(0));
        let clock = Arc::new(SimClock {
            base: base(),
            ms: ms.clone(),
        });
        let mut driver = Driver::new(backoff());
        // As `Engine::new`: the first job recovers earlier work.
        driver.on_event(Event::Resumed, base());
        Self {
            saved: S::Saved::default(),
            driver,
            runner: Runner::with_clock(backoff(), clock),
            clock: ms,
            history: History::default(),
            budget: limits.budget,
            job: None,
        }
    }

    fn ms(&self) -> u64 {
        self.clock.load(Ordering::SeqCst)
    }

    fn now(&self) -> Instant {
        base() + Duration::from_millis(self.ms())
    }

    /// A copy with its own clock. Only a world between jobs can be copied.
    fn fork(&self) -> Self {
        assert!(self.job.is_none());
        let ms = Arc::new(AtomicU64::new(self.ms()));
        let clock = Arc::new(SimClock {
            base: base(),
            ms: ms.clone(),
        });
        Self {
            saved: self.saved.clone(),
            driver: self.driver.clone(),
            runner: self.runner.fork(clock),
            clock: ms,
            history: self.history,
            budget: self.budget,
            job: None,
        }
    }

    /// Everything that decides the future, with times relative to now and
    /// counters that cannot matter in this model left out.
    fn key(&self) -> String {
        if let Some(paused) = &self.job {
            return format!("{}|{:?}", paused.start.key(), paused.actions);
        }
        let now = self.now();
        let rel = |at: Option<Instant>| at.map(|t| t.saturating_duration_since(now).as_millis());
        let sat = |f: Failures| f.0.min(2);
        let Driver {
            backoff: _,
            push,
            sync,
            refresh,
            deliveries,
            push_retry,
            push_failed,
            sync_retry,
            outage,
            running,
            next_job: _,
            credentials: _,
            connection: _,
            unauthorized,
        } = &self.driver;
        assert!(running.is_none());
        let driver = (
            push,
            sync,
            refresh,
            rel(deliveries.at()),
            (sat(push_retry.failures), rel(push_retry.alarm.at())),
            push_failed,
            (sat(sync_retry.failures), rel(sync_retry.alarm.at())),
            (sat(outage.failures), rel(outage.until.map(|u| u.0))),
            unauthorized,
        );
        let stored = S::rows(&self.saved);
        let target = |seq: i64| {
            let mut rows = stored.iter();
            rows.find(|row| row.0 == seq).map(|row| row.1.clone())
        };
        let mut retries: Vec<_> = self
            .runner
            .retries
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|(&(seq, revision), r)| {
                (
                    target(seq),
                    revision,
                    sat(r.failures),
                    rel(Some(r.not_before.0)),
                    rel(r.alarm.at()),
                )
            })
            .collect();
        retries.sort();
        let rows: Vec<_> = stored.iter().map(|row| &row.2).collect();
        let mut history = self.history;
        for nb in &mut history.not_before {
            *nb = nb.map(|t| t.saturating_sub(self.ms()));
        }
        format!(
            "{driver:?}|{retries:?}|{rows:?}|{history:?}|{:?}",
            self.budget
        )
    }
}

/// What the inputs can change, with or without a running job.
struct Inputs<'a, S> {
    db: &'a S,
    driver: &'a mut Driver,
    runner: &'a Runner,
    clock: &'a AtomicU64,
    history: &'a mut History,
    budget: &'a mut Budget,
    running: bool,
}

impl<S: Rewind> Inputs<'_, S> {
    fn now(&self) -> Instant {
        base() + Duration::from_millis(self.clock.load(Ordering::SeqCst))
    }

    fn apply(&mut self, action: Action) {
        let h = &mut *self.history;
        match action {
            Write(k) => {
                self.budget.writes -= 1;
                self.db.schedule(k);
                if !h.owed[k] {
                    // A new row: nothing about an earlier one carries over.
                    h.forget(k);
                }
                h.owed[k] = true;
                h.writes[k] += 1;
                self.driver.on_event(Event::Scheduled, self.now());
            }
            Refresh => {
                self.budget.refreshes -= 1;
                h.refresh_owed = true;
                self.driver.on_event(Event::Refresh, self.now());
            }
            Resumed => {
                self.budget.resumes -= 1;
                self.runner.retry_now();
                for k in 0..2 {
                    h.failures[k] = 0;
                    h.not_before[k] = None;
                }
                self.driver.on_event(Event::Resumed, self.now());
            }
            Tick => {
                self.clock.fetch_add(SECOND, Ordering::SeqCst);
                h.jobs_at_instant = 0;
                if self.running {
                    h.ticks_in_job += 1;
                }
            }
            _ => unreachable!("{action:?} is not an input"),
        }
    }
}

fn reply_failure(reply: Reply) -> Option<Failure> {
    match reply {
        Reply::Transient => Some(Failure::Transient),
        Reply::Outage => Some(Failure::Outage),
        Reply::Done | Reply::Retry | Reply::Drop => None,
    }
}

/// Start the job `start` polls for and replay `actions` into it. Returns the
/// world between jobs once it completes, or the paused job.
fn run<S>(start: &World<S>, actions: &[Action], db: &S, limits: &Limits) -> World<S>
where
    S: Rewind,
{
    let mut w = start.fork();
    db.restore(&w.saved);
    let now = w.now();
    let (job, kind) = match w.driver.poll(now) {
        Next::Push(job) => (job, JobKind::Push),
        Next::Sync(job) => (job, JobKind::Sync),
        next => panic!("Start without a job: {next:?}"),
    };
    let h = &mut w.history;
    h.jobs_at_instant += 1;
    h.ticks_in_job = 0;
    assert!(
        h.jobs_at_instant <= SAME_INSTANT_JOBS,
        "SameInstant failed after {:?} + {actions:?}",
        start.key()
    );
    if kind == JobKind::Sync {
        h.refresh_in_job |= h.refresh_owed;
        h.refresh_owed = false;
    }
    let runner = w.runner.fork(Arc::new(SimClock {
        base: base(),
        ms: w.clock.clone(),
    }));
    let mut inputs = Inputs {
        db,
        driver: &mut w.driver,
        runner: &runner,
        clock: &w.clock,
        history: &mut w.history,
        budget: &mut w.budget,
        running: true,
    };
    let mut actions_left = actions.iter().copied();
    let mut run = runner.start();
    assert!(run.owns());
    if let Some(limit) = limits.scan_limit {
        run.limit_scans(limit);
    }
    let mut failure = None;
    let mut pulled = false;
    let paused = 'job: loop {
        let next = match kind {
            JobKind::Sync => run.next_step(),
            JobKind::Push => run.next_push().map(Step::Push),
        };
        let Some(next) = next else { break None };
        match next {
            Step::Push(batch) => {
                let mut sending = 0;
                let mut current = false;
                let mut waiting = None;
                let mut model = |told: Told| match told {
                    Told::Request(k) => {
                        sending = k;
                        let h = &mut *inputs.history;
                        let ms = inputs.clock.load(Ordering::SeqCst);
                        assert!(
                            h.owed[k],
                            "Pending failed after {:?} + {actions:?}: {} was attempted",
                            start.key(),
                            KEYS[k]
                        );
                        if let Some(at) = h.not_before[k] {
                            assert!(
                                ms >= at,
                                "NotBefore failed after {:?} + {actions:?}: {} was early",
                                start.key(),
                                KEYS[k]
                            );
                        }
                        h.frozen[k].get_or_insert(h.writes[k]);
                        let reply = loop {
                            match actions_left.next() {
                                None => {
                                    waiting = Some(Await::Reply(k));
                                    return Answer::Pause;
                                }
                                Some(Reply(r)) => break r,
                                Some(input) => inputs.apply(input),
                            }
                        };
                        current = inputs.history.frozen[k] == Some(inputs.history.writes[k]);
                        Answer::Reply(reply)
                    }
                    Told::Settled(reply, saved) => {
                        let k = sending;
                        let h = &mut *inputs.history;
                        let ms = inputs.clock.load(Ordering::SeqCst);
                        if reply != Reply::Done {
                            inputs.budget.faults -= 1;
                        }
                        match reply {
                            Reply::Done => {
                                h.owed[k] = !current;
                                h.forget(k);
                            }
                            Reply::Retry | Reply::Drop => {
                                h.failures[k] = (h.failures[k] + 1).min(2);
                                h.not_before[k] = Some(ms + SECOND * u64::from(h.failures[k]));
                            }
                            Reply::Transient | Reply::Outage => {}
                        }
                        if let Some(f) = reply_failure(reply) {
                            assert!(!saved);
                            failure = Some(StepFailure::Push(f));
                            return Answer::Stop;
                        }
                        assert!(saved);
                        Answer::Continue
                    }
                };
                if db.deliver(batch, &mut model) {
                    break 'job waiting;
                }
            }
            Step::Pull(_) => {
                let outcome = loop {
                    match actions_left.next() {
                        None => break 'job Some(Await::Pull),
                        Some(Pull(p)) => break p,
                        Some(input) => inputs.apply(input),
                    }
                };
                match outcome {
                    Pulled::Commit => pulled = true,
                    Pulled::Fail => {
                        inputs.budget.pull_faults -= 1;
                        failure = Some(StepFailure::Pull(Failure::Transient));
                        break 'job None;
                    }
                    Pulled::Remove(k) => {
                        inputs.budget.removals -= 1;
                        db.remove(k);
                        inputs.history.owed[k] = false;
                        inputs.history.forget(k);
                        pulled = true;
                    }
                }
                if pulled {
                    inputs.history.refresh_in_job = false;
                }
            }
        }
    };
    assert!(actions_left.next().is_none(), "actions after the job ended");
    if let Some(waiting) = paused {
        drop(run);
        return World {
            job: Some(Paused {
                start: Box::new(start.fork()),
                actions: actions.to_vec(),
                waiting,
            }),
            budget: w.budget,
            history: w.history,
            ..World::new(limits)
        };
    }
    // As `Worker` reports a job.
    let report = Report {
        pulled,
        failure,
        ..Report::from_batch(&run.batch)
    };
    match failure {
        Some(f) => drop(run.fail(f.failure())),
        None => drop(run),
    }
    let h = &mut w.history;
    h.refresh_owed |= std::mem::take(&mut h.refresh_in_job);
    h.ticks_in_job = 0;
    w.driver.on_event(Event::Completed(job, report), w.now());
    w.saved = db.save();
    w.runner = runner;
    w
}

impl<S: Rewind> World<S> {
    fn input(&self, action: Action, db: &S) -> Self {
        let mut w = self.fork();
        db.restore(&w.saved);
        Inputs {
            db,
            driver: &mut w.driver,
            runner: &w.runner,
            clock: &w.clock,
            history: &mut w.history,
            budget: &mut w.budget,
            running: false,
        }
        .apply(action);
        w.saved = db.save();
        w
    }

    fn inputs(&self, limits: &Limits) -> Vec<Action> {
        let b = &self.budget;
        let mut actions = vec![];
        if b.writes > 0 {
            actions.extend([Write(0), Write(1)]);
        }
        if b.refreshes > 0 {
            actions.push(Refresh);
        }
        if b.resumes > 0 {
            actions.push(Resumed);
        }
        if self.job.is_none() || self.history.ticks_in_job < limits.ticks_per_job {
            actions.push(Tick);
        }
        actions
    }

    fn steps(&self, db: &S, limits: &Limits) -> Vec<(Action, Self)> {
        let mut steps = vec![];
        let Some(paused) = &self.job else {
            for a in self.inputs(limits) {
                steps.push((a, self.input(a, db)));
            }
            let mut probe = self.driver.clone();
            if matches!(probe.poll(self.now()), Next::Push(_) | Next::Sync(_)) {
                steps.push((Start, run(self, &[], db, limits)));
            }
            return steps;
        };
        let mut job_actions = vec![];
        match paused.waiting {
            Await::Reply(_) => {
                job_actions.push(Reply(Reply::Done));
                if self.budget.faults > 0 {
                    job_actions.extend([
                        Reply(Reply::Retry),
                        Reply(Reply::Transient),
                        Reply(Reply::Outage),
                        Reply(Reply::Drop),
                    ]);
                }
            }
            Await::Pull => {
                job_actions.push(Pull(Pulled::Commit));
                if self.budget.pull_faults > 0 {
                    job_actions.push(Pull(Pulled::Fail));
                }
                if self.budget.removals > 0 {
                    for (k, &owed) in self.history.owed.iter().enumerate() {
                        if owed {
                            job_actions.push(Pull(Pulled::Remove(k)));
                        }
                    }
                }
            }
        }
        for a in self.inputs(limits).into_iter().chain(job_actions) {
            let mut actions = paused.actions.clone();
            actions.push(a);
            steps.push((a, run(&paused.start, &actions, db, limits)));
        }
        steps
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    state: String,
    job: Option<Await>,
    owed: [bool; 2],
    refresh_owed: bool,
    /// Between jobs, no job may wait for nothing while work is owed.
    idle_ok: bool,
    /// The runner keeps a retry for a row that no longer exists.
    stale_retry: bool,
}

fn key<S>(w: &World<S>) -> Key
where
    S: Rewind,
{
    let idle_ok = w.job.is_some() || {
        let mut probe = w.driver.clone();
        let owed = w.history.owed.contains(&true) || w.history.refresh_owed;
        !(owed && probe.poll(w.now()) == Next::Idle && !w.driver.is_unauthorized())
    };
    let stale_retry = w.job.is_none()
        && w.runner
            .retries
            .0
            .lock()
            .unwrap()
            .keys()
            .any(|&(seq, _)| !S::rows(&w.saved).iter().any(|row| row.0 == seq));
    Key {
        stale_retry,
        state: w.key(),
        job: w.job.as_ref().map(|p| p.waiting),
        owed: w.history.owed,
        refresh_owed: w.history.refresh_owed || w.history.refresh_in_job,
        idle_ok,
    }
}

fn check<S>(name: &str, limits: Limits, state_limit: usize) -> Graph<Key, Action>
where
    S: Rewind,
{
    let dir = tempfile::tempdir_in(if std::path::Path::new("/dev/shm").is_dir() {
        "/dev/shm"
    } else {
        "."
    })
    .unwrap();
    let db = S::open(dir.path());
    let started = std::time::Instant::now();
    let graph = explore(World::<S>::new(&limits), state_limit, key, |w| {
        w.steps(&db, &limits)
    });
    println!(
        "{name}: {} states, {} transitions, {:?}",
        graph.len(),
        graph.edges().count(),
        started.elapsed()
    );
    graph.assert_always("IdleWithWork", |k| k.idle_ok);
    let fair: &[fn(Action) -> bool] = &[
        |a| a == Tick,
        |a| a == Start,
        |a| matches!(a, Reply(_) | Pull(_)),
    ];
    for k in 0..2 {
        graph.assert_leads_to("WriteDelivered", |s| s.owed[k], |s| !s.owed[k], fair);
    }
    // A long-lived runner forgets retries of rows a pull removed.
    graph.assert_leads_to(
        "RetryForgotten",
        |s| s.stale_retry,
        |s| !s.stale_retry,
        fair,
    );
    graph.assert_leads_to(
        "RefreshPulled",
        |s| s.refresh_owed,
        |s| !s.refresh_owed,
        fair,
    );
    graph
}

/// Small enough for every test run. Each fault kind appears once.
fn small() -> Limits {
    Limits {
        budget: Budget {
            writes: 2,
            faults: 1,
            pull_faults: 0,
            removals: 1,
            refreshes: 1,
            resumes: 0,
        },
        scan_limit: Some(1),
        ticks_per_job: 1,
    }
}

/// The size of the small graph over SQLite, explored once per test run.
#[cfg(feature = "sqlite")]
fn small_over_sqlite() -> (usize, usize) {
    static SIZE: std::sync::OnceLock<(usize, usize)> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| {
        let graph = check::<whit_sqlite::Database>("RunnerDriver", small(), 1 << 16);
        (graph.len(), graph.edges().count())
    })
}

#[cfg(feature = "sqlite")]
#[test]
fn deliveries_with_the_real_runner() {
    small_over_sqlite();
}

/// The outbox decides the same over any store: as many states and
/// transitions as over SQLite.
#[test]
fn deliveries_with_the_real_runner_in_memory() {
    let graph = check::<Memory>("RunnerDriverMemory", small(), 1 << 16);
    let size = (graph.len(), graph.edges().count());
    assert!(size.0 > 1, "nothing was explored");
    #[cfg(feature = "sqlite")]
    assert_eq!(size, small_over_sqlite());
}

/// About 100,000 states and two minutes in release over SQLite: run when
/// changing the runner, `cargo test --release -p whit-sync --lib runner -- --ignored`.
fn wide<S>()
where
    S: Rewind,
{
    for scan_limit in [Some(1), None] {
        check::<S>(
            "RunnerDriverWide",
            Limits {
                budget: Budget {
                    writes: 2,
                    faults: 1,
                    pull_faults: 1,
                    removals: 1,
                    refreshes: 1,
                    resumes: 1,
                },
                scan_limit,
                ticks_per_job: 2,
            },
            1 << 20,
        );
    }
}

#[cfg(feature = "sqlite")]
#[test]
#[ignore = "slow"]
fn deliveries_with_the_real_runner_and_wider_budgets() {
    wide::<whit_sqlite::Database>();
}

#[test]
#[ignore = "slow"]
fn deliveries_with_the_real_runner_and_wider_budgets_in_memory() {
    wide::<Memory>();
}

/// A store whose transactions are awaited decides the same: the graph is
/// as large as the one of the synchronous store, and it passes the same
/// checks.
#[test]
fn deliveries_with_the_real_runner_in_an_awaited_store() {
    let awaited = check::<AsyncMemory<()>>("RunnerDriverAwaited", small(), 1 << 16);
    let memory = check::<Memory>("RunnerDriverMemory", small(), 1 << 16);
    assert_eq!(
        (awaited.len(), awaited.edges().count()),
        (memory.len(), memory.edges().count())
    );
}

#[test]
#[ignore = "slow"]
fn deliveries_with_the_real_runner_and_wider_budgets_in_an_awaited_store() {
    wide::<AsyncMemory<()>>();
}
