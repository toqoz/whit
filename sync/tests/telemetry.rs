#![cfg(all(feature = "tracing", feature = "sqlite"))]

use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use whit_sqlite::{Config, Database, Error, Session};
use whit_sync::Sqlite;
use whit_sync::{
    Batch, Decision, Engine, Failure, Handler, Options, Outbox, Prepare, Pull, PullOutcome, Push,
    Report, Revision, Runner, Step, StepFailure, Worker,
};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Capture {
    fn assert_run_end(&self, sent: u32, end: &str) {
        let log = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
        let fields = format!("sent={sent} ");
        let runs: Vec<_> = log
            .lines()
            .filter(|line| {
                line.contains("sync.run") && line.contains(&fields) && line.contains("end=")
            })
            .collect();
        assert_eq!(runs.len(), 1, "{log}");
        assert!(runs[0].contains(&format!(r#"end="{end}""#)), "{log}");
    }
}

struct Transport;
impl Push<Sqlite, String, String> for Transport {
    type Error = Error;
    type Reply = bool;

    fn owner(&self) -> &str {
        "private-owner"
    }
    fn prepare(&self, _: &Session<'_>, key: &String) -> Result<Prepare<String>, Error> {
        assert_eq!(key, "bad-edit", "immutable commands are already frozen");
        Ok(Prepare::Reject("edit.invalid"))
    }
    fn apply(
        &self,
        _: &Session<'_>,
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

// Check events separately from the unit tests. Parallel scans there
// can first register them on a thread without our scoped subscriber.
#[test]
fn report_unsupported_once_per_batch_and_recovery_only_after_commit() {
    use whit_sync::{SCHEMA, events};

    let dir = tempfile::tempdir().unwrap();
    // Force the first move to fail at COMMIT, after reserve has succeeded.
    let db = Database::open(
        dir.path().join("test.db"),
        Config::default(),
        &[
            SCHEMA,
            "CREATE TABLE blocker(id INTEGER REFERENCES sync_outbox(seq)
                DEFERRABLE INITIALLY DEFERRED)",
        ],
    )
    .unwrap();
    let sink = Transport;
    let queue = Outbox::<String, String>::new("messages");
    db.write(|tx| {
        for key in ["a", "b", "c", "d"] {
            queue.enqueue(tx, key.into(), sink.owner(), &key.to_owned())?;
        }
        tx.execute(
            "UPDATE sync_outbox SET payload=x'ff' WHERE target IN ('a','b')",
            [],
        )?;
        tx.execute(
            "UPDATE sync_outbox SET payload_version=2 WHERE target IN ('c','d')",
            [],
        )?;
        tx.execute(
            "INSERT INTO blocker SELECT seq FROM sync_outbox WHERE target='a'",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    // All four rows must be skipped, so one next() scans the entire batch.
    let scan = |batch: &mut Batch| -> Result<(), Error> {
        assert!(queue.deliveries(&db, &sink, batch).next()?.is_none());
        Ok(())
    };
    let (tx, rx) = mpsc::channel();
    let subscriber = whit_tracing::event_names(
        &[
            events::QUARANTINED,
            events::UNSUPPORTED,
            events::PREPARE_REJECTED,
        ],
        move |name| {
            tx.send(name).unwrap();
        },
    );
    tracing::subscriber::with_default(subscriber, || {
        let mut batch = Batch::default();
        assert!(scan(&mut batch).is_err());
        assert_eq!(batch.quarantined, 0);
        assert!(rx.try_recv().is_err());
        db.write(|tx| tx.execute("DELETE FROM blocker", []).map(|_| ()))
            .unwrap();
        scan(&mut batch).unwrap();
        scan(&mut batch).unwrap();
        assert_eq!((batch.quarantined, batch.unsupported), (2, 2));
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            ["sync.quarantined", "sync.quarantined", "sync.unsupported"]
        );
        let mut next = Batch::default();
        scan(&mut next).unwrap();
        assert_eq!((next.quarantined, next.unsupported), (0, 2));
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["sync.unsupported"]);

        // A deferred constraint can fail after prepare returned Reject.
        db.write(|tx| {
            queue.schedule(tx, "bad-edit".into(), sink.owner())?;
            tx.execute(
                "INSERT INTO blocker SELECT seq FROM sync_outbox WHERE target='bad-edit'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(scan(&mut next).is_err());
        assert_eq!(next.rejected, 0);
        assert!(rx.try_recv().is_err());
        db.write(|tx| tx.execute("DELETE FROM blocker", []).map(|_| ()))
            .unwrap();
        scan(&mut next).unwrap();
        scan(&mut next).unwrap();
        assert_eq!(next.rejected, 1);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["sync.prepare_rejected"]);
    });

    let output = Capture::default();
    let writer = output.clone();
    let subscriber = whit_tracing::detailed_subscriber(move || writer.clone());
    tracing::subscriber::with_default(subscriber, || {
        db.write(|tx| queue.schedule(tx, "bad-edit".into(), sink.owner()))
            .unwrap();
        scan(&mut Batch::default()).unwrap();
    });
    let log = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.lines()
            .any(|line| line.contains("sync.prepare_rejected")
                && line.contains(r#"reason="edit.invalid""#)),
        "{log}"
    );
    assert!(
        !log.contains("bad-edit") && !log.contains(sink.owner()),
        "{log}"
    );
}

#[test]
fn traces_cross_transport_without_exposing_payloads_or_leaking_context() {
    use whit_tracing::http::{Method, Request, Response};

    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(
        dir.path().join("private-db"),
        Config::default(),
        &[whit_sync::SCHEMA],
    )
    .unwrap();
    let sink = Transport;
    let runner = runner();
    let output = Capture::default();
    let writer = output.clone();
    let subscriber = whit_tracing::detailed_subscriber(move || writer.clone());
    tracing::subscriber::with_default(subscriber, || {
        let queue = Outbox::<String, String>::new("private-queue");
        db.write(|tx| {
            queue.enqueue(
                tx,
                "private-id".into(),
                "private-owner",
                &"private-request".into(),
            )
        })
        .unwrap();
        let mut run = runner.start();
        assert!(!runner.start().owns());
        while let Some(step) = run.next_step() {
            match step {
                Step::Push(batch) => {
                    let mut work = queue.deliveries(&db, &sink, batch);
                    if let Some(delivery) = work.next().unwrap() {
                        assert!(tracing::Span::current().id().is_none());
                        delivery.span().in_scope(|| {
                            Request::new(Method::Post, "send")
                                .send(|| (), |_| Response::status(503));
                        });
                        delivery
                            .checkpoint(1, &"private-checkpoint", |_| Ok(()))
                            .unwrap();
                        delivery.settle(false).unwrap();
                    }
                }
                Step::Pull(_) => {
                    let pull = Pull::new("private-stream");
                    run.span()
                        .in_scope(|| pull.commit(&db, 0, 1, |_| Ok(())))
                        .unwrap();
                }
            }
        }
        assert_eq!(run.batch.retried, 1);
        {
            let mut run = runner.start();
            let mut work = queue.deliveries(&db, &sink, run.next_push().unwrap());
            let _abandoned = work.next().unwrap().unwrap();
        }
        let mut run = runner.start();
        while let Some(batch) = run.next_push() {
            let mut work = queue.deliveries(&db, &sink, batch);
            while let Some(delivery) = work.next().unwrap() {
                delivery.settle(true).unwrap();
            }
        }
        assert_eq!(run.batch.sent, 1);
        for wake in [false, true] {
            let mut limited = runner.start();
            limited.limit_scans(1);
            let batch = limited.next_push().unwrap();
            assert!(
                queue
                    .deliveries(&db, &sink, batch)
                    .next()
                    .unwrap()
                    .is_none()
            );
            if wake {
                drop(runner.start());
            }
            assert!(limited.next_push().is_none());
            assert_eq!(limited.batch.exhausted(), wake);
        }
        assert!(tracing::Span::current().id().is_none());
    });
    let log = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
    for fields in [
        &["sync.run", "sync.push", "sync.delivery", "http.client"][..],
        &["sync.run", "sync.pull", "sync.pull.commit", "committed"],
        &["sync.coalesced"],
        &["sync.run", r#"end="scan_limit""#],
        &["sync.run", r#"end="drained""#, "sent=0"],
        &["sync.push", r#"trigger="wake""#],
        &["sync.delivery", r#"outcome="retry""#],
        &["sync.delivery", r#"outcome="abandoned""#],
        &["sync.delivery", r#"outcome="sent""#],
        &["sync.run", r#"end="interrupted""#],
        &["sync.run", r#"end="drained""#, "sent=1"],
    ] {
        assert!(
            log.lines()
                .any(|line| fields.iter().all(|field| line.contains(field))),
            "missing {fields:?}: {log}"
        );
    }
    assert!(!log.contains("private"), "{log}");
}

/// Every reading of this clock is an hour after the previous one, so a
/// retry is always due by the next run.
fn tick() -> std::time::Instant {
    use std::sync::atomic::{AtomicU64, Ordering};
    static HOURS: AtomicU64 = AtomicU64::new(0);
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let hours = HOURS.fetch_add(1, Ordering::Relaxed);
    *START.get_or_init(std::time::Instant::now) + std::time::Duration::from_secs(3600 * hours)
}

fn runner() -> Runner {
    Runner::with_clock(Default::default(), std::sync::Arc::new(tick))
}

#[test]
fn explicit_run_failures_keep_the_batch_and_release_the_runner() {
    let output = Capture::default();
    let writer = output.clone();
    let subscriber = whit_tracing::subscriber(move || writer.clone());
    let runner = Runner::default();
    tracing::subscriber::with_default(subscriber, || {
        for (sent, failure, end) in [
            (11, Failure::Interrupted, "interrupted"),
            (12, Failure::Transient, "failed"),
            (13, Failure::Outage, "failed"),
            (14, Failure::Unauthorized, "failed"),
        ] {
            let mut run = runner.start();
            assert!(run.owns());
            run.next_push().unwrap().sent = sent;
            let batch = run.fail(failure);
            assert_eq!(batch.sent, sent);
            output.assert_run_end(sent, end);
        }
        assert!(runner.start().owns());
    });
}

#[test]
fn worker_uses_the_same_run_ends_for_stop_and_step_failures() {
    // The engine runs on its own thread, so a thread-local subscriber
    // would not see its spans. Other tests use their own scoped subscriber.
    let output = Capture::default();
    let writer = output.clone();
    tracing::subscriber::set_global_default(whit_tracing::subscriber(move || writer.clone()))
        .unwrap();

    struct StopDuringPush {
        owner: Arc<Mutex<Option<Worker>>>,
        failure: Option<Failure>,
        sent: u32,
        result: mpsc::Sender<Report>,
    }

    impl Handler for StopDuringPush {
        fn push(&mut self, batch: &mut Batch) -> Result<(), Failure> {
            batch.sent = self.sent;
            // Stop on the worker thread, while the owning run is active.
            // If this push succeeds, the next (pull) step is interrupted.
            self.owner.lock().unwrap().take().unwrap().stop();
            self.failure.map_or(Ok(()), Err)
        }

        fn pull(&mut self, _: &Batch) -> Result<PullOutcome, Failure> {
            panic!("a stopped worker must not pull");
        }

        fn finished(&mut self, report: Report, _: &Batch) {
            self.result.send(report).unwrap();
        }
    }

    for (sent, failure, expected, end) in [
        (
            21,
            None,
            StepFailure::Pull(Failure::Interrupted),
            "interrupted",
        ),
        (
            22,
            Some(Failure::Interrupted),
            StepFailure::Push(Failure::Interrupted),
            "interrupted",
        ),
        (
            23,
            Some(Failure::Transient),
            StepFailure::Push(Failure::Transient),
            "failed",
        ),
    ] {
        let engine = Engine::new(Options {
            start_paused: true,
            ..Options::default()
        });
        engine.handle().refresh();
        let owner = Arc::new(Mutex::new(None));
        let (result, received) = mpsc::channel();
        let worker = engine
            .spawn(StopDuringPush {
                owner: owner.clone(),
                failure,
                sent,
                result,
            })
            .unwrap();
        {
            let mut slot = owner.lock().unwrap();
            *slot = Some(worker);
            slot.as_ref().unwrap().resume();
        }
        let report = received.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(report.failure, Some(expected));
        assert!(report.push.progressed);
        assert!(!report.pulled);
        output.assert_run_end(sent, end);
    }
}
