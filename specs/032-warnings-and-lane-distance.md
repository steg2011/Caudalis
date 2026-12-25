# Spec 032: Warnings that an operator can override, and a largest distance for lane-use signs

- Branch: control/warnings-and-ramps
- Status: In progress
- ADRs relied on: 0002 (an operator confirms), 0006 (claims), 0007 (plans), 0012 (pure functions)

## Goal

An operator says where something has happened and which lanes are blocked. The proposal closes those lanes, starts at
40 km/h and rises by 20 km/h per sign, on the ramps too. Where the road has not enough signs for that, the proposal says
so, and the operator can go on all the same, with a reason. The owner asked for this on 25 December 2026.

## Out of scope

- Queue protection across a join. It runs in shadow only and reaches no sign (spec 006, A1).
- Lane-use signs on a ramp (spec 031, A8).
- Any change to an existing message in `crates/proto`. What is new travels in messages of its own.

## Assumptions

- **A1** The largest distance of a corridor holds for lane-use signs as well: neither the closed lane nor the arrow before
  it is shown further from the incident. This replaces spec 031, A6. Message signs still have no largest distance.
- **A2** If any lane is blocked, the limit at the incident is 40 km/h at most, whatever the kind of incident. If none is, it is
  that of the table of responses.
- **A3** A proposal has warnings, which are not conflicts (INV-20): a conflict is a contradiction between signs, and a warning
  is something that the road has no sign for. There are five:
  - `no_speed_sign`: no speed sign that works is near enough, and the normal limit is higher than the one at the incident.
  - `steep_drop`: the signs run out before the limit is back to normal, so traffic meets the first one with a drop of more than
    the largest step.
  - `fast_ramp`: a ramp without a speed sign that works joins at more than the limit of the signs on the carriageway there.
  - `lane_not_closed`: no lane-use sign that works over a blocked lane is near enough.
  - `no_merge_arrow`: a lane is closed and no sign before it tells traffic to leave it. Not if all lanes are blocked, because
    then there is no lane to go to.
- **A4** A proposal with warnings is confirmed only with an override that gives a reason. The override covers the warnings of
  that proposal and nothing else. Conflicts still have to be accepted by themselves.
- **A5** An override raises an alarm with the plan, the operator, the reason and the warnings. So everybody on duty sees it, and
  it is in the audit log (spec 012).
- **A6** The planner says how it came to each value (`Working`), so that a person can check it. It includes the signs that it
  passed over: those out of use, too far away, or whose own limit is low enough.
- **A7** All ramps onto the freeway from Adelaide as far out as Bridgewater are on the road, also those without signs, because
  they are what `fast_ramp` is about. One that joins further from an incident than the largest distance is left out of it.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-13 | The taper itself is as before. Where it ends early is a warning |
| INV-17, INV-30 | Warnings and working are part of the output of the planner |
| INV-18 | What is confirmed with an override is what was proposed |
| INV-20 | Conflicts and warnings are accepted apart from each other |
| INV-32 | Nothing is sent before an operator confirms |

## Acceptance criteria

- [x] AC1: A lane-use sign beyond the largest distance is not used, and a message sign is. Test:
  `lane_signs_keep_to_the_largest_distance`.
- [x] AC2: With a lane blocked, the nearest speed sign has 40 for every kind of incident. Test: `a_blocked_lane_means_40`.
- [x] AC3 (INV-13): On any road with zones, ramps and broken signs, traffic on every way to the incident meets no drop of more
  than one step, or there is a warning about that way. Property test: `inv_13_a_steep_drop_is_never_without_a_warning`.
- [x] AC4: Each warning is given when it should be and not otherwise. Test: `each_warning_has_its_cause`.
- [x] AC5 (INV-18, INV-32): A proposal with warnings is refused without an override, and with one it is sent as proposed, with
  an alarm. Test: `inv_18_warnings_need_an_override_with_a_reason` in `crates/api/tests/api.rs`.
- [x] AC6 (INV-17, INV-30): Two replays give the same warnings and working. Test:
  `inv_17_30_two_replays_on_a_road_with_ramps`.
- [x] AC7: The golden plans of the freeway show the warnings. Tests: `crates/noded/tests/sef.rs`.

## Plan

1. `control`: distance for lanes, 40 with a blocked lane, warnings, working.
2. `core`: confirming with an override, and its alarm.
3. `proto`, `api`: new messages and routes for the working and the override.
4. The freeway: the ramps without signs, and new golden plans.

## Handoff

- **Done:** all four steps.
- **Measured** on 2026-12-25: 3,000 random seeds, 8,280 runs, broke no rule.
- **Next:** the operator interface (spec 028) shows it.
- **Failing:** nothing.
- **Blocked:** nothing.
- **For people to decide:** whether a ramp without a speed sign deserves a warning each time (`docs/review-queue.md`).
