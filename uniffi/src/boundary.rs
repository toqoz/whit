//! Shared by the synchronous scaffolding adapter and the panic reporter.
//! A successful call installs a TLS slot but allocates no channel.
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const BUDGET: Duration = Duration::from_millis(250);

pub type Report = Sender<Weak<Ticket>>;

/// Count outstanding timeouts per queue. Concurrent calls can time out
/// before either sees the other's timeout.
#[derive(Default)]
pub struct QueueGuard(Arc<AtomicUsize>);

pub struct Ticket {
    _report: Report,
    stalled: Arc<AtomicUsize>,
    expired: AtomicBool,
}

impl QueueGuard {
    pub fn track(&self, report: &Report) -> Option<Arc<Ticket>> {
        if self.0.load(Relaxed) != 0 {
            return None;
        }
        let ticket = Arc::new(Ticket {
            _report: report.clone(),
            stalled: self.0.clone(),
            expired: AtomicBool::new(false),
        });
        report.send(Arc::downgrade(&ticket)).ok()?;
        Some(ticket)
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if *self.expired.get_mut() {
            self.stalled.fetch_sub(1, Relaxed);
        }
    }
}

fn wait(done: Receiver<Weak<Ticket>>, budget: Duration) {
    #[cfg(all(target_os = "ios", target_env = "sim", not(debug_assertions)))]
    let begin = crate::timing::now();
    let start = Instant::now();
    let mut tickets = Vec::new();
    // All registrations come from the hook. Even if preempted past the
    // deadline, drain queued registrations with a zero timeout.
    loop {
        match done.recv_timeout(budget.saturating_sub(start.elapsed())) {
            Ok(ticket) => tickets.push(ticket),
            Err(RecvTimeoutError::Disconnected) => {
                #[cfg(all(target_os = "ios", target_env = "sim", not(debug_assertions)))]
                crate::timing::finish(begin, crate::timing::now(), false);
                return;
            }
            Err(RecvTimeoutError::Timeout) => break,
        }
    }
    #[cfg(all(target_os = "ios", target_env = "sim", not(debug_assertions)))]
    crate::timing::finish(begin, crate::timing::now(), true);
    // Only queued or in-flight entries still own their ticket. Upgrading
    // keeps Drop from racing the increment if a sink returns right now.
    for ticket in tickets.into_iter().filter_map(|ticket| ticket.upgrade()) {
        if !ticket.expired.swap(true, Relaxed) {
            ticket.stalled.fetch_add(1, Relaxed);
        }
    }
}

#[derive(Default)]
enum State {
    #[default]
    Outside,
    Active,
    Report(Receiver<Weak<Ticket>>),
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
        wait(done, BUDGET);
    }
    result
}

pub fn returned() {
    let _ = CALL.try_with(|slot| slot.set(State::Outside));
}

/// Replace any previous ticket even if none of the queues admit this report.
/// Earlier panics in this call may have been caught inside Rust.
pub fn begin_report() -> Option<Report> {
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
                assert!(inner.send(Weak::new()).is_err());
            });
            assert!(outer.send(Weak::new()).is_ok());
            returned();
            assert!(outer.send(Weak::new()).is_err());
        });
        assert!(begin_report().is_none());
    }

    #[test]
    fn a_new_panic_replaces_a_caught_one_even_if_nothing_is_admitted() {
        synchronous(|| {
            let stale = begin_report().unwrap();
            drop(begin_report().unwrap());
            assert!(stale.send(Weak::new()).is_err());
        });
        assert!(begin_report().is_none());
    }

    #[test]
    fn overlapping_timeouts_recover_only_when_all_entries_are_gone() {
        let queue = QueueGuard::default();
        let other = QueueGuard::default();
        let (one, first) = mpsc::channel();
        let (two, second) = mpsc::channel();
        let a = queue.track(&one).unwrap();
        let b = queue.track(&two).unwrap();
        let c = other.track(&one).unwrap();
        drop((one, two));
        std::thread::scope(|scope| {
            scope.spawn(|| wait(first, Duration::ZERO));
            wait(second, Duration::ZERO);
        });
        let (probe, _rx) = mpsc::channel();
        assert!(other.track(&probe).is_none());
        drop(c);
        assert!(other.track(&probe).is_some());
        drop(a);
        assert!(queue.track(&probe).is_none());
        drop(b);
        assert!(queue.track(&probe).is_some());
    }
}
