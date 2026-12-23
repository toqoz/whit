//! The real Pager over a source of up to seven rows, three-row windows and
//! up to two observers. Scrolls, edits with their refresh, filter changes,
//! and failed or malformed reads interleave with up to two reads at once.
//! A read samples the source when it starts. Each branch works on a deep
//! copy of the Pager, and the graph key reads its private state.
use super::{Pager, Position, Request, Viewport};
use crate::{
    Job, Observer, Phase,
    model::{Internals, copy, internals},
    window::Window,
};
use std::{collections::HashSet, num::NonZeroUsize, time::Instant};

use Action::*;
use Outcome::*;

const LIMIT: usize = 3;
const ROWS: u8 = 7;

type Model = Pager<u8, u8, u8, &'static str>;
type Shape = (Vec<u8>, Option<usize>, bool, bool);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Outcome {
    Read,
    Fail,
    Malformed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Action {
    Observe(usize),
    Leave(usize),
    /// An observer, the first visible row and the number of rows.
    Scroll(usize, usize, usize),
    Edit(u8),
    Filter(usize),
    Take,
    Complete(usize, Outcome),
}

#[derive(Clone, Copy)]
struct Limits {
    subscriptions: u8,
    scrolls: u8,
    edits: u8,
    filters: u8,
    faults: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Used {
    subscriptions: u8,
    scrolls: u8,
    edits: u8,
    filters: u8,
    faults: u8,
}

/// Filter 0 keeps every row, filter 1 only even rows.
fn keeps(filter: u8, row: u8) -> bool {
    filter == 0 || row.is_multiple_of(2)
}

fn rows(source: u8, filter: u8) -> Vec<u8> {
    (0..ROWS)
        .filter(|r| source & (1 << r) != 0 && keeps(filter, *r))
        .collect()
}

fn read(request: &Request<u8, u8>, source: u8) -> Window<u8> {
    let rows = rows(source, request.filter);
    let k = request.anchor.unwrap_or(0);
    request.collect(
        rows.iter().rev().filter(|r| **r < k).copied(),
        rows.iter().filter(|r| **r >= k).copied(),
    )
}

fn shape(w: &Window<u8>) -> Shape {
    (w.items.clone(), w.anchor_index, w.has_before, w.has_after)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct View {
    filter: u8,
    /// The row the user last saw at the top of a current window.
    anchor: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Shown {
    value: Option<Shape>,
    previous: bool,
    error: bool,
    idle: bool,
    fetching: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct World {
    source: u8,
    views: [Option<View>; 2],
    /// The source each in-flight read sampled.
    reads: [Option<u8>; 2],
    shown: [Option<Shown>; 2],
    used: Used,
}

impl World {
    /// The observer shows a settled window of the current source around
    /// its anchor, or a failure.
    fn settled(&self, o: usize) -> bool {
        let (Some(view), Some(s)) = (self.views[o], &self.shown[o]) else {
            return true;
        };
        // A failure keeps showing the last window, possibly of another key.
        s.idle && (s.error || (!s.previous && self.current(view, s)))
    }

    fn current(&self, view: View, s: &Shown) -> bool {
        let Some((items, _, before, after)) = &s.value else {
            return false;
        };
        let all = rows(self.source, view.filter);
        let Some(first) = items.first() else {
            return all.is_empty() && !before && !after;
        };
        let Some(start) = all.iter().position(|r| r == first) else {
            return false;
        };
        all.get(start..start + items.len()) == Some(items.as_slice())
            && items.len() == all.len().min(LIMIT)
            && *before == (start > 0)
            && *after == (start + items.len() < all.len())
            && expected(&all, view.anchor).is_some_and(|r| items.contains(&r))
    }
}

/// The row a window must keep in view for this anchor.
fn expected(all: &[u8], anchor: Option<u8>) -> Option<u8> {
    match anchor {
        None => all.first().copied(),
        Some(a) => all.iter().find(|r| **r >= a).or(all.last()).copied(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    world: World,
    store: Internals<Request<u8, u8>, Shape>,
    positions: [Option<(u8, Option<u8>)>; 2],
    slots: [Option<Request<u8, u8>>; 2],
    /// Re-seeking follows subscription order.
    first: Option<usize>,
}

macro_rules! check {
    ($name:literal, $holds:expr, $path:expr) => {
        assert!($holds, "{} failed after {:?}", $name, $path)
    };
}

struct Sim {
    path: Vec<Action>,
    now: Instant,
    pager: Model,
    world: World,
    ids: [Option<Observer>; 2],
    jobs: [Option<Job<Request<u8, u8>>>; 2],
    ready: bool,
}

impl Sim {
    fn new() -> Self {
        let mut sim = Self {
            path: Vec::new(),
            now: Instant::now(),
            pager: Pager::new(NonZeroUsize::new(LIMIT).unwrap(), 0, 1, |r| *r),
            world: World {
                // Gaps leave room for inserts between visible rows.
                source: 0b110_1101,
                views: [None; 2],
                reads: [None; 2],
                shown: [None, None],
                used: Used::default(),
            },
            ids: [None; 2],
            jobs: [None, None],
            ready: false,
        };
        sim.ready = sim.fork().pager.take_ready(sim.now).is_some();
        sim
    }

    fn fork(&self) -> Self {
        let p = &self.pager;
        let (store, jobs) = copy(&p.store, &self.jobs);
        let positions = p
            .positions
            .iter()
            .map(|(id, pos)| {
                let pos = Position {
                    filter: pos.filter,
                    anchor: pos.anchor,
                };
                (*id, pos)
            })
            .collect();
        Self {
            path: self.path.clone(),
            now: self.now,
            pager: Pager {
                store,
                positions,
                limit: p.limit,
                margin: p.margin,
                cursor: p.cursor,
                edge_waits: p.edge_waits,
                last_edge: p.last_edge.clone(),
            },
            world: self.world.clone(),
            ids: self.ids,
            jobs: jobs.try_into().unwrap(),
            ready: false,
        }
    }

    fn apply(&self, action: Action) -> Self {
        let mut sim = self.fork();
        sim.path.push(action);
        sim.step(action);
        sim.ready = sim.fork().pager.take_ready(sim.now).is_some();
        check!(
            "TakeMatchesReady",
            sim.ready == sim.pager.ready_priority(sim.now).is_some(),
            sim.path
        );
        sim
    }

    fn step(&mut self, action: Action) {
        let Self {
            path,
            now,
            pager,
            world,
            ids,
            jobs,
            ..
        } = self;
        let now = *now;
        let before = [0, 1].map(|o| ids[o].and_then(|id| pager.snapshot(id, now)));
        let mut malformed = None;
        let mut finished = None;
        match action {
            Observe(o) => {
                ids[o] = Some(pager.observe(0, None, now));
                world.views[o] = Some(View {
                    filter: 0,
                    anchor: None,
                });
                world.shown[o] = None;
                world.used.subscriptions += 1;
            }
            Leave(o) => {
                pager.unsubscribe(ids[o].take().unwrap());
                world.views[o] = None;
                world.shown[o] = None;
                world.used.subscriptions += 1;
            }
            Scroll(o, start, len) => {
                let id = ids[o].unwrap();
                let snapshot = pager.snapshot(id, now).unwrap();
                let window = snapshot.value.as_ref().unwrap();
                let range = start..start + len;
                let viewport = pager.visible(id, snapshot.data_revision.unwrap(), range, now);
                // With no margin, a current window moves when an edge row
                // that has more rows beyond it comes into view. A wider range
                // may recenter on the window's own anchor and stay.
                let edge = (start == 0 && window.has_before)
                    || (start + len == window.items.len() && window.has_after);
                if !snapshot.previous {
                    let shifted = viewport == Viewport::Shifted;
                    check!("EdgeShifts", shifted == edge || (len > 1 && !shifted), path);
                }
                // Only a window of the observer's own key moves its position,
                // to the first visible row.
                if !snapshot.previous {
                    let view = world.views[o].as_mut().unwrap();
                    view.anchor = if start == 0 && !window.has_before {
                        None
                    } else {
                        Some(window.items[start])
                    };
                }
                // A shift seeks a row in view, never the head, unless the
                // user is at the head.
                if viewport == Viewport::Shifted {
                    let key = &pager.store.watches[&id].key;
                    let at_head = world.views[o].unwrap().anchor.is_none();
                    check!("ShiftSeeksRow", key.anchor.is_some() || at_head, path);
                }
                world.used.scrolls += 1;
            }
            Edit(r) => {
                world.source ^= 1 << r;
                pager.refresh(now);
                world.used.edits += 1;
            }
            Filter(o) => {
                let view = world.views[o].as_mut().unwrap();
                view.filter = 1 - view.filter;
                view.anchor = None;
                assert!(pager.set_filter(ids[o].unwrap(), view.filter, now));
                world.used.filters += 1;
            }
            Take => {
                let job = pager.take_ready(now).unwrap();
                let slot = jobs.iter().position(Option::is_none).unwrap();
                world.reads[slot] = Some(world.source);
                jobs[slot] = Some(job);
            }
            Complete(slot, outcome) => {
                let job = jobs[slot].take().unwrap();
                let source = world.reads[slot].take().unwrap();
                let result = match outcome {
                    Read => {
                        let window = read(job.key(), source);
                        finished = Some((
                            window,
                            [0, 1].map(|o| {
                                ids[o].is_some_and(|id| pager.store.watches[&id].key == *job.key())
                            }),
                        ));
                        Ok(read(job.key(), source))
                    }
                    Fail => Err("failed"),
                    Malformed => {
                        malformed = Some(job.key().clone());
                        let mut w = read(job.key(), source);
                        w.has_before = job.key().anchor.is_none();
                        w.anchor_index = Some(w.items.len());
                        Ok(w)
                    }
                };
                if outcome != Read {
                    world.used.faults += 1;
                }
                pager.complete(job, result);
            }
        }

        let changed: HashSet<_> = pager.take_changed().into_iter().collect();
        for o in 0..2 {
            let (Some(id), Some(view)) = (ids[o], world.views[o]) else {
                continue;
            };
            let snapshot = pager.snapshot(id, now).unwrap();
            let shown = Shown {
                value: snapshot.value.as_deref().map(shape),
                previous: snapshot.previous,
                error: snapshot.error.is_some() || snapshot.reader_panicked,
                idle: snapshot.phase == Phase::Idle,
                fetching: snapshot.phase == Phase::Fetching,
            };
            if let Some((items, ..)) = &shown.value
                && !shown.previous
            {
                check!(
                    "FilterMatches",
                    items.iter().all(|r| keeps(view.filter, *r)),
                    path
                );
            }
            // Every window shown as its own data, including a sample of a
            // read that a later write overtook, keeps the leading row.
            if let Some(window) = snapshot.value.as_ref()
                && !shown.previous
                && !shown.error
            {
                check!(
                    "ShownKeepsAnchor",
                    !super::misses(window, &view.anchor, |r| *r),
                    path
                );
            }
            if shown.idle && !shown.previous && !shown.error {
                check!("IdleIsCurrent", world.current(view, &shown), path);
                // Restoration points at the first visible row, its successor
                // after a deletion, or the head.
                let window = snapshot.value.as_ref().unwrap();
                let restored = pager.restoration_index(id, window).map(|i| window.items[i]);
                let all = rows(world.source, view.filter);
                check!(
                    "AnchorRestored",
                    restored == expected(&all, view.anchor),
                    path
                );
            }
            if let Some(revision) = snapshot.data_revision {
                let position = pager.position_at(id, revision, 0, now);
                let settled = shown.idle && !shown.previous && !shown.error;
                let first = shown.value.as_ref().and_then(|v| v.0.first().copied());
                check!(
                    "PositionOnlyWhenSettled",
                    position == first.filter(|_| settled).map(|r| (view.filter, r)),
                    path
                );
            }
            // Edits can overtake every read. Each success still shows, unless
            // it lost the leading row and the observer seeks that row again.
            if let Some((window, waiting)) = &finished
                && waiting[o]
                && !super::misses(window, &view.anchor, |r| *r)
            {
                let read = shown.value.as_ref() == Some(&shape(window)) && !shown.previous;
                check!("ReadShown", read, path);
            }
            if let Some(key) = &malformed {
                let old = before[o]
                    .as_ref()
                    .and_then(|s| s.value.as_deref().map(shape));
                if pager.store.watches[&id].key == *key {
                    check!("MalformedKeepsWindow", shown.value == old, path);
                }
            }
            if !changed.contains(&id) {
                check!("Notified", world.shown[o].as_ref() == Some(&shown), path);
            }
            // Nothing in this model discards, so a window once shown stays
            // until another replaces it.
            let was_shown = world.shown[o].as_ref().is_some_and(|s| s.value.is_some());
            check!("KeepsDisplay", !was_shown || shown.value.is_some(), path);
            world.shown[o] = Some(shown);
        }
    }

    fn key(&self) -> Key {
        let positions = self.ids.map(|id| {
            id.map(|id| {
                let p = &self.pager.positions[&id];
                (p.filter, p.anchor)
            })
        });
        Key {
            world: self.world.clone(),
            store: internals(
                &self.pager.store,
                &self.ids,
                &self.jobs,
                shape,
                |r| (r.filter, r.anchor),
                self.now,
            ),
            positions,
            slots: [0, 1].map(|i| self.jobs[i].as_ref().map(|j| j.key().clone())),
            first: (0..2)
                .filter(|&o| self.ids[o].is_some())
                .min_by_key(|&o| self.ids[o].unwrap().0),
        }
    }
}

fn steps(s: &Sim, limits: Limits) -> Vec<Action> {
    let w = &s.world;
    let u = w.used;
    let mut actions = Vec::new();
    for o in 0..2 {
        match (&w.views[o], &w.shown[o]) {
            (None, _) if u.subscriptions < limits.subscriptions => actions.push(Observe(o)),
            (Some(_), shown) => {
                if u.subscriptions < limits.subscriptions {
                    actions.push(Leave(o));
                }
                if u.filters < limits.filters {
                    actions.push(Filter(o));
                }
                if let Some(Some((items, ..))) = shown.as_ref().map(|s| &s.value)
                    && u.scrolls < limits.scrolls
                {
                    for len in (1..=2).filter(|n| *n <= items.len()) {
                        actions.extend((0..=items.len() - len).map(|i| Scroll(o, i, len)));
                    }
                }
            }
            _ => {}
        }
    }
    if u.edits < limits.edits {
        actions.extend((0..ROWS).map(Edit));
    }
    if s.ready && s.jobs.iter().any(Option::is_none) {
        actions.push(Take);
    }
    for (slot, job) in s.jobs.iter().enumerate() {
        if job.is_some() {
            actions.push(Complete(slot, Read));
            if u.faults < limits.faults {
                actions.extend([Complete(slot, Fail), Complete(slot, Malformed)]);
            }
        }
    }
    actions
}

fn run(limits: Limits, limit: usize, expect: &[&str]) {
    let started = Instant::now();
    let graph = whit_machine::explore(Sim::new(), limit, Sim::key, |s| {
        steps(s, limits)
            .into_iter()
            .map(|a| (a, s.apply(a)))
            .collect()
    });
    let settled = |k: &Key| (0..2).all(|o| k.world.settled(o));
    graph.assert_leads_to(
        "ObserverSettles",
        |k| !settled(k),
        settled,
        &[|a| a == Take, |a| matches!(a, Complete(..))],
    );
    let reached = |name: &str| match name {
        "shift" => graph.edges().any(|(s, a, t)| {
            matches!(a, Scroll(o, ..) if s.world.shown[o].as_ref().is_some_and(|v| !v.previous)
                && t.world.shown[o].as_ref().is_some_and(|v| v.previous))
        }),
        "edit during a shift" => graph.edges().any(|(s, a, _)| {
            matches!(a, Edit(_)) && s.world.shown.iter().flatten().any(|v| v.previous)
        }),
        "overtaken read" => graph.edges().any(|(s, a, t)| {
            matches!(a, Complete(_, Read))
                && s.world.used.edits > 0
                && t.world
                    .shown
                    .iter()
                    .flatten()
                    .any(|v| !v.idle && !v.fetching && v.value.is_some())
        }),
        "two views" => graph
            .edges()
            .any(|(k, _, _)| k.world.views.iter().all(Option::is_some)),
        "malformed" => graph
            .edges()
            .any(|(_, a, _)| matches!(a, Complete(_, Malformed))),
        _ => unreachable!("{name}"),
    };
    for name in expect {
        assert!(reached(name), "unreached: {name}");
    }
    println!(
        "{} states, {} transitions in {:?}",
        graph.len(),
        graph.edges().count(),
        started.elapsed()
    );
}

const NONE: Limits = Limits {
    subscriptions: 1,
    scrolls: 3,
    edits: 1,
    filters: 0,
    faults: 0,
};

#[test]
fn scrolls_and_edits() {
    run(
        NONE,
        1 << 16,
        &["shift", "edit during a shift", "overtaken read"],
    );
}

#[test]
fn filters_and_faults() {
    let limits = Limits {
        scrolls: 2,
        filters: 1,
        faults: 1,
        ..NONE
    };
    run(
        limits,
        1 << 16,
        &["shift", "edit during a shift", "malformed"],
    );
}

#[test]
fn two_views() {
    let limits = Limits {
        subscriptions: 3,
        scrolls: 1,
        ..NONE
    };
    run(
        limits,
        1 << 16,
        &["shift", "edit during a shift", "two views"],
    );
}

#[test]
#[ignore = "slow"]
fn wider_budgets() {
    let limits = Limits {
        edits: 2,
        filters: 1,
        faults: 1,
        ..NONE
    };
    run(
        limits,
        1 << 21,
        &[
            "shift",
            "edit during a shift",
            "overtaken read",
            "malformed",
        ],
    );
}
