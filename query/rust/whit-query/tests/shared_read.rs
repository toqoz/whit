//! One key, at most two interchangeable observers, no idle cache. No key
//! switches, invalidations or debounce, so one fixed instant suffices.
use std::sync::atomic::Ordering::Acquire;
use std::time::Instant;
use whit_query::{Options, Phase, Store};

use Action::*;
use Read::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Observe,
    Leave,
    Take,
    Success,
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Read {
    Empty,
    Queued,
    Running,
    Cancelled,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct State {
    observers: usize,
    read: Read,
}

// A Job shares an atomic cancellation flag with its Store. Replay each
// branch from scratch so leaving on one branch cannot cancel a sibling.
// Derive the expected read state from inputs, never from the flag or phase.
fn replay(path: &[Action], now: Instant) -> State {
    let mut store = Store::<_, u32, &str>::new(0);
    let mut observers = Vec::new();
    let mut job = None;
    let mut read = Empty;
    for &action in path {
        match action {
            Observe => {
                observers.push(store.observe("key", Options::default(), now));
                if read == Empty {
                    read = Queued;
                }
            }
            Leave => {
                let id = observers.pop().unwrap();
                store.unsubscribe(id);
                assert!(store.snapshot(id, now).is_none(), "{path:?}");
                if observers.is_empty() {
                    read = match read {
                        Running | Cancelled => Cancelled,
                        _ => Empty,
                    };
                }
            }
            Take => {
                job = store.take_ready(now);
                assert!(job.is_some(), "read not eligible after {path:?}");
                read = Running;
            }
            Success | Interrupted => {
                let result = if action == Success {
                    Ok(7)
                } else {
                    Err("interrupted")
                };
                let accepted = store.complete_at(job.take().unwrap(), result, now);
                assert_eq!(accepted, action == Success, "{path:?}");
                read = match (observers.is_empty(), action) {
                    (true, _) => Empty,
                    (false, Success) => Ready,
                    _ => Queued,
                };
            }
        }
    }

    assert_eq!(store.observer_count(), observers.len(), "{path:?}");
    if let Some(job) = job {
        assert_eq!(
            job.cancellation().load(Acquire),
            read == Cancelled,
            "{path:?}"
        );
    }
    for &id in &observers {
        let snapshot = store.snapshot(id, now).unwrap();
        let phase = match read {
            Queued => Phase::Queued,
            Running | Cancelled => Phase::Fetching,
            Ready => Phase::Idle,
            Empty => unreachable!(),
        };
        assert_eq!(snapshot.phase, phase, "{path:?}");
        assert!(snapshot.error.is_none(), "visible error after {path:?}");
        assert_eq!(
            snapshot.value.as_deref(),
            (read == Ready).then_some(&7),
            "{path:?}"
        );
    }
    // Probe admission even when no Take edge is expected. A cancelled
    // worker still owns its slot until the host returns the job.
    let eligible = read == Queued;
    assert_eq!(store.next_deadline(), eligible.then_some(now), "{path:?}");
    assert_eq!(store.take_ready(now).is_some(), eligible, "{path:?}");
    State {
        observers: observers.len(),
        read,
    }
}

#[test]
fn shared_read_cancellation_and_resubscription() {
    let now = Instant::now();
    let graph = whit_machine::explore(
        (Vec::new(), replay(&[], now)),
        32,
        |(_, state)| *state,
        |(path, state)| {
            let mut steps = Vec::new();
            let mut add = |a| {
                let mut next = path.clone();
                next.push(a);
                let observed = replay(&next, now);
                steps.push((a, (next, observed)));
            };
            if state.observers < 2 {
                add(Observe);
            }
            if state.observers > 0 {
                add(Leave);
            }
            match state.read {
                Queued => add(Take),
                Running => add(Success),
                Cancelled => {
                    add(Success);
                    add(Interrupted);
                }
                _ => {}
            }
            steps
        },
    );
    for completion in [Success, Interrupted] {
        assert!(graph.edges().any(|(s, action, _)| {
            s.read == Cancelled && s.observers == 2 && action == completion
        }));
    }
    println!(
        "{} states, {} transitions in {:?}",
        graph.len(),
        graph.edges().count(),
        now.elapsed()
    );
}
