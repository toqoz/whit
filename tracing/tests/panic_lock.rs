#![cfg(all(
    not(miri),
    any(target_os = "linux", target_os = "macos"),
    any(
        target_arch = "x86_64",
        target_arch = "x86",
        target_arch = "aarch64",
        target_arch = "arm"
    )
))]

use std::panic;
use std::process::Command;
use std::sync::mpsc::{channel, sync_channel};
use std::thread;
use std::time::Duration;
use whit_tracing::native::{PanicOptions, PanicReporter};

#[test]
fn panic_hook_survives_busy_and_poisoned_resolver() {
    // Poisoning backtrace's global mutex is permanent. A regression can
    // also abort the process by panicking inside a panic hook.
    const CHILD: &str = "WHIT_PANIC_LOCK_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .env(CHILD, "1")
            .arg("--nocapture")
            .status()
            .unwrap();
        assert!(status.success(), "panic reporter subprocess: {status}");
        return;
    }

    let (tx, rx) = channel();
    let reporter =
        PanicReporter::start(PanicOptions::default(), move |line| tx.send(line).is_ok()).unwrap();
    let (entered, ready) = sync_channel(0);
    let (release, resume) = sync_channel(0);
    let resolver = thread::spawn(move || {
        // resolve subtracts one from a return address.
        let pc = panic_hook_survives_busy_and_poisoned_resolver as *const () as usize + 1;
        let mut entered = Some(entered);
        backtrace::resolve(pc as *mut _, |_| {
            if let Some(entered) = entered.take() {
                entered.send(()).unwrap();
                // A watchdog lets a broken hook return so the test can fail.
                if resume.recv_timeout(Duration::from_secs(10)).is_ok() {
                    panic!("poison the resolver");
                }
            }
        });
    });
    ready
        .recv_timeout(Duration::from_secs(10))
        .expect("the symbol resolver did not enter its callback");
    let resolver_id = resolver.thread().id();
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if thread::current().id() != resolver_id {
            reporter.report(info);
        }
    }));

    let _ = panic::catch_unwind(|| panic!("first"));
    // Only a hook which returned while the lock was held can release it.
    let released = release.send(());
    let poisoned = resolver.join();
    let _ = panic::catch_unwind(|| panic!("second"));
    // Drop the reporter and drain the worker before restoring the test
    // harness hook. The worker may still be catching the poisoned lock.
    panic::set_hook(Box::new(|_| {}));
    let lines: Vec<_> = rx.iter().collect();
    panic::set_hook(previous);

    released.expect("the panic hook waited for the resolver");
    assert!(poisoned.is_err());
    let mut stream = lines.iter().peekable();
    for message in ["first", "second"] {
        let header = stream.next().expect("missing panic header");
        assert!(header.starts_with("rust.panic ") && header.ends_with(message));
        let mut component = false;
        while let Some(frame) = stream.next_if(|line| line.starts_with("rust.backtrace ")) {
            if frame.contains("[whit:v2 component ") {
                // A failed lock acquisition leaves backtrace's TLS reentry
                // flag set. Retrying on this worker could bypass the lock.
                assert!(frame.ends_with(']'), "retried poisoned resolver: {frame}");
                component = true;
            }
        }
        assert!(component, "no component frame for {message}: {lines:?}");
    }
    assert!(stream.next().is_none());
}
