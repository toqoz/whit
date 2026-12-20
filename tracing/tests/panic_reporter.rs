use std::backtrace::{Backtrace, BacktraceStatus};
use std::panic::{self, UnwindSafe};
use std::process::Command;
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;
use whit_tracing::native::{PanicOptions, PanicReporter};

fn collect(options: PanicOptions, payload: impl Send + UnwindSafe + 'static) -> Vec<String> {
    let (tx, rx) = channel();
    let reporter = PanicReporter::start(options, move |line| tx.send(line).is_ok()).unwrap();
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| reporter.report(info)));
    let result = panic::catch_unwind(|| panic::panic_any(payload));
    panic::set_hook(previous);
    assert!(result.is_err());
    // Restoring the hook drops the reporter. Drain the worker before asserting.
    rx.iter().collect()
}

fn sink_panic_does_not_feed_back() {
    let (tx, rx) = channel();
    let mut first = true;
    let reporter = PanicReporter::start(
        PanicOptions {
            location: false,
            message: true,
            backtrace: false,
        },
        move |line| {
            if first {
                first = false;
                let _ = panic::catch_unwind(|| panic!("logger failure"));
            }
            tx.send((thread::current().id(), line)).is_ok()
        },
    )
    .unwrap();
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| reporter.report(info)));
    let _ = panic::catch_unwind(|| panic!("original"));
    // Keep the hook installed until the sink has triggered its own panic.
    let received = rx.recv_timeout(Duration::from_secs(5));
    panic::set_hook(previous);
    let (worker, line) = received.unwrap();
    assert_ne!(worker, thread::current().id());
    assert_eq!(line, "rust.panic message=original");
    assert!(rx.recv().is_err());
}

// One process-wide panic hook. No tracing subscriber is installed.
#[test]
fn independent_panic_details_without_tracing() {
    // Set these before the runtime can cache them, without mutating this process.
    if ["RUST_BACKTRACE", "RUST_LIB_BACKTRACE"]
        .iter()
        .any(|name| std::env::var(name).as_deref() != Ok("0"))
    {
        let status = Command::new(std::env::current_exe().unwrap())
            .env("RUST_BACKTRACE", "0")
            .env("RUST_LIB_BACKTRACE", "0")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }

    let defaults = PanicOptions::default();
    let lines = collect(defaults, "example");
    assert!(lines[0].starts_with("rust.panic file=panic_reporter.rs line="));
    assert!(lines[0].ends_with(" message=example"));
    assert!(
        lines[1..]
            .iter()
            .any(|line| line.starts_with("rust.backtrace "))
    );

    let without_stack = collect(
        PanicOptions {
            backtrace: false,
            ..defaults
        },
        "example",
    );
    assert_eq!(without_stack.len(), 1);
    assert!(without_stack[0].starts_with("rust.panic file=panic_reporter.rs line="));
    assert!(without_stack[0].ends_with(" message=example"));

    let off = PanicOptions {
        location: false,
        message: false,
        backtrace: false,
    };
    assert!(collect(off, "secret").is_empty());

    let location = collect(
        PanicOptions {
            location: true,
            ..off
        },
        "secret",
    );
    assert_eq!(location.len(), 1);
    assert!(location[0].starts_with("rust.panic file=panic_reporter.rs line="));
    assert!(location[0].contains(" column="));
    assert!(!location[0].contains("secret"));
    assert!(!location[0].contains("message="));

    let message = PanicOptions {
        message: true,
        ..off
    };
    assert_eq!(
        collect(message, "one\ntwo\0"),
        ["rust.panic message=one two "]
    );
    let long = collect(message, "🦀".repeat(2000));
    assert_eq!(long.len(), 1);
    assert!(long[0].starts_with("rust.panic message=🦀"));
    assert!(long[0].ends_with('…'));
    assert!(long[0].len() <= 1024);
    assert_eq!(
        collect(message, vec!["secret"]),
        ["rust.panic message=<non-string>"]
    );

    let trace = collect(
        PanicOptions {
            backtrace: true,
            ..off
        },
        "secret",
    );
    assert_eq!(trace[0], "rust.panic");
    assert!((2..=129).contains(&trace.len()));
    assert!(
        trace[1..]
            .iter()
            .all(|line| line.starts_with("rust.backtrace ")
                && line.len() <= 1024
                && !line.contains("secret"))
    );
    if Backtrace::force_capture().status() == BacktraceStatus::Captured {
        assert!(trace[1].starts_with("rust.backtrace 0:"), "{trace:?}");
    }
    sink_panic_does_not_feed_back();
}
