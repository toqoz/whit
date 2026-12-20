use std::sync::mpsc::{channel, sync_channel};
use std::time::Duration;
use whit_tracing::native::LogQueue;

#[test]
fn exact_event_names_without_fields_spans_or_debug_formatting() {
    struct Private;
    impl std::fmt::Debug for Private {
        fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            panic!("a field was formatted");
        }
    }
    let (tx, rx) = channel();
    let subscriber = whit_tracing::event_names(&[("app", "allowed")], move |name| {
        tx.send(name).unwrap();
    });
    tracing::subscriber::with_default(subscriber, || {
        tracing::error!(name: "other", target: "app", "private");
        tracing::error!(name: "allowed", target: "app_extra", "private");
        let span = tracing::error_span!(target: "app", "allowed", value = ?Private);
        assert!(span.is_disabled());
        tracing::info!(name: "allowed", target: "app", value = ?Private, "private");
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["allowed"]);
    });
}

#[test]
fn full_queue_drops_reports_and_a_failed_sink_stops_delivery() {
    let (tx, rx) = channel();
    let (release, gate) = sync_channel(0);
    let q = LogQueue::start(move |n| {
        tx.send(n).unwrap();
        gate.recv().unwrap();
        false
    })
    .unwrap();
    let timeout = Duration::from_secs(5);
    q.try_send(0);
    assert_eq!(rx.recv_timeout(timeout).unwrap(), 0);
    let (done, wait) = channel();
    let sender = q.clone();
    std::thread::spawn(move || {
        for n in 1..1024 {
            sender.try_send(n);
        }
        done.send(()).unwrap();
    });
    wait.recv_timeout(timeout).unwrap();
    release.send(()).unwrap();
    assert_eq!(
        rx.recv_timeout(timeout),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
    q.try_send(1024);
}
