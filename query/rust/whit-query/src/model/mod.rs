//! The real Store under two keys, two observers with different options and
//! an idle cache of one key. Writes, discards, key switches, prefetch hints,
//! pauses, debounce and up to two concurrent reads interleave freely. A read
//! samples the source when it starts. Each value names its key, the discard
//! epoch and the source version it saw.
//!
//! A Job shares its cancellation flag with the Store, so each branch works
//! on a deep copy that gives every entry and its job a fresh shared flag.
//! The graph key destructures the Store's private state, with ranks for
//! turns and use order, and deadlines relative to now.
use crate::{Job, Observer, Options, Phase, Snapshot, Store};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    hash::Hash,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use Action::*;
use Outcome::*;

const KEYS: [u8; 2] = [0, 1];
const TICK: Duration = Duration::from_secs(1);

/// Key, discard epoch and source version.
type Value = (u8, u8, u8);
type Model = Store<u8, Value, &'static str>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Outcome {
    Read,
    Fail,
    Panic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Action {
    Observe(usize, u8),
    Switch(usize, u8),
    Leave(usize),
    Write(u8),
    Discard,
    Prefetch(u8),
    CancelPrefetch(u8),
    Pause(bool),
    Take,
    Complete(u8, Outcome),
    Tick,
}

#[derive(Clone, Copy)]
struct Limits {
    subscriptions: u8,
    writes: u8,
    discards: u8,
    hints: u8,
    pauses: u8,
    faults: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Used {
    subscriptions: u8,
    writes: u8,
    discards: u8,
    hints: u8,
    pauses: u8,
    faults: u8,
}

/// What an observer was last told, up to the Waiting or Queued distinction,
/// which only the passage of time changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Shown {
    value: Option<Value>,
    previous: bool,
    error: bool,
    panicked: bool,
    phase: Seen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Seen {
    Queued,
    Fetching,
    Idle,
}

impl Shown {
    fn of(s: &Snapshot<Value, &'static str>) -> Self {
        Self {
            value: s.value.as_deref().copied(),
            previous: s.previous,
            error: s.error.is_some(),
            panicked: s.reader_panicked,
            phase: match s.phase {
                Phase::Waiting | Phase::Queued => Seen::Queued,
                Phase::Fetching => Seen::Fetching,
                Phase::Idle => Seen::Idle,
            },
        }
    }
}

/// The reference. Everything except `now` is part of the graph key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct World {
    db: [u8; 2],
    epoch: u8,
    paused: bool,
    watching: [Option<u8>; 2],
    /// The value each in-flight read saw, and whether a write or discard
    /// has overtaken it since.
    reads: [Option<(Value, bool)>; 2],
    shown: [Option<Shown>; 2],
    /// What the last failed or panicked read of each key saw.
    faulted: [Option<Value>; 2],
    used: Used,
}

impl World {
    fn fresh(&self, k: u8) -> Value {
        (k, self.epoch, self.db[k as usize])
    }

    /// The observer shows the current source, or a failure it cannot retry
    /// until the next write.
    fn settled(&self, o: usize) -> bool {
        let (Some(k), Some(s)) = (self.watching[o], self.shown[o]) else {
            return true;
        };
        s.phase == Seen::Idle && self.current(k, s)
    }

