//! The standard way to run sync: one thread per account that owns the
//! [`Runner`] and the [`Driver`]. The application writes only the push and
//! pull steps. Applications with their own async runtime can drive
//! [`Driver`] and [`Runner`] directly instead.
use crate::{
    Backoff, Batch, Clock, Driver, Event, Failure, JobKind, Next, Report, Runner, Step,
    StepFailure, SystemClock,
};
#[cfg(shuttle)]
use shuttle::{
    sync::{Condvar, Mutex, MutexGuard, mpsc},
    thread::{self, JoinHandle},
};
use std::{
    num::NonZeroU32,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};
#[cfg(not(shuttle))]
use std::{
    sync::{Condvar, Mutex, MutexGuard, mpsc},
    thread::{self, JoinHandle},
};

/// Whether the app imported a remote range, including an empty one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullOutcome {
    Committed,
    /// Skip this import until the next refresh, for example when a newer
    /// app version is needed to read a pending delivery.
    Deferred,
}

/// The application side of one account's sync. All calls are serial on
/// the worker thread, outside the engine lock. The same handler can carry
/// application data (such as download counts) from start to finish.
pub trait Handler {
    /// Once per actual job, before any steps. Coalesced requests share it.
    fn started(&mut self, _kind: JobKind) {}

    /// Drain the outboxes. A job can have multiple push passes.
    fn push(&mut self, batch: &mut Batch) -> Result<(), Failure>;

    /// Import remote changes, or defer the import based on the preceding pushes.
    fn pull(&mut self, batch: &Batch) -> Result<PullOutcome, Failure>;

    /// Once per started job, after the driver has processed its result.
    /// Includes failures, interruptions, and all deliveries so far.
    fn finished(&mut self, _report: Report, _batch: &Batch) {}

    /// The worker itself failed (not a normal job failure). No further
    /// jobs can run on it. Publish a terminal state if the app needs one.
    fn worker_failed(&mut self) {}
}

/// Settings for an [`Engine`].
#[derive(Clone)]
pub struct Options {
    /// Spacing of retries, for failed deliveries and for failed jobs.
    pub backoff: Backoff,
    /// Scans per queue in one job. A job that runs out continues at once
    /// while it makes progress. `None` scans without a limit, so edits that
    /// keep arriving during sends can hold back the pull of a refresh for as
    /// long as they last. Zero is not allowed: no delivery could ever proceed.
    pub scan_limit: Option<NonZeroU32>,
    /// Hold the first recovery job until [`Worker::resume`]. Useful when
    /// credentials are installed after opening the store.
    pub start_paused: bool,
    /// The time source for every deadline.
    pub clock: Arc<dyn Clock>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            backoff: Backoff::default(),
            scan_limit: NonZeroU32::new(8),
            start_paused: false,
            clock: Arc::new(SystemClock),
        }
    }
}

/// Outcome of waiting for a manual refresh, not the job's sync report.
#[must_use = "a refresh can be deferred or the worker may have failed"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshOutcome {
    /// The attempt published its report, which may itself contain failures.
    Completed,
    /// The request was recorded but this caller cannot wait for it.
    Deferred,
    /// The worker was shut down deliberately.
    Stopped,
    /// The worker terminated abnormally. See [`Worker::is_failed`].
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lifecycle {
    Running,
    Paused,
    Stopped,
    Failed,
}

impl Lifecycle {
    fn terminal(self) -> Option<RefreshOutcome> {
        match self {
            Self::Stopped => Some(RefreshOutcome::Stopped),
            Self::Failed => Some(RefreshOutcome::Failed),
            _ => None,
        }
    }
}

struct State {
    driver: Driver,
    lifecycle: Lifecycle,
    // A refresh requested during a job waits for the next sync. Keep both
    // groups here so an unwind cannot release anyone before recording Failed.
    waiters: Vec<mpsc::Sender<RefreshOutcome>>,
    in_flight: Vec<mpsc::Sender<RefreshOutcome>>,
}

