# Whit Machine

A test-only checker for small, deterministic policies. Run the production
transition code with simulated inputs and record every reachable state and
labeled transition. This crate has no dependencies.

```rust
use whit_machine::explore;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action { Request, Finish }

let graph = explore(false, 2, |&pending| pending, |&pending| {
    if pending {
        vec![(Action::Request, true), (Action::Finish, false)]
    } else {
        vec![(Action::Request, true)]
    }
});
graph.assert_leads_to("finish each request", |&p| p, |&p| !p,
                      &[|a| a == Action::Finish]);
```

## Modeling a policy

- Supply one initial state, a hard state limit, a key and a deterministic
  list of (action, successor) pairs. The limit fails the test rather than
  leaving a partial graph. Keep callbacks pure. Return independent states.
- Include every distinction that affects future behavior in the key. At a
  join the checker compares the ordered action and successor-key pairs one
  step ahead. A difference that appears only later can still go unnoticed.
  Cross-check a small instance with unmerged traces or an independent model.
- Track obligations from inputs. For example, record a request when it
  arrives. Looking only at a queue flag would miss a failure to set it.
  Include observable outputs in checks even when they leave state unchanged.
- Bound time using the behavior under test. The [sync model](../sync/src/driver/model.rs)
  uses a countdown and a clock bit. Two consecutive failures already
  reach the chosen delay cap. Its keys omit absolute times and job IDs
  because it completes only the current job.

## Reading a failure

`assert_always` checks every key, including the initial one. It reports
a shortest action sequence to a violation. `assert_leads_to` checks every
occurrence of the premise and also fails if it is never reached. It prints
the path to a trigger, a path avoiding the goal, and actions to repeat
forever. An empty repeat means the system can stay there indefinitely.

Staying in a state is always possible unless weak fairness rules it out.
For each fair group, if some state-changing action in that group is
continuously enabled, a state-changing action in the group must occur.
A group can alternate between different enabled actions. Fairness of the
group makes no guarantee about any individual action. An action that is
only intermittently enabled can be skipped forever.

The checker searches strongly connected components reachable from a trigger
without passing through the goal. For each fair group a component must have
either a state that disables the group or an internal step in that group.
A closed walk can then visit all those witnesses. No general temporal logic
parser, strong fairness or reasoning about unbounded systems is included.
