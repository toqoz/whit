//! This integration-test binary owns its process-wide panic hook.
use runtime::{RustBuffer, RustCallError, RustCallStatus, RustCallStatusCode as Code};
use std::mem::ManuallyDrop;
use std::panic::{self, UnwindSafe};
use std::sync::{Arc, Mutex, mpsc::channel};
use std::time::{Duration, Instant};
use whit_tracing::native::{LogQueue, PanicDelivery, PanicOptions, PanicReporter};

const BUDGET: Duration = Duration::from_millis(250);

fn call(f: impl FnOnce() -> Result<i32, RustCallError> + UnwindSafe) -> (Code, i32, Vec<u8>) {
    let mut status = RustCallStatus::default();
    let value = runtime::rust_call(&mut status, f);
    outcome(status, value)
}

fn outcome(status: RustCallStatus, value: i32) -> (Code, i32, Vec<u8>) {
    let bytes = ManuallyDrop::into_inner(status.error_buf).destroy_into_vec();
    (status.code, value, bytes)
}

// Both sinks need a lock that can only be released by unwinding the export.
// Compare what was present at return with everything ultimately delivered.
fn delivered_before_return() -> bool {
    let lock = Arc::new(Mutex::new(()));
    let (tx, rx) = channel();
    let sink = || {
        let lock = lock.clone();
        let tx = tx.clone();
        move |line: String| {
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            tx.send(Some(line)).is_ok()
        }
    };
    let fixed = LogQueue::start(sink()).unwrap();
    let reporter = PanicReporter::start(
        PanicOptions {
            message: false,
            ..PanicOptions::default()
        },
        sink(),
    )
    .unwrap();
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let delivery = PanicDelivery::begin();
        fixed.try_send_tracked("fixed".into(), &delivery);
        reporter.report_tracked(info, &delivery);
    }));
    let mut status = RustCallStatus::default();
    let value = runtime::rust_call(&mut status, || {
        let _guard = lock.lock().unwrap();
        panic!("test payload")
    });
    // Mark return on the same channel before decoding the error or draining
    // any lines. A worker can still send frames while the test reads them.
    tx.send(None).unwrap();
    drop(tx);
    panic::set_hook(previous);
    let mut received = rx.into_iter();
    let early: Vec<_> = received
        .by_ref()
        .map_while(std::convert::identity)
        .collect();
    let late: Vec<_> = received.flatten().collect();
    let result = outcome(status, value);
    // The transparent runtime preserves the exception even though the
    // reporter was expressly configured to omit the message.
    assert_eq!(result, (Code::UnexpectedError, 0, b"test payload".to_vec()));
    // Even the first panic must deliver both records before returning.
    assert!(early.iter().any(|s| s == "fixed"));
    assert!(early.iter().any(|s| s.starts_with("rust.panic file=")));
    let lines = [&early[..], &late[..]].concat();
    assert!(lines.iter().any(|s| s.starts_with("rust.backtrace 0:")));
    assert!(!lines.iter().any(|s| s.contains("test payload")));
    late.is_empty()
}

fn reentrant_sink(tracked: bool) {
    let (fixed_tx, fixed_rx) = channel();
    let (detail_tx, detail_rx) = channel();
    let (event_tx, event_rx) = channel();
    let events = LogQueue::start(move |event| event_tx.send(event).is_ok()).unwrap();
    let mut first = true;
    let fixed = LogQueue::start(move |()| {
        // Simulate a sink that reenters a failing export and keeps running.
        // Limit reentry to one attempt even if the hook feeds this queue.
        if first {
            first = false;
            let _ = call(|| panic!("sink"));
            events.try_send("event");
        }
        fixed_tx.send(()).is_ok()
    })
    .unwrap();
    let reporter = PanicReporter::start(
        PanicOptions {
            location: false,
            message: true,
            backtrace: false,
        },
        move |line| detail_tx.send(line).is_ok(),
    )
    .unwrap();
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let delivery = PanicDelivery::begin();
        if tracked {
            fixed.try_send_tracked((), &delivery);
        } else {
            fixed.try_send(());
        }
        reporter.report_tracked(info, &delivery);
    }));
    // A panic outside UniFFI must still reach both queues.
    let _ = panic::catch_unwind(|| panic!("original"));
    let delivered = fixed_rx.recv_timeout(Duration::from_secs(5));
    panic::set_hook(previous);
    delivered.unwrap();
    assert!(fixed_rx.recv().is_err());
    assert_eq!(
        detail_rx.iter().collect::<Vec<_>>(),
        ["rust.panic message=original"]
    );
    assert_eq!(event_rx.iter().collect::<Vec<_>>(), ["event"]);
}

