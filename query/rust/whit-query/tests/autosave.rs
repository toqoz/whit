//! One owner, three edits, up to two consecutive failures and four clock ticks.
//! Each branch gets its own Autosave and live Save. No sleeps or shared locks.
use std::time::{Duration, Instant};
use whit_query::input::Autosave;

use Action::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Type,
    Urgent,
    Tick,
    Timer,
    Flush,
    Saved,
    Retry,
    Pause,
    Abandon,
    Replace,
}

// Time is in ticks from the start of the trace. Track the first unsubmitted
// edit independently of the requested wake, which may also be a retry.
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
struct State {
    now: u64,
    edits: usize,
    settled: usize,
    writing: Option<usize>,
    first: Option<u64>,
    wake: Option<u64>,
    failures: u32,
}

impl State {
    fn pending(self) -> bool {
        self.edits > self.settled
    }

    fn due(self) -> bool {
        self.wake.is_some_and(|t| t <= self.now)
    }

    fn actions(self) -> Vec<Action> {
        let mut actions = Vec::new();
        if self.edits < 3 {
            actions.extend([Type, Urgent]);
        }
        if self.now < 4 {
            actions.push(Tick);
        }
        if self.pending() {
            actions.push(Replace);
            if self.writing.is_none() {
                actions.push(Flush);
                if self.due() {
                    actions.push(Timer);
                }
            }
        }
        if self.writing.is_some() {
            actions.push(Saved);
            if self.failures < 2 {
                actions.extend([Retry, Pause, Abandon]);
            }
        }
        actions
    }
}

fn replay(path: &[Action], start: Instant) -> State {
    let at = |tick| start + Duration::from_secs(tick);
    let mut input = Autosave::with_max_wait(Duration::from_secs(3));
    let mut revisions = Vec::new();
    let mut save = None;
    let mut s = State::default();
    for &action in path {
        match action {
            Type | Urgent => {
                let delay = if action == Urgent { 0 } else { 2 };
                revisions.push(input.edit(at(s.now), Duration::from_secs(delay)));
                s.edits += 1;
                if !s.due() {
                    let first = *s.first.get_or_insert(s.now);
                    s.wake = Some((s.now + delay).min(first + 3));
                }
            }
            Tick => s.now += 1,
            Timer | Flush => {
                save = if action == Timer {
                    input.begin_due(at(s.now))
                } else {
                    input.begin()
                };
                assert!(save.is_some(), "{path:?}");
                s.writing = Some(s.edits);
                s.first = None;
                s.wake = None;
            }
            Saved | Retry | Pause | Abandon => {
                let write = save.take().unwrap();
                let covered = s.writing.take().unwrap();
                let retry = (action == Retry).then_some(s.now + 1);
                match action {
                    Saved => write.saved(),
                    Abandon => drop(write),
                    _ => write.failed(retry.map(at)),
                }
                // A replacement settles all earlier edits. A write that
                // completes afterwards only relinquishes the writer.
                if covered > s.settled {
                    if action == Saved {
                        s.settled = covered;
                        s.failures = 0;
                    } else {
                        s.failures += 1;
                        if covered == s.edits {
                            s.wake = retry;
                        }
                    }
                }
            }
            Replace => {
                input.replace();
                s.settled = s.edits;
                s.first = None;
                s.wake = None;
                s.failures = 0;
            }
        }
    }
    let check = |input: &Autosave| {
        assert_eq!(input.pending(), s.pending(), "{path:?}");
        assert_eq!(input.failures(), s.failures, "{path:?}");
        assert_eq!(input.deadline(), s.wake.map(at), "{path:?}");
        for (i, &token) in revisions.iter().enumerate() {
            assert_eq!(input.settled_through(token), i < s.settled, "{path:?}");
        }
    };
    check(&input);
    // Probe rejected starts too. This branch is disposable.
    let available = s.pending() && s.writing.is_none();
    let timed = input.begin_due(at(s.now));
    assert_eq!(timed.is_some(), available && s.due(), "{path:?}");
    if timed.is_none() {
        check(&input);
        let manual = input.begin();
        assert_eq!(manual.is_some(), available, "{path:?}");
        if manual.is_none() {
            check(&input);
        }
    }
    s
}

#[test]
fn autosave_across_edits_replacement_and_retries() {
    let start = Instant::now();
    let graph = whit_machine::explore(
        (Vec::new(), replay(&[], start)),
        2_048,
        |(_, state)| *state,
        |(path, state)| {
            state
                .actions()
                .into_iter()
                .map(|a| {
                    let mut next = path.clone();
                    next.push(a);
                    let state = replay(&next, start);
                    (a, (next, state))
                })
                .collect()
        },
    );
    assert!(graph.edges().any(|(s, a, t)| a == Retry
        && s.writing == Some(1)
        && s.settled == 1
        && s.edits == 2
        && t.due()));
    assert!(
        graph
            .edges()
            .any(|(s, a, t)| a == Type && s.first == Some(0) && s.now == 2 && t.wake == Some(3))
    );
    println!(
        "{} states, {} transitions",
        graph.len(),
        graph.edges().count()
    );
}

#[test]
fn an_old_save_cannot_settle_a_reopened_document() {
    let now = Instant::now();
    for outcome in [Saved, Retry, Abandon] {
        let mut old = Autosave::default();
        old.edit(now, Duration::ZERO);
        let late = old.begin().unwrap();
        drop(old);

        // An owner can reuse the document key. Revision numbers are local
        // to each buffer, so only the original Save may finish its write.
        let mut reopened = Autosave::default();
        let fresh = reopened.edit(now, Duration::ZERO);
        let current = reopened.begin_due(now).unwrap();
        match outcome {
            Saved => late.saved(),
            Retry => late.failed(Some(now)),
            _ => drop(late),
        }
        assert!(reopened.pending());
        assert!(!reopened.settled_through(fresh));
        assert_eq!(reopened.failures(), 0);
        assert_eq!(reopened.deadline(), None);
        assert!(reopened.begin().is_none());
        current.saved();
        assert!(reopened.settled_through(fresh));
    }
}