fn release(waiters: &mut Vec<mpsc::Sender<RefreshOutcome>>, outcome: RefreshOutcome) {
    for waiter in waiters.drain(..) {
        let _ = waiter.send(outcome);
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    runner: Runner,
    options: Options,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn send(&self, event: Event) {
        let mut state = self.lock();
        if state.lifecycle.terminal().is_none() {
            state.driver.on_event(event, self.options.clock.now());
        }
        drop(state);
        self.changed.notify_one();
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed.wait(state).unwrap_or_else(|e| e.into_inner())
    }
}

/// An account's sync before its thread starts. Create it before the
/// database, so commit signals reach it from the first write.
///
/// ```
/// # #[cfg(feature = "sqlite")] mod example {
/// # use whit_sqlite::{Config, Database};
/// # use whit_sync::{Engine, OutboxScheduled, SCHEMA};
/// # pub fn main() -> whit_sqlite::Result<()> {
/// # let dir = tempfile::tempdir().unwrap();
/// let engine = Engine::default();
/// let db = Database::open(dir.path().join("app.db"), Config::default(), &[SCHEMA])?
///     .on_signal::<OutboxScheduled>(engine.waker());
/// # Ok(())
/// # }
/// # }
/// # fn main() { #[cfg(feature = "sqlite")] example::main().unwrap(); }
/// ```
pub struct Engine {
    shared: Arc<Shared>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new(Options::default())
    }
}

impl Engine {
    /// The first job pushes, to recover work left by an earlier process.
    pub fn new(options: Options) -> Self {
        let mut driver = Driver::new(options.backoff);
        driver.on_event(Event::Resumed, options.clock.now());
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    driver,
                    lifecycle: if options.start_paused {
                        Lifecycle::Paused
                    } else {
                        Lifecycle::Running
                    },
                    waiters: Vec::new(),
                    in_flight: Vec::new(),
                }),
                changed: Condvar::new(),
                runner: Runner::with_clock(options.backoff, options.clock.clone()),
                options,
            }),
        }
    }

    /// Requests a push. Pass it to `Database::on_signal::<OutboxScheduled>`.
    /// It never waits for a running job.
    pub fn waker(&self) -> impl Fn() + Send + Sync + 'static {
        let handle = self.handle();
        move || handle.wake()
    }

    pub fn handle(&self) -> Handle {
        Handle(self.shared.clone())
    }

    /// Start the account's thread. A panic in a step or in
    /// `started` counts as a transient failure. A panic in publication or
    /// in the worker itself terminates the worker and releases its waiters.
    pub fn spawn(self, mut handler: impl Handler + Send + 'static) -> std::io::Result<Worker> {
        let shared = self.shared;
        let inner = shared.clone();
        let thread = thread::Builder::new()
            .name("whit-sync".into())
            .spawn(move || {
                let outcome = catch_unwind(AssertUnwindSafe(|| work(&inner, &mut handler)));
                if outcome.is_ok() {
                    return;
                }
                {
                    let mut state = inner.lock();
                    state.lifecycle = Lifecycle::Failed;
                    release(&mut state.in_flight, RefreshOutcome::Failed);
                    release(&mut state.waiters, RefreshOutcome::Failed);
                }
                inner.changed.notify_all();
                #[cfg(feature = "tracing")]
                crate::diagnostics::report!(WORKER_FAILED);
                let _ = catch_unwind(AssertUnwindSafe(|| handler.worker_failed()));
            })?;
        Ok(Worker {
            shared,
            thread: Some(thread),
        })
    }
}

/// Requests work from any thread. Each call only records the request and
/// never waits for a running job.
#[derive(Clone)]
pub struct Handle(Arc<Shared>);

impl Handle {
    /// Push now. Commit signals do this. Call it also from cross-process
    /// notifications when another process writes the same database.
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
}

