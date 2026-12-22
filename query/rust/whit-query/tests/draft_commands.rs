//! Test-only policy comparison for #31. The editor retains refused taps
//! in arrival order. A shared Reject gate alone never queues or retries them.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use whit_query::{
    changes::ChangeBus,
    command::{Command, CommandError, Concurrency},
    input::{Autosave, Save},
};

use Action::*;
use Op::*;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Op {
    Auto,
    SaveDraft,
    Post,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Tap(usize, Op),
    Run(usize),
    Fail(usize),
    Cancel(usize),
}

type Queues = [Vec<Op>; 2];

fn replay(path: &[Action]) -> Queues {
    // One inner command per editor group. Distinct public operations
    // delegate admission to it, so all of them use the same keyed policy.
    let fail = Arc::new(AtomicBool::default());
    let gate = Arc::new(Command::new(
        ChangeBus::default(),
        Concurrency::Reject.by_key(|(draft, _, _)| *draft),
        |_| {},
        {
            let fail = fail.clone();
            move |(draft, op, save): (usize, Op, Option<Save>)| {
                if fail.load(Relaxed) {
                    return Err(());
                }
                if let Some(save) = save {
                    save.saved();
                }
                Ok((draft, op))
            }
        },
    ));
    let command = |op| {
        let gate = gate.clone();
        Command::from_begin(move |draft| gate.begin((draft, op, None)))
    };
    let save = command(SaveDraft);
    let post = command(Post);
    let delete = command(Delete);
    let begin = |draft, op| match op {
        SaveDraft => save.begin(draft),
        Post => post.begin(draft),
        Delete => delete.begin(draft),
        Auto => unreachable!(),
    };

    // The timer already owns draft 0. Its snapshot is captured before
    // dispatch, so cancelling the worker must also release the Save.
    let mut input = Autosave::default();
    let now = Instant::now();
    let edit = input.edit(now, Duration::ZERO);
    let snapshot = input.begin_due(now).unwrap();
    let first = gate.begin((0, Auto, Some(snapshot))).unwrap();
    let mut workers = [Some(first), None];
    let mut queues = [vec![Auto], vec![]];

    for &action in path {
        match action {
            Tap(key, op) => {
                let call = begin(key, op);
                assert_eq!(call.is_some(), queues[key].is_empty(), "{path:?}");
                if call.is_some() {
                    workers[key] = call;
                }
                queues[key].push(op);
            }
            Run(key) | Fail(key) | Cancel(key) => {
                let op = queues[key].remove(0);
                let call = workers[key].take().unwrap();
                match action {
                    Cancel(_) => drop(call),
                    Fail(_) => {
                        fail.store(true, Relaxed);
                        assert_eq!(call.execute(), Err(CommandError::Failed(())), "{path:?}");
                        fail.store(false, Relaxed);
                    }
                    _ => assert_eq!(call.execute(), Ok((key, op)), "{path:?}"),
                }
                if op == Auto {
                    let saved = action == Run(key);
                    assert_eq!(input.settled_through(edit), saved, "{path:?}");
                    assert_eq!(input.begin().is_some(), !saved, "{path:?}");
                }
                // A terminal outcome lets the owner retry the oldest tap.
                // Whether to proceed after a failed write is application policy.
                if let Some(&next) = queues[key].first() {
                    workers[key] = Some(begin(key, next).unwrap_or_else(|| panic!("{path:?}")));
                }
            }
        }
    }
    for (key, queue) in queues.iter().enumerate() {
        for op in [SaveDraft, Post, Delete] {
            assert_eq!(
                begin(key, op).is_some(),
                queue.is_empty(),
                "{op:?} on draft {key} after {path:?}"
            );
        }
    }
    queues
}

#[test]
fn shared_admission_and_owner_ordering() {
    let graph = whit_machine::explore(
        (vec![], replay(&[])),
        512,
        |(_, q)| q.clone(),
        |(path, queues)| {
            let mut steps = Vec::new();
            let mut add = |a| {
                let mut next = path.clone();
                next.push(a);
                let queues = replay(&next);
                steps.push((a, (next, queues)));
            };
            for (key, queue) in queues.iter().enumerate() {
                // Two waiting slots on the first draft. One independent
                // worker on the second is enough to expose a global gate.
                if queue.len() < [3, 1][key] {
                    for op in [SaveDraft, Post, Delete] {
                        add(Tap(key, op));
                    }
                }
                if !queue.is_empty() {
                    add(Run(key));
                    add(Fail(key));
                    add(Cancel(key));
                }
            }
            steps
        },
    );
    assert!(
        graph
            .edges()
            .any(|(s, a, t)| s[0] == [Auto, Post, Delete] && a == Run(1) && t[0] == s[0])
    );
    graph.assert_leads_to(
        "a held autosave releases even with traffic on the other draft",
        |q| q[0].first() == Some(&Auto),
        |q| q[0].first() != Some(&Auto),
        &[|a| matches!(a, Run(0) | Fail(0) | Cancel(0))],
    );
    println!(
        "{} states, {} transitions",
        graph.len(),
        graph.edges().count()
    );
}

#[test]
fn equal_keys_in_separate_policies_are_independent() {
    let separate = || {
        Command::new(
            ChangeBus::default(),
            Concurrency::Reject.by_key(|&draft| draft),
            |_| {},
            Ok::<usize, ()>,
        )
    };
    let save = separate();
    let post = separate();
    let _saving = save.begin(0).unwrap();
    assert!(post.begin(0).is_some());
    assert!(save.begin(1).is_some());
}

// Contrast Runner's single extra pass with the two existing command policies.
// Admit the followers during the write, then use the same worker after it exits.
#[test]
fn a_burst_while_writing_is_either_queued_in_full_or_declined() {
    type Work = Box<dyn FnOnce() + Send>;
    for (policy, accepted) in [(Concurrency::Serial, 2), (Concurrency::Reject, 0)] {
        let command = Arc::new(Command::new(
            ChangeBus::default(),
            policy,
            |_| {},
            |work: Work| {
                work();
                Ok::<_, ()>(())
            },
        ));
        let (tx, rx) = std::sync::mpsc::channel();
        let during = command.clone();
        command
            .execute(Box::new(move || {
                for _ in 0..2 {
                    if let Some(call) = during.begin(Box::new(|| {})) {
                        tx.send(call).unwrap();
                    }
                }
            }))
            .unwrap();
        let followers: Vec<_> = rx.try_iter().collect();
        assert_eq!(followers.len(), accepted);
        for call in followers {
            call.execute().unwrap();
        }
    }
}
