# Spec 006: One control algorithm in shadow

- Branch: `m6/shadow-algorithm`
- Status: In progress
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
  mismatch.
- A9. A mismatch raises an alarm at the node that finds it, at the first mismatch and not
  again until a step has matched. The gate stays closed for as long as the node runs: it asks
  for a number of steps compared and no mismatch since the start (ADR 0011: no override).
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
- [x] AC5 (ADR 0011): a standby whose release has other rules finds the mismatch within 35 s of
  a queue, raises an alarm and does not pass the gate. The other site's nodes are not
  affected.
  Test: `sim inv_30_a_standby_with_another_answer_is_found_and_kept_out`.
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

- **Done:** all plan steps. `just check` and `just integration` pass.
- **Next:** review by a fresh agent, then milestone M7, spec 007.
- **Failing:** nothing.
- **Blocked:** nothing.
