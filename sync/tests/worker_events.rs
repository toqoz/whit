#![cfg(feature = "tracing")]

use std::{sync::mpsc, time::Duration};
use whit_sync::{Batch, Engine, Failure, Handler, PullOutcome, Report, events};

struct TestHandler {
    fail_worker: bool,
    tx: mpsc::Sender<&'static str>,
}

impl Handler for TestHandler {
    fn push(&mut self, _: &mut Batch) -> Result<(), Failure> {
        Err(Failure::Unauthorized)
    }

    fn pull(&mut self, _: &Batch) -> Result<PullOutcome, Failure> {
        unreachable!()
    }

    fn finished(&mut self, _: Report, _: &Batch) {
        if self.fail_worker {
            panic!("publication failed");
        }
        self.tx.send("finished").unwrap();
    }

    fn worker_failed(&mut self) {
        self.tx.send("handler").unwrap();
        panic!("terminal handler failed");
    }
}

// The worker thread uses the global subscriber. Keep this test in its own binary.
#[test]
fn terminal_event_and_handler_are_isolated_and_ordered() {
    let (tx, rx) = mpsc::channel();
    let reports = tx.clone();
    tracing::subscriber::set_global_default(whit_tracing::event_names(
        &[events::WORKER_FAILED],
        move |name| {
            reports.send(name).unwrap();
            panic!("subscriber failed");
        },
    ))
    .unwrap();
    let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();

    let healthy = Engine::default()
        .spawn(TestHandler {
            fail_worker: false,
            tx: tx.clone(),
        })
        .unwrap();
    assert_eq!(next(), "finished");
    healthy.stop();

    let broken = Engine::default()
        .spawn(TestHandler {
            fail_worker: true,
            tx,
        })
        .unwrap();
    assert_eq!(next(), "sync.worker_failed");
    assert!(broken.is_failed());
    assert_eq!(next(), "handler");
    broken.stop();
    assert!(rx.try_recv().is_err());
}
