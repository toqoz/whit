# Verifying state machines

Read this before adding or changing a state machine or one of its models.
It covers how to choose a check and how to state what it checks.
[Development](DEVELOPMENT.md#check-sync-scheduling) lists the current models,
their bounds and the commands. The [Whit Machine guide](machine/README.md#modeling-a-policy)
covers keys, budgets and fairness.

## Write properties from the contract

The package README is the contract. It says, for example, when an outage
backoff ends. Take each expected result from there, not from the code under
test. A reference model that copies the implementation agrees with it in
every state, including the wrong ones.

If the README does not answer the question, decide the behavior first and
write it there in the same change. If the README and the code disagree,
treat it as a bug until someone decides otherwise. Do not adjust the
reference model to make the test pass.

## Look for questions the bounds hide

Every model limits something, such as the number of writes, threads or
failures. A property that holds after the budget runs out says nothing about
input that never stops. For each limit, ask what could go wrong without it.

A finite model can often still check the answer. Replace "the list settles
once writes stop" with a property of each step, such as "every successful
read of the head is shown". Exploring more states does not help when the
question itself is missing.

## Choose a check

| Check | Use it for | Runs in CI |
| --- | --- | --- |
| [Whit Machine](machine/README.md) | Decisions a single thread can replay. It explores the real Rust code, so prefer it when it fits. | Yes. Wider configurations are `#[ignore]` and run by hand. |
| [Shuttle](sync/src/worker/shuttle_tests.rs) | Locks, condition variables, channels and the order in which threads run. | Yes, for changes to the Sync worker |
| [TLA+](sync/model/Resume.tla) | A second description, independent of the Rust code, of a small instance. `check.py` compares its graph with the Driver's. | No. Run it when changing the scheduling rules. |
| [Mutations](sync/model/mutations.py) | Whether a model notices a fault. Add one for each new property. | Yes, for changes to the modeled code |
| Lean | An occasional audit, described below. | No |

When threads share a decision, move the decision into a function that Whit
Machine can explore, and leave only the waiting and waking to Shuttle.

## Audit with Lean at design milestones

Lean has no limit on edits, threads or time, and a proof forces every
assumption to be written down. Use it when a design is new or its rules
change, to find properties nobody has stated. It is not a permanent check.
The proofs cover a model copied from Rust by hand, which drifts as the code
changes.

1. State the properties from the README and try to prove them.
2. Reproduce each failed proof against the real Rust code.
3. Move the property into a Whit Machine model or a Shuttle test, with a
   mutation where possible, so that CI keeps checking it.
4. Record the audited commit and the results here. Do not commit the proofs.

## Audits

### 2026-12-22, commit b68283d

Lean 4.35.0, on hand-written models. Three problems were found and
reproduced in Rust.

| Problem | Why the existing checks missed it | Fix |
| --- | --- | --- |
| A `ForwardPager` never updates while each read is overtaken by a write. | The model limits edits and only checked that the list settles after they stop. | [#92](https://github.com/toqoz/whit/pull/92) |
| An interrupted refresh clears the outage backoff. | The reference model copied the implementation instead of the README. | [#91](https://github.com/toqoz/whit/pull/91) |
| The query scheduler leaves a read asleep beside a free slot. | The scheduler had no model. | [#90](https://github.com/toqoz/whit/pull/90) |

The first needed a question without limits. The second needed the contract.
The third needed only a model, and Whit Machine could have found it.

No problem was found in these properties:

- **Driver:** a wait always names a future time. A Driver with nothing to
  start is running a job, waiting for credentials or has no work. A failed
  push or sync is retried, and a report for another job changes nothing.
- **Autosave:** typing cannot postpone a write past `max_wait`, and a late
  result does not settle a newer edit.
- **Pager windows:** a correct read is accepted, and a shift keeps the visible
  rows.
- **Runner and command lanes:** one owner at a time, and no request is lost.
- **Outbox:** an edit is confirmed or still queued.
