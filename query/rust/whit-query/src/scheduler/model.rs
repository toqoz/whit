//! The real admission policy under every interleaving of a few threads. Each
//! thread asks, sleeps in the Condvar, wakes, runs and releases. A notified
//! thread re-takes the lock later and in any order, and the demand it finds
//! then can be any priority or none.
use super::{Priority, State};
use Action::*;
use Thread::*;

const PRIORITIES: [Priority; 3] = [Priority::Input, Priority::Refresh, Priority::Prefetch];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Thread {
    Out,
    Asleep(usize),
    /// Notified, but it has not taken the lock back yet.
    Woken(usize),
    Running,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Ask(Option<Priority>),
    Wake(usize, Option<Priority>),
    Release,
    DemandChanged,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct World {
    state: State,
    /// Sorted: threads differ only in where they are.
    threads: Vec<Thread>,
}

impl World {
    fn notify(&mut self) {
        for t in &mut self.threads {
            if let Asleep(p) = *t {
                *t = Woken(p);
            }
        }
    }

    /// One turn of the loop in `acquire`.
    fn turn(&mut self, i: usize, capacity: usize, waited: Option<usize>, demand: Option<Priority>) {
        let Some(priority) = demand else {
            self.threads[i] = Out;
            return self.notify();
        };
        let index = priority as usize;
        let turn = self.state.turn(capacity, waited, index);
        if turn.notify {
            self.notify();
        }
        self.threads[i] = if turn.admitted {
            Running
        } else {
            Asleep(index)
        };
    }

    fn apply(&self, capacity: usize, action: Action) -> Self {
        let mut next = self.clone();
        let find = |t| self.threads.iter().position(|x| *x == t).unwrap();
        match action {
            Ask(demand) => next.turn(find(Out), capacity, None, demand),
            Wake(p, demand) => {
                next.state.waiting[p] -= 1;
                next.turn(find(Woken(p)), capacity, Some(p), demand);
            }
            Release => {
                next.state.running -= 1;
                next.threads[find(Running)] = Out;
                next.notify();
            }
            DemandChanged => next.notify(),
        }
        next.threads.sort();
        next
    }

    fn steps(&self, capacity: usize) -> Vec<(Action, Self)> {
        let demands = || PRIORITIES.into_iter().map(Some).chain([None]);
        let mut actions = vec![DemandChanged];
        if self.threads.contains(&Out) {
            actions.extend(demands().map(Ask));
        }
        if self.threads.contains(&Running) {
            actions.push(Release);
        }
        for p in 0..3 {
            if self.threads.contains(&Woken(p)) {
                actions.extend(demands().map(|d| Wake(p, d)));
            }
        }
        actions
            .into_iter()
            .map(|a| (a, self.apply(capacity, a)))
            .collect()
    }
}

#[test]
fn admission() {
    // Four slots and two waiters are the smallest case where an admitted
    // input leaves room for a refresh.
    for (capacity, threads) in [(1, 4), (2, 5), (4, 6)] {
        let initial = World {
            state: State::default(),
            threads: vec![Out; threads],
        };
        let graph = whit_machine::explore(initial, 1 << 13, World::clone, |w| w.steps(capacity));
        let count = |w: &World, t| w.threads.iter().filter(|x| **x == t).count();
        graph.assert_always("Counts", |w| {
            w.state.running == count(w, Running)
                && w.state.running <= capacity
                && (0..3).all(|p| w.state.waiting[p] == count(w, Asleep(p)) + count(w, Woken(p)))
        });
        // Nobody else would wake a thread that sleeps while it may run.
        graph.assert_always("NoMissedWake", |w| {
            (0..3).all(|p| count(w, Asleep(p)) == 0 || !w.state.admits(capacity, p))
        });
        assert!(graph.edges().all(|(from, a, to)| {
            let other = matches!(
                a,
                Ask(Some(Priority::Refresh | Priority::Prefetch))
                    | Wake(_, Some(Priority::Refresh | Priority::Prefetch))
            );
            !other
                || to.state.running == from.state.running
                || to.state.running <= (capacity - 1).max(1)
        }));
        println!(
            "{capacity} slots, {threads} threads: {} states",
            graph.len()
        );
    }
}
