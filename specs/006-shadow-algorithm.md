# Spec 006: One control algorithm in shadow

- Branch: `m6/shadow-algorithm`
- Status: Done
- ADRs relied on: 0005, 0006, 0008, 0011, 0012

## Goal

A new release is trusted with control only after it has given the same answers as the old one
on live data (ADR 0011). This adds the first algorithm that works on live data, queue
protection by speed limits, and the comparator: the active node publishes each step it takes,
and every other node takes the same step and compares the results.

## Out of scope

- Commanding the road. The algorithm's limits are worked out and compared, and nothing is
  sent (A1).
- Detector drivers. The simulator has detectors; a real one is a plugin or a driver.
- The upgrade procedure that uses the result (M14). The gate it asks is here.
- Buffering telemetry in the cabinet while no site can be reached (M15).

## Assumptions

- A1. The first delivery target has no automatic control, and nobody has said which
  algorithms the customer wants on the road. So the algorithm only ever runs in shadow, at
  the active node too. The algorithm slot, its commands and its timeout exist since spec 003.
- A2. The algorithm is queue protection. Where traffic is slow, the signs upstream show a
  lower limit. The thresholds are in `SpeedRules`, with defaults that are provisional and need
  a traffic engineer.
- A3. A detector station reports one measurement per round. A round is 10 s of the field
  processor's wall clock, numbered from the epoch of that clock, so that all agree on which
  is which. Field processors send telemetry to both sites (ADR 0004).
- A4. A node closes a round 3 s after its end, by its own wall clock. What comes later is
  counted and dropped. A clock that is wrong by more than that makes rounds incomplete, not
  wrong.
- A5. Whole numbers only, so that x86 and ARM, and two compilers, agree to the last bit.
- A6. Two nodes may have received different measurements for one round. Comparing their own
  results would then show a difference that says nothing about the release. So the active node
  sends its state before the step, its inputs and its results, and the others redo that step.
  A mismatch can then only come from the code or its rules.
- A7. Every node also runs the algorithm on what it received itself, and that is the state it
  goes on with when it takes control. Nothing the active node computed is adopted, so a bad
  release cannot hand its state on.
- A8. A step is compared only if both nodes have the same road version. If not, it is counted
  as skipped. The rules are part of the release, not of the step: rules that differ are a
  mismatch, even while the traffic is free. For that each step carries a number for what the
  sender's algorithm does with a fixed course of traffic on a small road that does not exist
  (`control::behaviour`). The course goes through every speed and occupancy, so every
  threshold shows in it.
- A9. A mismatch raises an alarm at the node that finds it, for each corridor at the first
  mismatch and not again until a step has matched. The gate stays closed for as long as the
  node runs (ADR 0011: no override). After a restart, a release that acts differently is
  found again at its first step, because of the number in A8.
- A11. The gate asks for these since the node started, for the release that it would take over
  from: no mismatch; a number of steps compared in every corridor; as many steps for which
  the node measured the same and set the same limits by itself, in every corridor by itself
  (spec 043, A5); and no corridor where its own
  limits differ now, or where it alone has no measurements. Without the last two, a node with
  a wrong clock or without telemetry would pass, and its takeover would lift a limit. A new
  road version asks for all of it again. The gate is for going to a newer release. Going back
  never asks (ADR 0011, step 4).
- A12. ADR 0011 sends changes of the configuration through the same shadow step. For the road
  model that contradicts A8: nodes with different roads cannot be compared. Left to milestone
  M11, which brings versions of the road model.
- A13. The name of a release is a setting, by default the version of the crate.
- A15. Two faults of milestone M4 that longer simulation runs found are fixed here (seeds 1290
  and 2643). A report from before a restart of a field processor could replace a newer one if it
  came very late: reports now say when the field processor started. And a node concluded from a
  report that a plan was gone although the field processor could not save that, so that a
  restart brought the plan back: reports now say so. Both are new fields in `StateReport`. A
  start that is earlier by the clock is believed after 60 s of silence, in case the clock was lost.
- A14. A clock set back by up to 4 rounds makes the algorithm wait, not start over.
- A10. The step also goes to the peer at the active site. It costs nothing and finds a node
  with a bad build.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-13 | The algorithm's limits keep to the maximum step between signs |
| INV-21 | Measurements come from field processors only |
| INV-29 | A node of the previous release ignores the new messages |
| INV-30 | The algorithm is a pure function, replayed and compared |

## Acceptance criteria

- [x] AC1 (INV-30): the same sequence of rounds gives byte-identical states and limits.
  Test: `control inv_30_same_rounds_same_bytes`, `control inv_30_golden_queue`.
- [x] AC2 (INV-13): whatever the measurements, limits on consecutive signs never drop by more
  than the corridor's maximum step.
  Test: `control inv_13_limits_never_drop_by_more_than_the_step`.
- [x] AC3: a limit is set after 2 slow rounds and lifted after 3 fast ones, and lost
  measurements neither set nor lift one at once.
  Test: `control a_queue_takes_two_slow_rounds_and_ends_after_three_fast_ones`,
  `control a_lost_measurement_changes_nothing_at_once`.
- [x] AC4 (INV-30): in every simulation run, with lost, late and repeated telemetry and
  takeovers, no node finds a mismatch, and steps are compared.
  Test: the INV-30 rule of the checker in every run, `sim catches_a_shadow_mismatch`,
  `sim inv_30_a_takeover_changes_no_limit`.
- [x] AC5 (ADR 0011): a standby whose release has other rules finds the mismatch at its first
  step, without a queue, raises an alarm and does not pass the gate. The other site's nodes are
  not affected. A standby that would change a limit if it took over does not pass either.
  Test: `sim inv_30_a_standby_with_another_answer_is_found_and_kept_out`,
  `core inv_30_another_release_closes_the_gate_for_good`,
  `core every_kind_of_difference_is_a_mismatch`,
  `core a_node_that_would_change_the_limits_may_not_take_over`,
  `control inv_30_the_behaviour_is_that_of_the_last_release`.
- [x] AC6 (INV-32, A1): no algorithm command reaches the road because of a measurement.
  Test: `sim inv_30_32_every_node_sees_the_queue_and_commands_nothing`.
- [x] AC7 (INV-29): the mixed release suite passes with the new messages.
  Test: the `-mixed` scenarios.
- [x] AC8: on real links, telemetry reaches all nodes and steps are compared
  (`just integration`).
  Test: `integration inv_30_shadow_steps_are_compared`.

## Plan

1. `proto`: telemetry and shadow step. `control`: the algorithm (AC1, AC2, AC3).
2. `fp-agent`, `gateway`: telemetry to both sites.
3. `core`: rounds, own run, comparator, gate.
4. `sim`: detectors, a traffic model, other rules on one node, checkers (AC4 to AC7).
5. `node`, `integration`: the same on real links (AC8).

## Handoff

- **Merged** into `main` with pull request 7, as 4d91657.
- **Done:** all plan steps. `just check` and `just integration` pass.
- **Reviewed** by a fresh agent. What it found is fixed; most of it was about a gate that opened
  too easily (A8, A9, A11, A14).
- **Next:** decide A1 and A2, and how a deliberate change of the algorithm can go live, which the gate never lets through.
- **Failing:** nothing.
- **Blocked:** nothing.