    /// An idle observer shows the source, or a failure of a read that no
    /// write or discard has overtaken.
    fn current(&self, k: u8, s: Shown) -> bool {
        if s.error || s.panicked {
            self.faulted[k as usize] == Some(self.fresh(k))
        } else {
            s.value == Some(self.fresh(k))
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Entry<W> {
    pub(crate) data: Option<W>,
    pub(crate) error: bool,
    pub(crate) panicked: bool,
    pub(crate) stale: bool,
    pub(crate) cancelled: Option<bool>,
    /// Whether the in-flight job is current, and whether it is behind the barrier.
    pub(crate) job: Option<(bool, bool)>,
    pub(crate) waiting: Option<usize>,
    pub(crate) used: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Watch<K, W> {
    pub(crate) key: K,
    pub(crate) previous: Option<W>,
    pub(crate) delay: i64,
    pub(crate) dirty: bool,
}

/// The private state of a Store, with ranks for turns and use order and
/// deadlines relative to now. Watches follow the observer slots.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Internals<K, W> {
    pub(crate) entries: Vec<(K, Entry<W>)>,
    pub(crate) watches: Vec<Option<Watch<K, W>>>,
    pub(crate) speculative: Vec<(K, i64)>,
    pub(crate) paused: bool,
    pub(crate) turn: usize,
}

impl<K: PartialEq, W> Internals<K, W> {
    pub(crate) fn entry(&self, key: &K) -> Option<&Entry<W>> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, e)| e)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    world: World,
    store: Internals<u8, Value>,
}

fn options(o: usize) -> Options {
    if o == 0 {
        Options {
            debounce: TICK,
            keep_previous: true,
        }
    } else {
        Options::default()
    }
}

/// Ticks ahead of now, or the order among deadlines that have passed,
/// which still breaks ties in take_ready.
fn delay(due: Instant, now: Instant, past: &BTreeSet<Instant>) -> i64 {
    if due > now {
        due.duration_since(now).as_secs() as i64
    } else {
        -(past.range(due..).count() as i64 - 1)
    }
}

fn rank<T: Ord>(values: &BTreeSet<T>, v: T) -> usize {
    values.range(..v).count()
}

/// `order` must be injective on the keys present.
pub(crate) fn internals<K: Clone + Hash + Eq, V, E, W, O: Ord>(
    store: &Store<K, V, E>,
    ids: &[Option<Observer>],
    jobs: &[Option<Job<K>>],
    value: impl Fn(&V) -> W,
    order: impl Fn(&K) -> O,
    now: Instant,
) -> Internals<K, W> {
    let mut turns: BTreeSet<u64> = store
        .entries
        .values()
        .filter_map(|e| e.waiting_since)
        .collect();
    turns.insert(store.turn);
    let used: BTreeSet<u64> = store.entries.values().map(|e| e.last_used).collect();
    let past: BTreeSet<Instant> = store
        .watches
        .values()
        .map(|w| w.due)
        .chain(store.speculative.iter().map(|(_, t)| *t))
        .chain([now])
        .filter(|t| *t <= now)
        .collect();
    let mut entries: Vec<_> = store
        .entries
        .iter()
        .map(|(k, e)| {
            let job = jobs.iter().flatten().find(|j| j.key == *k);
            let entry = Entry {
                data: e.data.as_ref().map(|(_, v)| value(v)),
                error: e.error.is_some(),
                panicked: e.panicked,
                stale: e.stale,
                cancelled: e.running.as_ref().map(|f| f.load(Ordering::Acquire)),
                job: job.map(|j| (j.generation == e.generation, j.generation >= e.barrier)),
                waiting: e.waiting_since.map(|t| rank(&turns, t)),
                used: rank(&used, e.last_used),
            };
            (k.clone(), entry)
        })
        .collect();
    entries.sort_by_key(|(k, _)| order(k));
    let watches = ids
        .iter()
        .map(|id| {
            id.map(|id| {
                let w = &store.watches[&id];
                Watch {
                    key: w.key.clone(),
                    previous: w.previous.as_ref().map(|(_, v)| value(v)),
                    delay: delay(w.due, now, &past),
                    dirty: w.dirty,
                }
            })
        })
        .collect();
    Internals {
        entries,
        watches,
        speculative: store
            .speculative
            .iter()
            .map(|(k, t)| (k.clone(), delay(*t, now, &past)))
            .collect(),
        paused: store.paused,
        turn: rank(&turns, store.turn),
    }
}

/// A Store with the jobs it handed out.
type Copied<K, V, E> = (Store<K, V, E>, Vec<Option<Job<K>>>);

/// A deep copy of a Store and its outstanding jobs. Each copied entry and
/// its copied job share a fresh cancellation flag, as in the original.
pub(crate) fn copy<K: Clone + Hash + Eq, V, E>(
    store: &Store<K, V, E>,
    jobs: &[Option<Job<K>>],
) -> Copied<K, V, E> {
    let flags: HashMap<K, Arc<AtomicBool>> = store
        .entries
        .iter()
        .filter_map(|(k, e)| {
            let f = e.running.as_ref()?;
            Some((
                k.clone(),
                Arc::new(AtomicBool::new(f.load(Ordering::Acquire))),
            ))
        })
        .collect();
    let entries = store
        .entries
        .iter()
        .map(|(k, e)| {
            let entry = crate::Entry {
                data: e.data.clone(),
                error: e.error.clone(),
                generation: e.generation,
                running: e.running.as_ref().map(|_| flags[k].clone()),
                panicked: e.panicked,
                barrier: e.barrier,
                stale: e.stale,
                waiting_since: e.waiting_since,
                last_used: e.last_used,
            };
            (k.clone(), entry)
        })
        .collect();
    let watches = store
        .watches
        .iter()
        .map(|(id, w)| {
            let watch = crate::Watch {
                key: w.key.clone(),
                options: w.options,
                previous: w.previous.clone(),
                due: w.due,
                dirty: w.dirty,
            };
            (*id, watch)
        })
        .collect();
    let jobs = jobs
        .iter()
        .map(|j| {
            j.as_ref().map(|j| Job {
                #[cfg(feature = "tracing")]
                demand: j.demand,
                owner: j.owner,
                started: j.started,
                key: j.key.clone(),
                generation: j.generation,
                cancellation: flags[&j.key].clone(),
            })
        })
        .collect();
    let copy = Store {
        owner: store.owner,
        entries,
        watches,
        speculative: store.speculative.clone(),
        idle_limit: store.idle_limit,
        turn: store.turn,
        paused: store.paused,
        last_read: store.last_read,
    };
    (copy, jobs)
}

macro_rules! check {
    ($name:literal, $holds:expr, $path:expr) => {
        assert!($holds, "{} failed after {:?}", $name, $path)
    };
}

struct Sim {
    path: Vec<Action>,
    now: Instant,
    store: Model,
    world: World,
    ids: [Option<Observer>; 2],
    jobs: [Option<Job<u8>>; 2],
    ready: bool,
    later: bool,
}

impl Sim {
    fn new() -> Self {
        let mut sim = Self {
            path: Vec::new(),
            now: Instant::now(),
            store: Model::new(1),
            world: World::default(),
            ids: [None; 2],
            jobs: [None, None],
            ready: false,
            later: false,
        };
        sim.probe();
        sim
    }

