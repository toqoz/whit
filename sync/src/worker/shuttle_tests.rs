//! Thread interleavings of the standard worker under Shuttle's scheduler.
//! Run with `RUSTFLAGS="--cfg shuttle" cargo test -p whit-sync --lib worker`.
//! The clock never moves, so every wait is for an event.
use super::*;
use std::{
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::Instant,
};

const ITERATIONS: usize = 3000;
const DEPTH: usize = 3;

#[derive(Default)]
struct Log {
    syncs: u32,
    /// Writes committed but not yet pushed.
    pending: u32,
    after_stop: bool,
    stopped: bool,
    /// Observes the lifecycle from inside each step.
    shared: Option<Arc<Shared>>,
    /// Steps of the current job that began before the worker was stopped.
    steps: u32,
    /// Steps that began after the worker was stopped.
    late: u32,
    /// A job with a step before the stop finished after it.
    stopped_during_job: bool,
}

impl Log {
    fn step(&mut self) {
        self.after_stop |= self.stopped;
        let terminal = self
            .shared
            .as_ref()
            .is_some_and(|s| s.lock().lifecycle.terminal().is_some());
        if terminal {
            self.late += 1;
        } else {
            self.steps += 1;
        }
    }
}

struct Recorder {
    log: Arc<Mutex<Log>>,
    fail_publication: bool,
}

impl Handler for Recorder {
    fn started(&mut self, kind: JobKind) {
        let mut log = self.log.lock().unwrap();
        log.after_stop |= log.stopped;
        log.steps = 0;
        if kind == JobKind::Sync {
            log.syncs += 1;
        }
    }

    fn push(&mut self, batch: &mut Batch) -> Result<(), Failure> {
        let mut log = self.log.lock().unwrap();
        log.step();
        batch.sent += std::mem::take(&mut log.pending);
        Ok(())
    }

    fn pull(&mut self, _: &Batch) -> Result<PullOutcome, Failure> {
        let mut log = self.log.lock().unwrap();
        log.step();
        Ok(PullOutcome::Committed)
    }

    fn finished(&mut self, report: Report, _: &Batch) {
        let mut log = self.log.lock().unwrap();
        let terminal = log
            .shared
            .as_ref()
            .is_some_and(|s| s.lock().lifecycle.terminal().is_some());
        log.stopped_during_job |= terminal && log.steps > 0;
        drop(log);
        if self.fail_publication && report.pulled {
            panic!("publication failed");
        }
    }
}

fn spawn(fail_publication: bool) -> (Arc<Worker>, Arc<Mutex<Log>>) {
    let now = Instant::now();
    let log = Arc::new(Mutex::new(Log::default()));
    let worker = Engine::new(Options {
        clock: Arc::new(move || now),
        ..Options::default()
    })
    .spawn(Recorder {
        log: log.clone(),
        fail_publication,
    })
    .unwrap();
    (Arc::new(worker), log)
}

fn check(test: impl Fn() + Send + Sync + 'static) {
    shuttle::check_pct(test, ITERATIONS, DEPTH);
}

/// A write committed before a refresh is pushed by the job that completes
/// it, even while another thread pauses and resumes the worker.
#[test]
fn a_completed_refresh_includes_earlier_writes() {
    check(|| {
        let (worker, log) = spawn(false);
        let (handle, writes) = (worker.handle(), log.clone());
        let writer = thread::spawn(move || {
            writes.lock().unwrap().pending += 1;
            handle.wake();
        });
        let other = worker.clone();
        let pauser = thread::spawn(move || {
            other.pause();
            other.resume();
        });
        writer.join().unwrap();
        pauser.join().unwrap();
        let syncs = log.lock().unwrap().syncs;
        assert_eq!(worker.refresh_and_wait(), RefreshOutcome::Completed);
        let log = log.lock().unwrap();
        assert_eq!(log.pending, 0, "a write before the refresh was not pushed");
        assert!(log.syncs > syncs, "completed without a sync");
    });
}

/// A stop that arrives during a job waits for the running step, and no
/// further step starts, even within the same job. A refresh that needs a
/// push and a pull gives the stop a step boundary to fall on.
#[test]
fn a_stop_during_a_job_runs_no_further_step() {
    static DURING_JOB: AtomicUsize = AtomicUsize::new(0);
    check(|| {
        let (worker, log) = spawn(false);
        let worker = Arc::into_inner(worker).unwrap();
        log.lock().unwrap().shared = Some(worker.shared.clone());
        let handle = worker.handle();
        let requester = {
            let (handle, log) = (handle.clone(), log.clone());
            thread::spawn(move || {
                log.lock().unwrap().pending += 1;
                handle.refresh();
            })
        };
        worker.stop();
        log.lock().unwrap().stopped = true;
        requester.join().unwrap();
        // A handle outliving the worker only records requests.
        handle.refresh();
        handle.wake();
        let mut log = log.lock().unwrap();
        // The stop can land between a step's lifecycle check and its start.
        assert!(log.late <= 1, "{} steps began after stop", log.late);
        assert!(!log.after_stop);
        if log.stopped_during_job {
            DURING_JOB.fetch_add(1, Relaxed);
        }
        log.shared = None;
    });
    assert!(DURING_JOB.load(Relaxed) > 0, "no stop arrived during a job");
}

/// A waiter released by a terminal failure already sees the failure.
#[test]
fn a_failed_refresh_observes_the_failed_worker() {
    check(|| {
        let (worker, _) = spawn(true);
        let waiters: Vec<_> = (0..2)
            .map(|_| {
                let worker = worker.clone();
                thread::spawn(move || {
                    let outcome = worker.refresh_and_wait();
                    if outcome == RefreshOutcome::Failed {
                        assert!(worker.is_failed());
                    }
                    outcome
                })
            })
            .collect();
        for waiter in waiters {
            let outcome = waiter.join().unwrap();
            assert!(
                matches!(outcome, RefreshOutcome::Completed | RefreshOutcome::Failed),
                "{outcome:?}"
            );
        }
        assert!(worker.is_failed());
    });
}
