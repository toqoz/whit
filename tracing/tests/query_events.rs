use std::sync::{Arc, Mutex, Weak};
use tracing::{Event, Subscriber};
use tracing_subscriber::{Layer, layer::Context, prelude::*};
use whit_query::{changes::ChangeBus, command::Invocation};

uniffi::setup_scaffolding!();

#[whit_query_uniffi::query(Notes)]
fn notes(key: String) -> Result<String, String> {
    Ok(key)
}

struct FailedWake(Weak<NotesStore>);

impl NotesWake for FailedWake {
    fn wake(&self) -> Result<(), NotesWakeError> {
        if let Some(store) = self.0.upgrade() {
            // Replace ourselves with a waker that fails without a replacement.
            store.set_waker(Box::new(Self(Weak::new())));
        }
        Err(NotesWakeError::Failed)
    }
}

#[whit_query_uniffi::command(Submit, notify = external)]
fn submit(phase: u32) -> Option<Invocation<(), String>> {
    match phase {
        0 => panic!("private admission input"),
        1 => Some(Invocation::new(|| panic!("private writer input"))),
        _ => None,
    }
}

#[derive(Default, Clone)]
struct Events(Arc<Mutex<Vec<&'static str>>>);

impl<S: Subscriber> Layer<S> for Events {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if event.metadata().target() == "whit_query" {
            self.0.lock().unwrap().push(event.metadata().name());
        }
    }
}

#[test]
fn only_the_failure_of_the_current_waker_detaches_it() {
    let events = Events::default();
    let subscriber = tracing_subscriber::registry().with(events.clone());
    tracing::subscriber::with_default(subscriber, || {
        let bus = ChangeBus::default();
        let store = NotesStore::new(1);
        store.connect(&bus);
        store.set_waker(Box::new(FailedWake(Arc::downgrade(&store))));
        bus.changed::<NotesStore>(); // replaced before the error returned
        bus.changed::<NotesStore>(); // replacement fails too
        bus.changed::<NotesStore>(); // detached
    });
    assert_eq!(
        *events.0.lock().unwrap(),
        [
            "query.callback_failed",
            "query.callback_failed",
            "query.listener_detached"
        ]
    );
}

#[test]
fn each_unwind_reports_once_even_if_the_handle_is_abandoned_or_reused() {
    let events = Events::default();
    let subscriber = tracing_subscriber::registry().with(events.clone());
    tracing::subscriber::with_default(subscriber, || {
        let command = SubmitCommand::new();
        drop(command.begin(0).unwrap());
        for phase in [0, 1] {
            let call = command.begin(phase).unwrap();
            assert!(matches!(call.execute(), SubmitOutcome::Indeterminate));
            assert!(matches!(call.execute(), SubmitOutcome::Busy));
            assert!(matches!(
                command.run_command(phase),
                SubmitOutcome::Indeterminate
            ));
        }
        assert!(command.begin(2).is_none());
    });
    assert_eq!(*events.0.lock().unwrap(), ["command.indeterminate"; 5]);
}

#[test]
fn a_failing_subscriber_cannot_turn_an_indeterminate_result_into_an_ffi_panic() {
    struct Broken;
    impl<S: Subscriber> Layer<S> for Broken {
        fn on_event(&self, _: &Event<'_>, _: Context<'_, S>) {
            panic!("subscriber failed");
        }
    }

    tracing::subscriber::with_default(tracing_subscriber::registry().with(Broken), || {
        let command = SubmitCommand::new();
        for phase in [0, 1] {
            let call = command.begin(phase).unwrap();
            assert!(matches!(call.execute(), SubmitOutcome::Indeterminate));
        }
    });
}
