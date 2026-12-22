//! Thread interleavings of the standard worker under Shuttle's scheduler.
//! Run with `RUSTFLAGS="--cfg shuttle" cargo test -p whit-sync --lib worker`.
//! The clock never moves, so every wait is for an event.
use super::*;
use std::time::Instant;

const ITERATIONS: usize = 3000;
const DEPTH: usize = 3;

#[derive(Default)]
struct Log {
    syncs: u32,
    /// Writes committed but not yet pushed.
    pending: u32,
    after_stop: bool,
    stopped: bool,
}

struct Recorder {
    log: Arc<Mutex<Log>>,
    fail_publication: bool,
}

impl Handler for Recorder {
    fn started(&mut self, kind: JobKind) {
        let mut log = self.log.lock().unwrap();
        log.after_stop |= log.stopped;
        if kind == JobKind::Sync {
            log.syncs += 1;
        }
    }

    fn push(&mut self, batch: &mut Batch) -> Result<(), Failure> {
        let mut log = self.log.lock().unwrap();
        log.after_stop |= log.stopped;
        batch.sent += std::mem::take(&mut log.pending);
        Ok(())
    }

    fn pull(&mut self, _: &Batch) -> Result<PullOutcome, Failure> {
        let mut log = self.log.lock().unwrap();
        log.after_stop |= log.stopped;
        Ok(PullOutcome::Committed)
    }

    fn finished(&mut self, report: Report, _: &Batch) {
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

/// A refresh racing a stop returns, and no step starts after stop returns.
#[test]
fn a_refresh_racing_stop_returns_and_nothing_runs_afterwards() {
    check(|| {
        let (worker, log) = spawn(false);
        let other = worker.clone();
        let waiter = thread::spawn(move || other.refresh_and_wait());
        let stopper = {
            let (worker, log) = (worker.clone(), log.clone());
            thread::spawn(move || {
                let mut worker = worker;
                // Stop once the last other handle is gone.
                loop {
                    match Arc::try_unwrap(worker) {
                        Ok(worker) => {
                            worker.stop();
                            log.lock().unwrap().stopped = true;
                            return;
                        }
                        Err(shared) => {
                            worker = shared;
                            thread::yield_now();
                        }
                    }
                }
            })
        };
        drop(worker);
        let outcome = waiter.join().unwrap();
        stopper.join().unwrap();
        assert!(
            matches!(outcome, RefreshOutcome::Completed | RefreshOutcome::Stopped),
            "{outcome:?}"
        );
        assert!(!log.lock().unwrap().after_stop);
    });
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