/// The running sync thread of one account.
///
/// Stopping, including by drop, waits for the running step to return and
/// runs no further step, even within the same job. Whit does not interrupt the transport: cancel it from
/// the application when stopping must be quick. An unsettled delivery stays
/// frozen and is replayed later, so stop before closing the database, for
/// example on sign-out. Dropping the worker on its own thread, inside a
/// step, stops it after that step without waiting.
pub struct Worker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn handle(&self) -> Handle {
        Handle(self.shared.clone())
    }

    pub fn wake(&self) {
        self.handle().wake();
    }

    pub fn refresh(&self) {
        self.handle().refresh();
    }

    /// Request a refresh and wait off the UI thread until its first
    /// attempt has published its result. Requests before that job starts
    /// share the same completion. A request during a job targets the next.
    ///
    /// The explicit attempt bypasses an outage deadline once. If paused,
    /// blocked by credentials, or called on the worker itself, record the
    /// request without waiting. A terminal worker rejects the request.
    /// Observe the actual outcome through [`Handler::finished`].
    pub fn refresh_and_wait(&self) -> RefreshOutcome {
        let (tx, rx) = mpsc::channel();
        let mut state = self.shared.lock();
        if let Some(outcome) = state.lifecycle.terminal() {
            return outcome;
        }
        state
            .driver
            .on_event(Event::Refresh, self.shared.options.clock.now());
        if state.lifecycle == Lifecycle::Paused
            || state.driver.is_unauthorized()
            || self
                .thread
                .as_ref()
                .is_some_and(|t| t.thread().id() == thread::current().id())
        {
            return RefreshOutcome::Deferred;
        }
        state.waiters.push(tx);
        drop(state);
        self.shared.changed.notify_one();
        rx.recv().unwrap_or(RefreshOutcome::Failed)
    }

    pub fn authorized(&self) {
        self.handle().authorized();
    }

    /// Whether the worker terminated abnormally. This persists across
    /// credential changes and resume. Ordinary job failures are recoverable.
    pub fn is_failed(&self) -> bool {
        self.shared.lock().lifecycle == Lifecycle::Failed
    }

    /// A job is running. Memory-only, for the UI.
    pub fn is_syncing(&self) -> bool {
        let state = self.shared.lock();
        state.lifecycle.terminal().is_none() && state.driver.is_syncing()
    }

    /// Waiting for [`Self::authorized`].
    pub fn is_unauthorized(&self) -> bool {
        let state = self.shared.lock();
        state.lifecycle.terminal().is_none() && state.driver.is_unauthorized()
    }

    /// Start no new job, for example while the OS restricts background
    /// work. A running job finishes. Requests are still recorded.
    pub fn pause(&self) {
        let mut state = self.shared.lock();
        if state.lifecycle.terminal().is_none() {
            state.lifecycle = Lifecycle::Paused;
            release(&mut state.waiters, RefreshOutcome::Deferred);
        }
    }

    /// Undo [`Self::pause`]. Also call it on foreground or reconnect: it
    /// pushes now and makes every failed delivery and job due.
    pub fn resume(&self) {
        let mut state = self.shared.lock();
        if state.lifecycle.terminal().is_some() {
            return;
        }
        self.shared.runner.retry_now();
        state.lifecycle = Lifecycle::Running;
        state
            .driver
            .on_event(Event::Resumed, self.shared.options.clock.now());
        drop(state);
        self.shared.changed.notify_one();
    }

    /// Wait for a running job, then end the thread.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let mut state = self.shared.lock();
        if state.lifecycle.terminal().is_none() {
            state.lifecycle = Lifecycle::Stopped;
            release(&mut state.waiters, RefreshOutcome::Stopped);
        }
        drop(state);
        self.shared.changed.notify_one();
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != thread::current().id()
        {
            let _ = thread.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_job(shared: &Shared, kind: JobKind, handler: &mut impl Handler) -> (Report, Batch) {
    let mut run = shared.runner.start();
    // Only the worker starts its private runner.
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
        if shared.lock().lifecycle.terminal().is_some() {
            failure = Some(phase(Failure::Interrupted));
            break;
        }
        // Catch at the step so a panic cannot lose prior delivery counts.
        let result = catch_unwind(AssertUnwindSafe(|| match next {
            Step::Push(batch) => handler.push(batch),
            Step::Pull(batch) => {
                pulled = handler.pull(batch)? == PullOutcome::Committed;
                Ok(())
            }
        }))
        .unwrap_or(Err(Failure::Transient));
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

fn work(shared: &Shared, handler: &mut impl Handler) {
    let mut state = shared.lock();
    loop {
        if state.lifecycle.terminal().is_some() {
            return;
        }
        if state.lifecycle == Lifecycle::Paused {
            state = shared.wait(state);
            continue;
        }
        let now = shared.options.clock.now();
        let (job, kind) = match state.driver.poll(now) {
            Next::Push(job) => (job, JobKind::Push),
            Next::Sync(job) => (job, JobKind::Sync),
            Next::WaitUntil(at) => {
                release(&mut state.waiters, RefreshOutcome::Deferred);
                let timeout = at.saturating_duration_since(now);
                state = shared
                    .changed
                    .wait_timeout(state, timeout)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
                continue;
            }
            Next::Idle => {
                release(&mut state.waiters, RefreshOutcome::Deferred);
                state = shared.wait(state);
                continue;
            }
        };
        debug_assert!(state.waiters.is_empty() || kind == JobKind::Sync);
        state.in_flight = std::mem::take(&mut state.waiters);
        drop(state);
        let (report, batch) = catch_unwind(AssertUnwindSafe(|| {
            handler.started(kind);
            run_job(shared, kind, handler)
        }))
        .unwrap_or_else(|_| {
            (
                Report::default().failed(StepFailure::Push(Failure::Transient)),
                Batch::default(),
            )
        });
        shared
            .lock()
            .driver
            .on_event(Event::Completed(job, report), shared.options.clock.now());
        // The driver has recorded the result. A panic during publication
        // must reach the worker boundary, never the retry path.
        handler.finished(report, &batch);
        state = shared.lock();
        release(&mut state.in_flight, RefreshOutcome::Completed);
    }
}

#[cfg(all(test, shuttle))]
mod shuttle_tests;

#[cfg(all(test, not(shuttle), feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::{Decision, Outbox, Prepare, Push, Revision, SCHEMA, Sqlite};
    use whit_sqlite::{Config, Database, Error, Session};

    const NOTES: Outbox<String, String> = Outbox::new("notes");
    struct Sink;
    impl Push<Sqlite, String, String> for Sink {
        type Error = Error;
        type Reply = ();
        fn owner(&self) -> &str {
            "user"
        }
        fn prepare(&self, _: &Session<'_>, key: &String) -> Result<Prepare<String>, Error> {
            Ok(Prepare::Ready(key.clone()))
        }
        fn apply(
            &self,
            _: &Session<'_>,
            _: &String,
            _: &String,
            _: (),
            _: Revision,
        ) -> Result<Decision<Error>, Error> {
            Ok(Decision::Done)
        }
    }

    #[test]
    fn holding_back_an_unsupported_pull_does_not_report_an_import() {
        let engine = Engine::default();
        struct Unsupported;
        impl Handler for Unsupported {
            fn push(&mut self, batch: &mut Batch) -> Result<(), Failure> {
                batch.unsupported = 1;
                Ok(())
            }
            fn pull(&mut self, batch: &Batch) -> Result<PullOutcome, Failure> {
                assert!(batch.unsupported > 0);
                Ok(PullOutcome::Deferred)
            }
        }
        let (report, _) = run_job(&engine.shared, JobKind::Sync, &mut Unsupported);
        assert_eq!(report.failure, None);
        assert!(!report.pulled);
    }

    #[test]
    fn a_panicking_pull_keeps_the_push_report() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path().join("test.db"), Config::default(), &[SCHEMA]).unwrap();
        db.write(|tx| NOTES.schedule(tx, "a".into(), "user"))
            .unwrap();
        let engine = Engine::default();
        struct Importer(Database);
        impl Handler for Importer {
            fn push(&mut self, batch: &mut Batch) -> Result<(), Failure> {
                let mut pending = NOTES.deliveries(&self.0, &Sink, batch);
                while let Some(delivery) = pending.next().unwrap() {
                    delivery.settle(()).unwrap();
                }
                Ok(())
            }
            fn pull(&mut self, _: &Batch) -> Result<PullOutcome, Failure> {
                panic!("importer bug")
            }
        }
        let (report, _) = run_job(&engine.shared, JobKind::Sync, &mut Importer(db));
        assert!(report.push.progressed);
        assert!(!report.pulled);
        assert_eq!(report.failure, Some(StepFailure::Pull(Failure::Transient)));
    }
    struct WaitTest {
        began: mpsc::Sender<JobKind>,
        release: mpsc::Receiver<()>,
        result: Result<(), Failure>,
    }
    impl Handler for WaitTest {
        fn started(&mut self, kind: JobKind) {
            self.began.send(kind).unwrap();
        }
        fn push(&mut self, _: &mut Batch) -> Result<(), Failure> {
            self.result
        }
        fn pull(&mut self, _: &Batch) -> Result<PullOutcome, Failure> {
            Ok(PullOutcome::Committed)
        }
        fn finished(&mut self, _: Report, _: &Batch) {
            self.release.recv_timeout(LONG).unwrap();
        }
    }

    const LONG: std::time::Duration = std::time::Duration::from_secs(10);

    #[test]
    fn initial_recovery_cannot_get_a_head_start_on_login() {
        let engine = Engine::new(Options {
            start_paused: true,
            ..Options::default()
        });
        // A worker can already have claimed this push by the time spawn
        // returns. Calling pause on that worker cannot take the job back.
        assert!(engine.shared.lock().lifecycle == Lifecycle::Paused);
        let (began, started) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let worker = engine
            .spawn(WaitTest {
                began,
                release: gate,
                result: Ok(()),
            })
            .unwrap();
        worker.refresh();
        worker.resume();
        assert_eq!(started.recv_timeout(LONG).unwrap(), JobKind::Sync);
        release.send(()).unwrap();
        worker.stop();
    }

    #[test]
    fn waiters_during_a_sync_share_the_next_completion() {
        let (began, started) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let engine = Engine::default();
        engine.handle().refresh();
        let worker = Arc::new(
            engine
                .spawn(WaitTest {
                    began,
                    release: gate,
                    result: Ok(()),
                })
                .unwrap(),
        );
        assert_eq!(started.recv_timeout(LONG).unwrap(), JobKind::Sync);
        let (done, returned) = mpsc::channel();
        for _ in 0..2 {
            let (worker, done) = (worker.clone(), done.clone());
            std::thread::spawn(move || {
                done.send(worker.refresh_and_wait()).unwrap();
            });
        }
        let deadline = std::time::Instant::now() + LONG;
        while worker.shared.lock().waiters.len() < 2 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        release.send(()).unwrap();
        assert_eq!(started.recv_timeout(LONG).unwrap(), JobKind::Sync);
        assert!(returned.try_recv().is_err());
        release.send(()).unwrap();
        assert_eq!(
            returned.recv_timeout(LONG).unwrap(),
            RefreshOutcome::Completed
        );
        assert_eq!(
            returned.recv_timeout(LONG).unwrap(),
            RefreshOutcome::Completed
        );
    }

    #[test]
    fn an_explicit_refresh_during_an_outage_waits_for_one_attempt() {
        let (began, started) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let now = std::time::Instant::now();
        let engine = Engine::new(Options {
            clock: Arc::new(move || now),
            ..Options::default()
        });
        let worker = Arc::new(
            engine
                .spawn(WaitTest {
                    began,
                    release: gate,
                    result: Err(Failure::Outage),
                })
                .unwrap(),
        );
        started.recv_timeout(LONG).unwrap();
        release.send(()).unwrap();
        let (done, returned) = mpsc::channel();
        let other = worker.clone();
        std::thread::spawn(move || {
            assert_eq!(other.refresh_and_wait(), RefreshOutcome::Completed);
            done.send(()).unwrap();
        });
        assert_eq!(started.recv_timeout(LONG).unwrap(), JobKind::Sync);
        assert!(returned.try_recv().is_err());
        release.send(()).unwrap();
        returned.recv_timeout(LONG).unwrap();
        // The clock never advanced. No automatic retry may bypass the deadline.
        assert!(started.try_recv().is_err());
    }

    #[test]
    fn a_blocked_refresh_does_not_wait_for_recovery() {
        let (began, started) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let worker = Engine::default()
            .spawn(WaitTest {
                began,
                release: gate,
                result: Err(Failure::Unauthorized),
            })
            .unwrap();
        started.recv_timeout(LONG).unwrap();
        release.send(()).unwrap();
        let (done, returned) = mpsc::channel();
        std::thread::spawn(move || {
            assert_eq!(worker.refresh_and_wait(), RefreshOutcome::Deferred);
            worker.pause();
            assert_eq!(worker.refresh_and_wait(), RefreshOutcome::Deferred);
            done.send(()).unwrap();
        });
        returned.recv_timeout(LONG).unwrap();
    }

    #[test]
    fn worker_failure_releases_in_flight_and_pending_waiters_and_rejects_new_ones() {
        struct Broken {
            began: mpsc::Sender<()>,
            gate: mpsc::Receiver<()>,
            failed: mpsc::Sender<()>,
        }
        impl Handler for Broken {
            fn push(&mut self, _: &mut Batch) -> Result<(), Failure> {
                Ok(())
            }
            fn pull(&mut self, _: &Batch) -> Result<PullOutcome, Failure> {
                Ok(PullOutcome::Committed)
            }
            fn finished(&mut self, report: Report, _: &Batch) {
                if !report.pulled {
                    return; // Startup push.
                }
                self.began.send(()).unwrap();
                self.gate.recv_timeout(LONG).unwrap();
                panic!("publishing completion failed");
            }
            fn worker_failed(&mut self) {
                self.failed.send(()).unwrap();
            }
        }
        let (began, started) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let (failed, failure) = mpsc::channel();
        let worker = Arc::new(
            Engine::default()
                .spawn(Broken {
                    began,
                    gate,
                    failed,
                })
                .unwrap(),
        );
        let (done, returned) = mpsc::channel();
        let (first, first_done) = (worker.clone(), done.clone());
        std::thread::spawn(move || first_done.send(first.refresh_and_wait()).unwrap());
        started.recv_timeout(LONG).unwrap();
        assert!(!worker.is_failed());
        let other = worker.clone();
        std::thread::spawn(move || done.send(other.refresh_and_wait()).unwrap());
        let deadline = std::time::Instant::now() + LONG;
        while worker.shared.lock().waiters.is_empty() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        release.send(()).unwrap();
        assert_eq!(returned.recv_timeout(LONG).unwrap(), RefreshOutcome::Failed);
        assert!(worker.is_failed());
        assert_eq!(returned.recv_timeout(LONG).unwrap(), RefreshOutcome::Failed);
        failure.recv_timeout(LONG).unwrap();
        assert_eq!(worker.refresh_and_wait(), RefreshOutcome::Failed);
        assert!(!worker.is_syncing());
        worker.resume();
        worker.authorized();
        assert!(worker.is_failed());
        assert_eq!(worker.refresh_and_wait(), RefreshOutcome::Failed);
    }

    #[test]
    fn panic_outside_job_marks_worker_terminal() {
        struct Observe(mpsc::Sender<()>);
        impl Handler for Observe {
            fn push(&mut self, _: &mut Batch) -> Result<(), Failure> {
                Ok(())
            }
            fn pull(&mut self, _: &Batch) -> Result<PullOutcome, Failure> {
                Ok(PullOutcome::Committed)
            }
            fn worker_failed(&mut self) {
                self.0.send(()).unwrap();
            }
        }
        let (failed, failure) = mpsc::channel();
        let clock = Arc::new(|| {
            if std::thread::current().name() == Some("whit-sync") {
                panic!("clock failure");
            }
            std::time::Instant::now()
        });
        let worker = Engine::new(Options {
            clock,
            ..Options::default()
        })
        .spawn(Observe(failed))
        .unwrap();
        failure.recv_timeout(LONG).unwrap();
        assert_eq!(worker.refresh_and_wait(), RefreshOutcome::Failed);
        assert!(!worker.is_syncing());
    }
}
