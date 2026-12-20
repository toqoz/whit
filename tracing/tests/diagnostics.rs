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

#[test]
fn detail_preserves_spans_and_does_not_format_selected_events() {
    #[derive(Debug)]
    enum Output {
        Name(&'static str),
        Trace(String),
        End,
    }
    struct Private;
    impl std::fmt::Debug for Private {
        fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            panic!("the debug formatter saw a diagnostic field");
        }
    }
    let (tx, rx) = channel();
    let q = LogQueue::start(move |record| tx.send(record).is_ok()).unwrap();
    let events = q.clone();
    let subscriber = whit_tracing::event_names_with_traces(
        &[("whit_query", "failure"), ("app", "detached")],
        move |name| events.try_send(Output::Name(name)),
        q.clone().into_writer(Output::Trace),
    );
    tracing::subscriber::with_default(subscriber, || {
        let _span = tracing::info_span!(target: "whit_query", "observe").entered();
        tracing::warn!(name: "failure", target: "whit_query", private = ?Private);
        tracing::warn!(name: "detached", target: "app", private = ?Private);
        tracing::error!(name: "detached", target: "app_extra", private = ?Private);
        tracing::debug!(target: "whit_sqlite", "one detail");
        tracing::info!(target: "whit_query", "one summary");
        tracing::warn!(name: "failure", target: "whit_query", private = ?Private);
    });
    q.try_send(Output::End);
    let mut names = Vec::new();
    let mut lines = Vec::new();
    loop {
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Output::Name(name) => names.push(name),
            Output::Trace(line) => lines.push(line),
            Output::End => break,
        }
    }
    assert_eq!(names, ["failure", "detached", "failure"]);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[0].contains("observe") && lines[0].contains("one detail"));
    assert!(lines[1].contains("one summary"));
    assert!(lines[2].contains("observe") && lines[2].contains("close"));
}

#[test]
fn direct_and_nested_events_are_routed_by_their_own_metadata() {
    use tracing::callsite::Callsite;

    let (tx, rx) = channel();
    let q = LogQueue::start(move |line| tx.send(line).is_ok()).unwrap();
    let names = q.clone();
    let subscriber = whit_tracing::event_names_with_traces(
        &[("whit_query", "failure")],
        move |name| names.try_send(name.to_owned()),
        q.clone().into_writer(std::convert::identity),
    );
    tracing::subscriber::with_default(subscriber, || {
        // An inner event can change a per-layer filter's thread-local state
        // after the outer enabled check, before its fields are dispatched.
        tracing::warn!(name: "failure", target: "whit_query", private = {
            tracing::info!(target: "whit_query", "nested");
            "sensitive"
        });
        tracing::warn!(name: "failure", target: "whit_query", private = {
            tracing::enabled!(target: "whit_query", tracing::Level::INFO)
        });
        // Event::dispatch doesn't require an enabled check.
        let selected = tracing::callsite! {
            name: "failure", kind: tracing::metadata::Kind::EVENT,
            target: "whit_query", level: tracing::Level::WARN, fields: private
        };
        let unrelated = tracing::callsite! {
            name: "failure", kind: tracing::metadata::Kind::EVENT,
            target: "other", level: tracing::Level::WARN, fields: private
        };
        for meta in [selected.metadata(), unrelated.metadata()] {
            let field = meta.fields().field("private").unwrap();
            tracing::Event::dispatch(
                meta,
                &meta
                    .fields()
                    .value_set(&[(&field, Some(&"sensitive" as &dyn tracing::field::Value))]),
            );
        }
    });
    drop(q);
    let lines: Vec<_> = rx.iter().collect();
    assert!(lines[0].contains("nested"));
    assert_eq!(&lines[1..], ["failure"; 3]);
}
