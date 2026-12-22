//! The real ForwardPager over a source of up to seven rows, two-row pages
//! and a history of two pages. Up to two observers scroll and switch filters
//! while edits with their refresh, discards, failed and malformed reads and
//! up to two concurrent reads interleave. A read samples the source when it
//! starts. Each branch works on a deep copy, and the graph key reads the
//! private state of the pager and its Store.
use super::{Chain, ForwardPage, ForwardPager};
use crate::{
    Job, Observer, Phase,
    model::{Internals, copy, internals},
    paging::Request,
};
use std::{collections::HashSet, num::NonZeroUsize, time::Instant};

use Action::*;
use Outcome::*;

const LIMIT: usize = 2;
const ROWS: u8 = 7;

type Model = ForwardPager<u8, u8, u8, &'static str>;
type Page = (Vec<u8>, Option<u8>);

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
    /// An observer and the last visible row.
    Scroll(usize, usize),
    Edit(u8),
    Discard,
    Filter(usize),
    Take,
    Complete(usize, Outcome),
}

#[derive(Clone, Copy)]
struct Limits {
    subscriptions: u8,
    scrolls: u8,
    edits: u8,
    discards: u8,
    filters: u8,
    faults: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Used {
    subscriptions: u8,
    scrolls: u8,
    edits: u8,
    discards: u8,
    filters: u8,
    faults: u8,
}

/// Filter 0 keeps every row, filter 1 only even rows.
fn rows(source: u8, filter: u8) -> Vec<u8> {
    (0..ROWS)
        .filter(|r| source & (1 << r) != 0 && (filter == 0 || r % 2 == 0))
        .collect()
}

/// A page from the anchor, or the head, with the cursor of the next row.
fn read(request: &Request<u8, u8>, source: u8) -> ForwardPage<u8, u8> {
    let start = request.anchor.unwrap_or(0);
    let mut rest = rows(source, request.filter)
        .into_iter()
        .filter(|r| *r >= start);
    let items: Vec<_> = rest.by_ref().take(LIMIT).collect();
    ForwardPage {
        items,
        next: rest.next(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Shown {
    items: Option<Vec<u8>>,
    after: bool,
    previous: bool,
    error: bool,
    idle: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct World {
    source: u8,
    epoch: u8,
    filters: [Option<u8>; 2],
    /// The source and discard epoch each in-flight read sampled.
    reads: [Option<(u8, u8)>; 2],
    shown: [Option<Shown>; 2],
    used: Used,
}

impl World {
    /// The observer shows a settled run of the current rows, or a failure.
    fn settled(&self, o: usize) -> bool {
        let (Some(filter), Some(s)) = (self.filters[o], &self.shown[o]) else {
            return true;
        };
        s.idle && (s.error || (!s.previous && self.current(filter, s)))
    }

    fn current(&self, filter: u8, s: &Shown) -> bool {
        let Some(items) = &s.items else {
            return false;
        };
        let all = rows(self.source, filter);
        let Some(first) = items.first() else {
            return all.is_empty() && !s.after;
        };
        let Some(start) = all.iter().position(|r| r == first) else {
            return false;
        };
        all.get(start..start + items.len()) == Some(items.as_slice())
            && s.after == (start + items.len() < all.len())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ChainKey {
    pages: Vec<Page>,
    window: Option<(Vec<u8>, bool)>,
    pending: bool,
    restart: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    world: World,
    store: Internals<Request<u8, u8>, Page>,
    chains: [Option<ChainKey>; 2],
    slots: [Option<Request<u8, u8>>; 2],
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
            pager: ForwardPager::new(NonZeroUsize::new(LIMIT).unwrap(), 0, 1, 2),
            world: World {
                // Gaps leave room for inserts between pages.
                source: 0b110_1101,
                epoch: 0,
                filters: [None; 2],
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
        let chains = p
            .chains
            .iter()
            .map(|(id, c)| {
                let chain = Chain {
                    pages: c.pages.clone(),
                    window: c.window.clone(),
                    revision: c.revision,
                    pending: c.pending,
                    restart: c.restart,
                    counted: c.counted,
                };
                (*id, chain)
            })
            .collect();
        Self {
            path: self.path.clone(),
            now: self.now,
            pager: ForwardPager {
                store,
                chains,
                limit: p.limit,
                margin: p.margin,
                retention: p.retention,
                waits: p.waits,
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
        let mut sampled = None;
        let mut fenced = false;
        match action {
            Observe(o) => {
                ids[o] = Some(pager.observe(0, None, now));
                world.filters[o] = Some(0);
                world.shown[o] = None;
                world.used.subscriptions += 1;
            }
            Leave(o) => {
                pager.unsubscribe(ids[o].take().unwrap());
                world.filters[o] = None;
                world.shown[o] = None;
                world.used.subscriptions += 1;
            }
            Scroll(o, last) => {
                let id = ids[o].unwrap();
                let snapshot = pager.snapshot(id, now).unwrap();
                pager.visible(id, snapshot.data_revision.unwrap(), last..last + 1, now);
                world.used.scrolls += 1;
            }
            Edit(r) => {
                world.source ^= 1 << r;
                pager.refresh(now);
                world.used.edits += 1;
            }
            Discard => {
                world.epoch += 1;
                pager.discard(now);
                world.used.discards += 1;
            }
            Filter(o) => {
                let filter = world.filters[o].as_mut().unwrap();
                *filter = 1 - *filter;
                assert!(pager.set_filter(ids[o].unwrap(), *filter, now));
                world.used.filters += 1;
            }
            Take => {
                let job = pager.take_ready(now).unwrap();
                let slot = jobs.iter().position(Option::is_none).unwrap();
                world.reads[slot] = Some((world.source, world.epoch));
                jobs[slot] = Some(job);
            }
            Complete(slot, outcome) => {
                let job = jobs[slot].take().unwrap();
                let (source, epoch) = world.reads[slot].take().unwrap();
                fenced = epoch != world.epoch;
                if outcome == Read && !fenced {
                    sampled = Some((job.key().clone(), read(job.key(), source)));
                }
                let result = match outcome {
                    Read => Ok(read(job.key(), source)),
                    Fail => Err("failed"),
                    Malformed => {
                        malformed = Some(job.key().clone());
                        // A continuation that would repeat this page.
                        let mut page = read(job.key(), source);
                        page.next = job.key().anchor;
                        if page.next.is_none() {
                            page.items.extend([0; LIMIT + 1]);
                        }
                        Ok(page)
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
            let (Some(id), Some(filter)) = (ids[o], world.filters[o]) else {
                continue;
            };
            let snapshot = pager.snapshot(id, now).unwrap();
            let shown = Shown {
                items: snapshot.value.as_deref().map(|w| w.items.clone()),
                after: snapshot.value.as_deref().is_some_and(|w| w.has_after),
                previous: snapshot.previous,
                error: snapshot.error.is_some() || snapshot.reader_panicked,
                idle: snapshot.phase == Phase::Idle,
            };
            if let Some(items) = &shown.items {
                check!("Ordered", items.windows(2).all(|p| p[0] < p[1]), path);
                check!("Retention", items.len() <= 2 * LIMIT, path);
                if !shown.previous {
                    let all = rows(world.source | 0x7f, filter);
                    check!("FilterMatches", items.iter().all(|r| all.contains(r)), path);
                }
            }
            if action == Discard {
                check!("DiscardClears", shown.items.is_none(), path);
            }
            // A read that began before a discard never shows its rows.
            if fenced {
                let old = before[o]
                    .as_ref()
                    .and_then(|s| s.value.as_deref().map(|w| w.items.clone()));
                check!("DiscardFence", shown.items == old, path);
            }
            if shown.idle && !shown.previous && !shown.error {
                check!("IdleIsCurrent", world.current(filter, &shown), path);
            }
            if let Some(key) = &malformed
                && pager.store.watches[&id].key == *key
            {
                let old = before[o]
                    .as_ref()
                    .and_then(|s| s.value.as_deref().map(|w| w.items.clone()));
                check!("MalformedKeepsWindow", shown.items == old, path);
            }
            // Shown even when a write overtook the read: writes may never stop.
            if let Some((key, page)) = &sampled
                && key.anchor.is_none()
                && pager.store.watches[&id].key == *key
            {
                check!(
                    "HeadIsShown",
                    shown.items.as_ref() == Some(&page.items) && shown.after == page.next.is_some(),
                    path
                );
            }
            if !changed.contains(&id) {
                check!("Notified", world.shown[o].as_ref() == Some(&shown), path);
            }
            world.shown[o] = Some(shown);
        }
    }

    fn key(&self) -> Key {
        let chains = self.ids.map(|id| {
            id.map(|id| {
                let c = &self.pager.chains[&id];
                ChainKey {
                    pages: c.pages.iter().map(|p| (p.items.clone(), p.next)).collect(),
                    window: c.window.as_deref().map(|w| (w.items.clone(), w.has_after)),
                    pending: c.pending,
                    restart: c.restart,
                }
            })
        });
        Key {
            world: self.world.clone(),
            store: internals(
                &self.pager.store,
                &self.ids,
                &self.jobs,
                |p| (p.items.clone(), p.next),
                |r| (r.filter, r.anchor),
                self.now,
            ),
            chains,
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
        match (&w.filters[o], &w.shown[o]) {
            (None, _) if u.subscriptions < limits.subscriptions => actions.push(Observe(o)),
            (Some(_), shown) => {
                if u.subscriptions < limits.subscriptions {
                    actions.push(Leave(o));
                }
                if u.filters < limits.filters {
                    actions.push(Filter(o));
                }
                if let Some(Some(items)) = shown.as_ref().map(|s| &s.items)
                    && u.scrolls < limits.scrolls
                {
                    actions.extend((0..items.len()).map(|i| Scroll(o, i)));
                }
            }
            _ => {}
        }
    }
    if u.edits < limits.edits {
        actions.extend((0..ROWS).map(Edit));
    }
    if u.discards < limits.discards {
        actions.push(Discard);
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
        "three pages" => graph.edges().any(|(s, _, t)| {
            s.chains[0].as_ref().is_some_and(|c| c.pages.len() == 2)
                && t.chains[0].as_ref().is_some_and(|c| {
                    c.pages.len() == 2 && c.pages[0] != s.chains[0].as_ref().unwrap().pages[0]
                })
        }),
        "edit while advancing" => graph.edges().any(|(s, a, _)| {
            matches!(a, Edit(_)) && s.chains.iter().flatten().any(|c| c.pending && !c.restart)
        }),
        "shared page" => graph.edges().any(|(k, _, _)| {
            k.chains
                .iter()
                .all(|c| c.as_ref().is_some_and(|c| c.pages.len() > 1))
        }),
        "malformed" => graph
            .edges()
            .any(|(_, a, _)| matches!(a, Complete(_, Malformed))),
        "discard during a read" => graph
            .edges()
            .any(|(s, a, _)| a == Discard && s.world.reads.iter().any(Option::is_some)),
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
    discards: 0,
    filters: 0,
    faults: 0,
};

#[test]
fn scrolls_and_edits() {
    run(NONE, 1 << 16, &["three pages", "edit while advancing"]);
}

#[test]
fn filters_discards_and_faults() {
    let limits = Limits {
        scrolls: 2,
        discards: 1,
        filters: 1,
        faults: 1,
        ..NONE
    };
    run(
        limits,
        1 << 16,
        &["edit while advancing", "malformed", "discard during a read"],
    );
}

#[test]
fn two_views() {
    let limits = Limits {
        subscriptions: 3,
        scrolls: 2,
        ..NONE
    };
    run(limits, 1 << 16, &["edit while advancing", "shared page"]);
}
