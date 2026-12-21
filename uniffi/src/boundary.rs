//! Shared by the synchronous scaffolding adapter and the panic reporter.
//! A successful call installs a TLS slot but allocates no channel.
use std::cell::Cell;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

const BUDGET: Duration = Duration::from_millis(250);

#[derive(Default)]
enum State {
    #[default]
    Outside,
    Active,
    Report(Receiver<()>),
}

thread_local! {
    static CALL: Cell<State> = const { Cell::new(State::Outside) };
}

/// A native callback can call back into Rust. Restore the outer scope even
/// when an exception interrupts setup or status conversion.
struct Restore(State);

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = CALL.try_with(|state| state.set(std::mem::take(&mut self.0)));
    }
}

pub fn synchronous<T>(call: impl FnOnce() -> T) -> T {
    let _outer = CALL
        .try_with(|slot| Restore(slot.replace(State::Active)))
        .ok();
    let result = call();
    if let Ok(State::Report(done)) = CALL.try_with(Cell::take) {
        // Each admitted record owns a sender until its sink returns. No
        // values are sent. Disconnect also covers a stopped sink or a drop.
        #[cfg(all(target_os = "ios", target_env = "sim", not(debug_assertions)))]
        let begin = crate::timing::now();
        let _result = done.recv_timeout(BUDGET);
        #[cfg(all(target_os = "ios", target_env = "sim", not(debug_assertions)))]
        crate::timing::finish(
            begin,
            crate::timing::now(),
            matches!(_result, Err(mpsc::RecvTimeoutError::Timeout)),
        );
    }
    result
}

pub fn returned() {
    let _ = CALL.try_with(|slot| slot.set(State::Outside));
}

/// Replace any previous ticket even if none of the queues admit this report.
/// Earlier panics in this call may have been caught inside Rust.
pub fn begin_report() -> Option<Sender<()>> {
    CALL.try_with(|slot| {
        if matches!(slot.take(), State::Outside) {
            return None;
        }
        #[cfg(all(target_os = "ios", target_env = "sim", not(debug_assertions)))]
        crate::timing::start();
        let (ticket, done) = mpsc::channel();
        slot.set(State::Report(done));
        Some(ticket)
    })
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_calls_restore_the_outer_report_and_disarm_on_return() {
        assert!(begin_report().is_none());
        synchronous(|| {
            let outer = begin_report().unwrap();
            synchronous(|| {
                let inner = begin_report().unwrap();
                returned();
                assert!(inner.send(()).is_err());
            });
            assert!(outer.send(()).is_ok());
            returned();
            assert!(outer.send(()).is_err());
        });
        assert!(begin_report().is_none());
    }

    #[test]
    fn a_new_panic_replaces_a_caught_one_even_if_nothing_is_admitted() {
        synchronous(|| {
            let stale = begin_report().unwrap();
            drop(begin_report().unwrap());
            assert!(stale.send(()).is_err());
        });
        assert!(begin_report().is_none());
    }
}