fn blocked_sink() {
    let (release, gate) = channel();
    let reporter = PanicReporter::start(
        PanicOptions {
            backtrace: false,
            ..PanicOptions::default()
        },
        move |_| {
            // Watchdog only. A broken boundary must not hang the test suite.
            let _ = gate.recv_timeout(Duration::from_secs(5));
            false
        },
    )
    .unwrap();
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| reporter.report(info)));

    // All three callbacks recovered inside Rust. Even InternalError, which
    // produces the same status as an unwind, must discard the pending wait.
    let mut fastest = [Duration::MAX; 3];
    for _ in 0..5 {
        for (index, elapsed) in fastest.iter_mut().enumerate() {
            let start = Instant::now();
            let result = call(|| {
                let _ = panic::catch_unwind(|| panic!("caught"));
                match index {
                    0 => Ok(7),
                    1 => Err(RustCallError::Error(RustBuffer::from_vec(vec![42]))),
                    _ => Err(RustCallError::InternalError("invalid".into())),
                }
            });
            *elapsed = (*elapsed).min(start.elapsed());
            match index {
                0 => assert_eq!(result, (Code::Success, 7, vec![])),
                1 => assert_eq!(result, (Code::Error, 0, vec![42])),
                _ => assert_eq!(result, (Code::UnexpectedError, 0, b"invalid".to_vec())),
            }
        }
    }
    let start = Instant::now();
    let result = call(|| panic!("escaped"));
    let elapsed = start.elapsed();
    panic::set_hook(previous);
    release.send(()).expect("worker watchdog expired");
    assert_eq!(result, (Code::UnexpectedError, 0, b"escaped".to_vec()));
    // Check a lower bound only. Busy hosts can overshoot a deadline.
    assert!(elapsed >= BUDGET, "{elapsed:?}");
    // Caught panics must stay fast even if the delivery budget grows.
    let caught_limit = Duration::from_millis(20);
    assert!(
        fastest.iter().all(|&time| time < caught_limit),
        "{fastest:?}"
    );
}

fn stalled_queue() {
    let (release, gate) = channel();
    let (entered, started) = channel();
    let slow = LogQueue::start(move |()| {
        let _ = entered.send(());
        gate.recv_timeout(Duration::from_secs(5)).is_ok()
    })
    .unwrap();
    let (sent, received) = channel();
    let fast = LogQueue::start(move |()| {
        std::thread::sleep(Duration::from_millis(5));
        sent.send(()).is_ok()
    })
    .unwrap();
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |_| {
        let delivery = PanicDelivery::begin();
        slow.try_send_tracked((), &delivery);
        fast.try_send_tracked((), &delivery);
    }));
    let run = || {
        let start = Instant::now();
        let result = call(|| panic!("escaped"));
        let elapsed = start.elapsed();
        assert_eq!(result.0, Code::UnexpectedError);
        received.try_recv().expect("the other sink was not awaited");
        elapsed
    };

    let first = run();
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let next = (0..3).map(|_| run()).min().unwrap();
    release.send(()).unwrap();
    // The second record entered the slow sink, so the first is finished.
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let resumed = run();
    panic::set_hook(previous);
    drop(release);
    assert!(
        first >= BUDGET && resumed >= BUDGET,
        "{first:?} {resumed:?}"
    );
    assert!(next < BUDGET, "{next:?}");
}

#[test]
fn synchronous_unwind_delivery() {
    let first = delivered_before_return();
    if cfg!(debug_assertions) {
        // Cold symbol resolution can delay the frames in a debug build.
        assert!(first || (0..3).any(|_| delivered_before_return()));
    } else {
        assert!(
            first,
            "release frames arrived after the first call returned"
        );
    }
    reentrant_sink(true);
    reentrant_sink(false);
    blocked_sink();
    stalled_queue();
}
