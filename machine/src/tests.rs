use super::explore;
use Step::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Tick,
    Left,
    Right,
    Finish,
}

#[test]
fn a_continuously_enabled_exit_forces_progress() {
    let graph = explore(
        0,
        5,
        |&n| n,
        |&n| match n {
            0 | 1 => vec![(Tick, 1 - n), (Finish, 2)],
            2 | 4 => vec![(Tick, 3)],
            _ => vec![(Tick, 4)],
        },
    );
    assert_eq!(graph.len(), 5);
    assert_eq!(graph.edges().count(), 7);
    graph.assert_always("bounded", |&n| n < 5);
    // Finish is enabled in both 0 and 1, even after filtering out its target.
    // The later 3–4 cycle is irrelevant because every path into it crosses 2.
    graph.assert_leads_to("finish", |&n| n == 0, |&n| n == 2, &[|a| a == Finish]);
}

#[test]
#[should_panic(expected = "intermittent")]
fn weak_fairness_permits_skipping_an_intermittently_enabled_exit() {
    let graph = explore(
        0,
        3,
        |&n| n,
        |&n| match n {
            0 => vec![(Tick, 1)],
            1 => vec![(Tick, 0), (Finish, 2)],
            _ => vec![],
        },
    );
    graph.assert_leads_to(
        "intermittent",
        |&n| n == 0,
        |&n| n == 2,
        &[|a| a == Tick, |a| a == Finish],
    );
}

#[test]
#[should_panic(expected = "both branches")]
fn a_fair_walk_can_require_multiple_simple_cycles() {
    let graph = explore(
        0,
        4,
        |&n| n,
        |&n| match n {
            0 => vec![(Left, 1), (Right, 2)],
            1 | 2 => vec![(Tick, 0), (Left, 3), (Right, 3)],
            _ => vec![],
        },
    );
    // Left and Right are continuously enabled. Alternating 0–1–0 and
    // 0–2–0 is fair and never reaches 3, but either cycle alone is unfair.
    graph.assert_leads_to(
        "both branches",
        |&n| n == 0,
        |&n| n == 3,
        &[|a| a == Left, |a| a == Right],
    );
}

#[test]
#[should_panic(expected = "stranded")]
fn a_dead_end_after_the_trigger_still_owes_a_response() {
    let graph = explore(
        0,
        3,
        |&n| n,
        |&n| match n {
            0 => vec![(Left, 1), (Right, 2)],
            _ => vec![],
        },
    );
    graph.assert_leads_to("stranded", |&n| n == 0, |&n| n == 2, &[|_| true]);
}

#[test]
#[should_panic(expected = "unreachable request")]
fn a_missing_trigger_cannot_pass_vacuously() {
    let graph = explore(0, 1, |&n| n, |_| vec![(Tick, 0)]);
    graph.assert_leads_to("unreachable request", |&n| n == 1, |&n| n == 0, &[]);
}

#[test]
#[should_panic(expected = "invariant")]
fn an_invariant_is_checked_even_on_the_initial_state() {
    let graph = explore(0, 1, |&n| n, |_| vec![(Tick, 0)]);
    graph.assert_always("invariant", |&n| n != 0);
}

#[test]
#[should_panic(expected = "state limit")]
fn exceeding_the_limit_does_not_return_a_partial_graph() {
    let _ = explore(0_i32, 2, |&n| n, |&n| vec![(Tick, (n + 1).min(2))]);
}

#[test]
#[should_panic(expected = "inconsistent successors")]
fn merging_states_with_different_successor_keys_fails() {
    // Both 0 and 1 project to false, but only 1 can cross the threshold.
    let _ = explore(0_i32, 3, |&n| n >= 2, |&n| vec![(Tick, (n + 1).min(2))]);
}