    fn fork(&self) -> Self {
        let (store, jobs) = copy(&self.store, &self.jobs);
        Self {
            path: self.path.clone(),
            now: self.now,
            store,
            world: self.world.clone(),
            ids: self.ids,
            jobs: jobs.try_into().unwrap(),
            ready: false,
            later: false,
        }
    }

    fn apply(&self, action: Action) -> Self {
        let Self {
            mut path,
            mut now,
            mut store,
            mut world,
            mut ids,
            mut jobs,
            ..
        } = self.fork();
        path.push(action);

        let errors = [0, 1]
            .map(|o| ids[o].is_some_and(|id| store.snapshot(id, now).unwrap().error.is_some()));
        let waiting = [0, 1].map(|o| {
            ids[o].is_some_and(|id| store.snapshot(id, now).unwrap().phase == Phase::Waiting)
        });
        let mut hidden = None;
        let mut finished = None;
        match action {
            Observe(o, k) => {
                ids[o] = Some(store.observe(k, options(o), now));
                world.watching[o] = Some(k);
                world.shown[o] = None;
                world.used.subscriptions += 1;
            }
            Switch(o, k) => {
                assert!(store.switch(ids[o].unwrap(), k, now), "{path:?}");
                world.watching[o] = Some(k);
                world.used.subscriptions += 1;
            }
            Leave(o) => {
                let id = ids[o].take().unwrap();
                store.unsubscribe(id);
                assert!(store.snapshot(id, now).is_none(), "{path:?}");
                world.watching[o] = None;
                world.shown[o] = None;
                world.used.subscriptions += 1;
            }
            Write(k) => {
                world.db[k as usize] += 1;
                if let Some((_, overtaken)) = &mut world.reads[k as usize] {
                    *overtaken = true;
                }
                store.invalidate(|x| *x == k, now);
                world.used.writes += 1;
            }
            Discard => {
                world.epoch += 1;
                for (_, overtaken) in world.reads.iter_mut().flatten() {
                    *overtaken = true;
                }
                store.discard(now);
                world.used.discards += 1;
            }
            Prefetch(k) => {
                store.prefetch(k, now);
                world.used.hints += 1;
            }
            CancelPrefetch(k) => {
                store.cancel_prefetch(&k);
                world.used.hints += 1;
            }
            Pause(paused) => {
                store.set_paused(paused);
                world.paused = paused;
                world.used.pauses += 1;
            }
            Take => {
                let job = store.take_ready(now).expect("Take enabled");
                let k = *job.key();
                check!("OneReadPerKey", jobs[k as usize].is_none(), path);
                world.reads[k as usize] = Some((world.fresh(k), false));
                jobs[k as usize] = Some(job);
            }
            Complete(k, outcome) => {
                let job = jobs[k as usize].take().unwrap();
                let (value, overtaken) = world.reads[k as usize].take().unwrap();
                let cancelled = job.cancellation.load(Ordering::Acquire);
                match outcome {
                    Read => {
                        finished = Some(value);
                        let current = store.complete_at(job, Ok(value), now);
                        check!("CurrentCompletion", current != overtaken, path);
                    }
                    Fail => {
                        let current = store.complete_at(job, Err("failed"), now);
                        check!(
                            "CurrentCompletion",
                            current == (!overtaken && !cancelled),
                            path
                        );
                        if cancelled {
                            hidden = Some(k);
                        }
                    }
                    Panic => store.reader_panicked(job),
                }
                if outcome != Read {
                    world.faulted[k as usize] = Some(value);
                    world.used.faults += 1;
                }
            }
            Tick => now += TICK,
        }

        let changed: HashSet<_> = store.take_changed().into_iter().collect();
        let watched: HashSet<_> = world.watching.iter().flatten().collect();
        let running = jobs.iter().flatten().count();
        check!(
            "CacheBound",
            store.entries.len() <= watched.len() + running + store.idle_limit,
            path
        );
        for o in 0..2 {
            let (Some(id), Some(k)) = (ids[o], world.watching[o]) else {
                continue;
            };
            let snapshot = store.snapshot(id, now).unwrap();
            let shown = Shown::of(&snapshot);
            if action == Discard {
                check!("DiscardFence", !shown.error && !shown.panicked, path);
            }
            if let Some(v) = shown.value {
                check!("DiscardFence", v.1 == world.epoch, path);
                if snapshot.previous {
                    check!("PreviousOptIn", options(o).keep_previous && v.0 != k, path);
                } else {
                    check!("KeyIdentity", v.0 == k, path);
                }
                if let Some(Some(old)) = world.shown[o].map(|s| s.value)
                    && old.0 == k
                    && v.0 == k
                    && old.1 == v.1
                {
                    check!("Monotonic", v.2 >= old.2, path);
                }
            }
            if shown.phase == Seen::Idle {
                check!("IdleIsCurrent", world.current(k, shown), path);
            }
            // Only a switch to a key without data, an error or a read waits.
            let waits = matches!(action, Switch(0, _))
                && o == 0
                && !shown.error
                && (shown.value.is_none() || snapshot.previous)
                && shown.phase == Seen::Queued;
            if matches!(action, Observe(p, _) | Switch(p, _) if p == o) {
                check!(
                    "SwitchDebounce",
                    (snapshot.phase == Phase::Waiting) == waits,
                    path
                );
            } else if waiting[o] {
                // Only the interval or another observer's read ends the wait.
                // A key nobody has read has nothing to refresh.
                let early = snapshot.phase == Phase::Queued && action != Tick;
                check!("DebounceKept", !early, path);
            } else {
                check!("RefreshImmediate", snapshot.phase != Phase::Waiting, path);
            }
            // Writes can overtake every read, so waiting for a current one
            // could show nothing forever. Only a discard hides a success.
            if let Some(v) = finished
                && v.0 == k
                && v.1 == world.epoch
            {
                check!("ReadShown", shown.value == Some(v) && !shown.previous, path);
            }
            if hidden == Some(k) {
                check!("CancelledErrorHidden", shown.error == errors[o], path);
            }
            if !changed.contains(&id) {
                check!("Notified", world.shown[o] == Some(shown), path);
            }
            world.shown[o] = Some(shown);
        }
        let mut sim = Self {
            path,
            now,
            store,
            world,
            ids,
            jobs,
            ready: false,
            later: false,
        };
        sim.probe();
        sim
    }

