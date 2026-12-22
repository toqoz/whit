//! Reference behavior for #31. One account, unbounded scan budget, no
//! transport failures. A wake carries no input and no promise of a result.
use whit_sync::{Run, Runner, Step};

use Action::*;
use Phase::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Start,
    Notify,
    Next,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Phase {
    #[default]
    Idle,
    BeforePush,
    BeforePull,
    Draining,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct State {
    phase: Phase,
    owed: bool,
}

fn replay(path: &[Action]) -> State {
    let runner = Runner::default();
    let mut owner = None;
    let mut state = State::default();
    for &action in path {
        match action {
            Start => {
                let mut call = runner.start();
                assert_eq!(call.owns(), state.phase == Idle, "{path:?}");
                if state.phase == Idle {
                    owner = Some(call);
                    state.phase = BeforePush;
                } else {
                    // A follower returns immediately, even before the
                    // owner's first push. It must not steal the next pass.
                    assert!(call.next_step().is_none(), "{path:?}");
                    state.owed = true;
                }
            }
            Notify => {
                runner.notify();
                state.owed = state.phase != Idle;
            }
            Next => {
                let run = owner.as_mut().unwrap();
                advance(run, &mut state, path);
                if state.phase == Idle {
                    owner = None;
                }
            }
        }
    }
    // A missing early wake may be invisible until after the pull.
    // Drain every branch before merging it, without any new callers.
    if let Some(mut run) = owner {
        let mut rest = state;
        while rest.phase != Idle {
            advance(&mut run, &mut rest, path);
        }
    }
    state
}

fn advance(run: &mut Run<'_>, state: &mut State, path: &[Action]) {
    match state.phase {
        BeforePush => {
            assert!(matches!(run.next_step(), Some(Step::Push(_))), "{path:?}");
            state.phase = BeforePull;
        }
        BeforePull => {
            assert!(matches!(run.next_step(), Some(Step::Pull(_))), "{path:?}");
            state.phase = Draining;
        }
        Draining if state.owed => {
            assert!(matches!(run.next_step(), Some(Step::Push(_))), "{path:?}");
            state.owed = false;
        }
        Draining => {
            assert!(run.next_step().is_none(), "{path:?}");
            assert!(!run.owns(), "{path:?}");
            state.phase = Idle;
        }
        Idle => unreachable!(),
    }
}

#[test]
fn wakes_coalesce_into_one_extra_push_until_it_starts() {
    let graph = whit_machine::explore(
        (Vec::new(), State::default()),
        12,
        |(_, state)| *state,
        |(path, state)| {
            [Start, Notify, Next]
                .into_iter()
                .filter(|&a| a != Next || state.phase != Idle)
                .map(|a| {
                    let mut next = path.clone();
                    next.push(a);
                    let state = replay(&next);
                    (a, (next, state))
                })
                .collect()
        },
    );
    graph.assert_leads_to(
        "a healthy owner services a wake even when other callers keep arriving",
        |s| s.owed,
        |s| s.phase == Draining && !s.owed,
        &[|a| a == Next],
    );
    assert!(
        graph
            .edges()
            .any(|(s, a, t)| s.phase == BeforePull && s.owed && a == Start && t == s)
    );
    assert!(
        graph
            .edges()
            .any(|(s, a, t)| s.phase == Draining && !s.owed && a == Notify && t.owed)
    );
    println!(
        "{} states, {} transitions",
        graph.len(),
        graph.edges().count()
    );
}

// Keep a complete history across joins. Two callers during the push
// and one notification during the pull require only one extra push.
// A later wake during that extra push requests one further pass.
#[test]
fn a_burst_and_a_wake_during_the_follow_up() {
    let end = replay(&[
        Start, Next, Start, Start, Next, Notify, Next, Notify, Next, Next,
    ]);
    assert_eq!(end, State::default());
}

#[test]
fn a_wake_does_not_survive_an_aborted_owner() {
    let runner = Runner::default();
    let mut owner = runner.start();
    assert!(owner.next_push().is_some());
    assert!(!runner.start().owns());
    drop(owner);

    let mut restarted = runner.start();
    assert!(restarted.owns());
    assert!(restarted.next_push().is_some());
    assert!(restarted.next_push().is_none());
}
