#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

use std::collections::{HashMap, VecDeque};
use std::fmt::Debug;
use std::hash::Hash;

#[cfg(test)]
mod tests;

/// Reachable states in breadth-first order, with a shortest path to each.
pub struct Graph<K, A> {
    keys: Vec<K>,
    out: Vec<Vec<(A, usize)>>,
    parent: Vec<Option<(usize, A)>>,
}

/// Explore the actual system from one initial state. Equal keys must have
/// identical observable behavior, including the order of labeled successors.
/// Check one step at joins to catch accidental omissions from the key. This
/// check alone cannot establish equivalence for arbitrary future histories.
///
/// Panics on a key mismatch or if the state limit would truncate the graph.
pub fn explore<S, K, A>(
    initial: S,
    limit: usize,
    key: impl Fn(&S) -> K,
    steps: impl Fn(&S) -> Vec<(A, S)>,
) -> Graph<K, A>
where
    K: Clone + Debug + Eq + Hash,
    A: Copy + Debug + Eq,
{
    assert!(limit > 0, "empty state budget");
    let first = key(&initial);
    let mut index = HashMap::from([(first.clone(), 0)]);
    let mut graph = Graph {
        keys: vec![first],
        out: Vec::new(),
        parent: vec![None],
    };
    let mut states = vec![initial];
    let signature = |s: &S| {
        steps(s)
            .into_iter()
            .map(|(a, t)| (a, key(&t)))
            .collect::<Vec<_>>()
    };
    while graph.out.len() < states.len() {
        let i = graph.out.len();
        let mut edges = Vec::new();
        for (a, next) in steps(&states[i]) {
            let k = key(&next);
            let j = if let Some(&j) = index.get(&k) {
                assert_eq!(
                    signature(&states[j]),
                    signature(&next),
                    "inconsistent successors for {k:?} after {:?} and {:?} + {a:?}",
                    path(&graph.parent, j).1,
                    path(&graph.parent, i).1
                );
                j
            } else {
                assert!(
                    states.len() < limit,
                    "state limit {limit} exceeded after {:?} + {a:?}",
                    path(&graph.parent, i).1
                );
                let j = states.len();
                index.insert(k.clone(), j);
                graph.keys.push(k);
                graph.parent.push(Some((i, a)));
                states.push(next);
                j
            };
            edges.push((a, j));
        }
        graph.out.push(edges);
    }
    graph
}

fn path<A: Copy>(parent: &[Option<(usize, A)>], mut i: usize) -> (usize, Vec<A>) {
    let mut actions = vec![];
    while let Some((prev, a)) = parent[i] {
        actions.push(a);
        i = prev;
    }
    actions.reverse();
    (i, actions)
}

impl<K: Debug, A: Copy + Debug> Graph<K, A> {
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// All labeled transitions, including explicit self-loops.
    pub fn edges(&self) -> impl Iterator<Item = (&K, A, &K)> {
        self.out.iter().enumerate().flat_map(move |(i, edges)| {
            edges
                .iter()
                .map(move |&(a, j)| (&self.keys[i], a, &self.keys[j]))
        })
    }

    /// Assert an invariant at every reachable state, including the initial state.
    #[track_caller]
    pub fn assert_always(&self, name: &str, holds: impl Fn(&K) -> bool) {
        for (i, k) in self.keys.iter().enumerate() {
            assert!(
                holds(k),
                "{name} failed after {:?} at {k:?}",
                path(&self.parent, i).1
            );
        }
    }

