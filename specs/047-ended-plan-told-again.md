# Spec 047: A sign that missed the end of a plan is told again

- Branch: `core/ended-plan-told-again`
- Status: Done
- ADRs relied on: 0005 (the field processor is the source of truth), 0008 (the event log)

## Goal

The owner found on 28 December 2026 that a sign on a serial line stayed in a plan for good. Its field processor was off when the
plan was ended. The order to drop the plan is sent once and is valid for 10 s, so it was lost. When the field processor was back, it showed
what it had been told last, as it must (INV-15), and nobody could end the plan any more, because the list of plans did not have it.

The alarm `plan_left` and its runbook already said that such a sign is told again. Now it is.

Signs on the network did not have this fault if another field processor took them: what they are to show leaves out plans that have ended (ADR 0022).

## Out of scope

- An override that is released while the field processor is off. It is on the sign when that is back, the event log takes it over from there,
  and the alarm `override_differs` says so (ADR 0005). An operator can release it again.
- A plan that is confirmed while a sign is out of reach. It is not told later: the plan was worked out without it, or the alarm
  `plan_incomplete` names it.

## Assumptions

- A1. A sign is told again only if the event log says that the plan has ended. A plan that the log does not know is taken from the road
  into the log, as before (ADR 0005).
- A2. Not before the first order has run out and the sign has been heard after that. So nothing is sent twice in the usual case.
- A3. Every 5 s until the sign reports that it has dropped the plan, and every 60 s if it refuses. That is as for blank signs (spec 019).
- A4. INV-32 is kept: an operator has ended the plan, and the order can only take something off the road. The checker of the simulator allows
  just that: from a node that knows of the end, for a plan that an operator ended, and only to drop it.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-10, INV-12 | Without the claim the sign shows what the other claims and slots say |
| INV-15 | As before: after a restart a sign shows what it did, until it is told |
| INV-32 | See A4 |

## Acceptance criteria

- [x] **AC1** (INV-10, INV-12) A plan is ended while a field processor is off, or out of reach. When it is back, its signs drop the plan by themselves, also if
  another node has taken control. Each is told once, and no other sign is told anything.
- [x] **AC2** (INV-32) The simulator still finds a plan command that no operator asked for.
- [x] **AC3** In the demonstration `SYNTH-VMS-OUT-01`, which is on a serial line, is free again when `fp1` is back.

## Test plan

| Criterion | Test |
|---|---|
| AC1 | `inv_10_12_a_cabinet_that_missed_the_end_of_a_plan_is_told_again` in `crates/sim/tests/plans.rs` |
| AC2 | `catches_plan_commands_that_nobody_confirmed` in `crates/sim/tests/checkers.rs` |
| AC3 | Tried by hand, with the field processor off for 20 s and for 80 s |

## Handoff

- **Done:** everything above. The change is in `needed` in `crates/core/src/site/blank.rs`.
- **Next:** nothing.
- **Failing or blocked:** nothing.