    /// The host arms a timer for next_deadline and asks ready_priority
    /// before take_ready. Probe take_ready on a copy.
    fn probe(&mut self) {
        let (now, path) = (self.now, &self.path);
        let ready = self.store.ready_priority(now).is_some();
        let deadline = self.store.next_deadline();
        check!(
            "PausedIsQuiet",
            !self.world.paused || (!ready && deadline.is_none()),
            path
        );
        check!(
            "DeadlineMatchesReady",
            ready == deadline.is_some_and(|t| t <= now),
            path
        );
        check!(
            "TakeMatchesReady",
            self.fork().store.take_ready(now).is_some() == ready,
            path
        );
        self.ready = ready;
        self.later = deadline.is_some_and(|t| t > now);
    }

    fn key(&self) -> Key {
        Key {
            world: self.world.clone(),
            store: internals(&self.store, &self.ids, &self.jobs, |v| *v, |k| *k, self.now),
        }
    }
}

fn steps(s: &Sim, limits: Limits) -> Vec<Action> {
    let w = &s.world;
    let u = w.used;
    let mut actions = Vec::new();
    if u.subscriptions < limits.subscriptions {
        for (o, watching) in w.watching.iter().enumerate() {
            match *watching {
                None => actions.extend(KEYS.map(|k| Observe(o, k))),
                Some(k) => actions.extend([Switch(o, 1 - k), Leave(o)]),
            }
        }
    }
    if u.writes < limits.writes {
        actions.extend(KEYS.map(Write));
    }
    if u.discards < limits.discards {
        actions.push(Discard);
    }
    if u.hints < limits.hints {
        actions.extend(KEYS.map(Prefetch));
        actions.extend(KEYS.map(CancelPrefetch));
    }
    if u.pauses < limits.pauses {
        actions.push(Pause(!w.paused));
    }
    if s.ready {
        actions.push(Take);
    }
    for k in KEYS {
        if w.reads[k as usize].is_some() {
            actions.push(Complete(k, Read));
            if u.faults < limits.faults {
                actions.extend([Complete(k, Fail), Complete(k, Panic)]);
            }
        }
    }
    if s.later {
        actions.push(Tick);
    }
    actions
}

fn explore(limits: Limits, limit: usize) -> whit_machine::Graph<Key, Action> {
    whit_machine::explore(Sim::new(), limit, Sim::key, |s| {
        steps(s, limits)
            .into_iter()
            .map(|a| (a, s.apply(a)))
            .collect()
    })
}

fn check_graph(graph: &whit_machine::Graph<Key, Action>, expect: &[&str]) {
    let settled = |k: &Key| k.world.paused || (0..2).all(|o| k.world.settled(o));
    graph.assert_leads_to(
        "ObserverSettles",
        |k| !settled(k),
        settled,
        &[|a| a == Take, |a| matches!(a, Complete(..)), |a| a == Tick],
    );
    let reached = |name: &str| {
        match name {
        "sample" => graph.edges().any(|(s, a, t)| {
            matches!(a, Complete(_, Read))
                && s.world.reads.iter().flatten().any(|(_, overtaken)| *overtaken)
                && t.world.shown.iter().flatten().any(|v| v.phase == Seen::Queued && v.value.is_some())
        }),
        "previous" => graph.edges().any(|(k, _, _)| k.world.shown[0].is_some_and(|s| s.previous)),
        "parallel" => graph.edges().any(|(k, _, _)| k.world.reads.iter().all(Option::is_some)),
        "discard during read" => graph
            .edges()
            .any(|(s, a, _)| a == Discard && s.world.reads.iter().any(Option::is_some)),
        "cancelled failure" => graph.edges().any(|(s, a, _)| {
            matches!(a, Complete(k, Fail) if s.store.entry(&k).is_some_and(|e| e.cancelled == Some(true)))
        }),
        "prefetch read" => graph.edges().any(|(s, a, t)| {
            a == Take && !s.store.speculative.is_empty() && t.store.speculative.is_empty()
        }),
        "paused read" => graph
            .edges()
            .any(|(s, a, _)| matches!(a, Complete(..)) && s.world.paused),
        "switch to a failed key" => graph.edges().any(|(s, a, t)| {
            matches!(a, Switch(o, k) if s.store.entry(&k).is_some_and(|e| e.error && e.data.is_none())
                && t.world.watching[o] == Some(k))
        }),
        _ => unreachable!("{name}"),
    }
    };
    for name in expect {
        assert!(reached(name), "unreached: {name}");
    }
}

fn run(limits: Limits, limit: usize, expect: &[&str]) {
    let started = Instant::now();
    let graph = explore(limits, limit);
    check_graph(&graph, expect);
    println!(
        "{} states, {} transitions in {:?}",
        graph.len(),
        graph.edges().count(),
        started.elapsed()
    );
}

const NONE: Limits = Limits {
    subscriptions: 2,
    writes: 1,
    discards: 0,
    hints: 0,
    pauses: 0,
    faults: 0,
};

#[test]
fn prefetch_and_discard() {
    let limits = Limits {
        discards: 1,
        hints: 1,
        ..NONE
    };
    run(
        limits,
        1 << 14,
        &[
            "sample",
            "previous",
            "parallel",
            "discard during read",
            "prefetch read",
        ],
    );
}

#[test]
fn pause_and_failures() {
    let limits = Limits {
        discards: 1,
        pauses: 1,
        faults: 1,
        ..NONE
    };
    run(
        limits,
        1 << 15,
        &[
            "sample",
            "discard during read",
            "cancelled failure",
            "paused read",
        ],
    );
}

#[test]
fn switch_after_failure() {
    let limits = Limits {
        subscriptions: 3,
        faults: 1,
        ..NONE
    };
    run(
        limits,
        1 << 14,
        &[
            "sample",
            "previous",
            "parallel",
            "cancelled failure",
            "switch to a failed key",
        ],
    );
}

#[test]
#[ignore = "slow"]
fn wider_budgets() {
    let limits = Limits {
        subscriptions: 3,
        writes: 2,
        discards: 1,
        hints: 1,
        pauses: 1,
        faults: 1,
    };
    run(
        limits,
        1 << 20,
        &[
            "sample",
            "previous",
            "parallel",
            "discard during read",
            "cancelled failure",
            "prefetch read",
            "paused read",
            "switch to a failed key",
        ],
    );
}