    /// Every occurrence of `when` must be followed (possibly immediately) by
    /// `then`. Fail also when the premise is never reached. Each action group
    /// in `fair` has weak fairness: if continuously enabled, it must execute.
    /// Only state-changing transitions count for enablement and execution.
    /// A system can stutter forever when no fair group is enabled.
    #[track_caller]
    pub fn assert_leads_to(
        &self,
        name: &str,
        when: impl Fn(&K) -> bool,
        then: impl Fn(&K) -> bool,
        fair: &[fn(A) -> bool],
    ) {
        let triggers: Vec<_> = (0..self.len()).filter(|&i| when(&self.keys[i])).collect();
        assert!(!triggers.is_empty(), "{name}: unreachable premise");
        let avoid: Vec<_> = self.keys.iter().map(|s| !then(s)).collect();
        // A violation has a finite prefix through a trigger, followed by
        // an infinite fair walk avoiding the goal. Never cross the goal
        // on the way from the trigger to the recurrent component.
        let (reachable, parents) = self.search(&triggers, |i| avoid[i]);
        for component in components(&self.out, &reachable) {
            let Some(cycle) = self.fair_walk(&component, fair) else {
                continue;
            };
            let root = component[0];
            let (trigger, tail) = path(&parents, root);
            let prefix = path(&self.parent, trigger).1;
            panic!(
                "{name} failed: trigger after {prefix:?}, then {tail:?}, repeat {cycle:?} at {:?} (empty repeat means stutter)",
                self.keys[root]
            );
        }
    }

    fn search(
        &self,
        starts: &[usize],
        allowed: impl Fn(usize) -> bool,
    ) -> (Vec<bool>, Vec<Option<(usize, A)>>) {
        let mut queue = VecDeque::new();
        let mut reached = vec![false; self.len()];
        let mut parent = vec![None; self.len()];
        for &i in starts {
            if allowed(i) {
                queue.push_back(i);
                reached[i] = true;
            }
        }
        while let Some(i) = queue.pop_front() {
            for &(a, j) in &self.out[i] {
                if !reached[j] && allowed(j) {
                    reached[j] = true;
                    parent[j] = Some((i, a));
                    queue.push_back(j);
                }
            }
        }
        (reached, parent)
    }

    fn fair_walk(&self, component: &[usize], fair: &[fn(A) -> bool]) -> Option<Vec<A>> {
        // A group must either be disabled somewhere or have an internal
        // transition. Test enablement against the FULL graph, including exits.
        let mut marks = vec![];
        for group in fair {
            marks.push(component.iter().find_map(|&i| {
                let mut enabled = false;
                for &(a, j) in &self.out[i] {
                    if i != j && group(a) {
                        enabled = true;
                        if component.contains(&j) {
                            return Some((i, Some((a, j))));
                        }
                    }
                }
                (!enabled).then_some((i, None))
            })?);
        }
        // Strong connectivity lets us join the witnesses even when no
        // single simple cycle visits all of them. Return the actual walk.
        let start = component[0];
        let mut at = start;
        let mut walk = vec![];
        marks.push((start, None));
        for (i, edge) in marks {
            if at != i {
                let (_, parent) = self.search(&[at], |j| component.contains(&j));
                walk.extend(path(&parent, i).1);
                at = i;
            }
            if let Some((a, j)) = edge {
                walk.push(a);
                at = j;
            }
        }
        Some(walk)
    }
}

// Iterative Kosaraju on the subgraph reachable without visiting the goal.
fn components<A>(out: &[Vec<(A, usize)>], allowed: &[bool]) -> Vec<Vec<usize>> {
    let mut reverse = vec![Vec::new(); out.len()];
    let mut visited = vec![false; out.len()];
    let mut order = vec![];
    for start in 0..out.len() {
        if !allowed[start] || visited[start] {
            continue;
        }
        let mut stack = vec![(start, false)];
        while let Some((i, finish)) = stack.pop() {
            if finish {
                order.push(i);
                continue;
            }
            if visited[i] {
                continue;
            }
            visited[i] = true;
            stack.push((i, true));
            for &(_, j) in &out[i] {
                if allowed[j] {
                    reverse[j].push(i);
                    stack.push((j, false));
                }
            }
        }
    }
    let mut result = vec![];
    while let Some(root) = order.pop() {
        if !visited[root] {
            continue;
        }
        let mut group = vec![];
        let mut stack = vec![root];
        while let Some(i) = stack.pop() {
            if visited[i] {
                visited[i] = false;
                group.push(i);
                stack.extend(&reverse[i]);
            }
        }
        result.push(group);
    }
    result
}
