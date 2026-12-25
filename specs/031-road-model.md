# Spec 031: Limits by place, a largest distance, ramps and static signs

- Branch: control/road-model-ramps-limits
- Status: In progress
- ADRs relied on: 0007 (plans), 0011 (versions of the road), 0012 (pure functions), 0017 (the corridor)

## Goal

The road model can say what spec 030 found that it could not: the published limit at each place of a carriageway, how
far from an incident a speed sign may be to respond to it, ramps, and static signs. The South Eastern Freeway uses all
four, from public data. The owner asked for this on 25 December 2026.

## Out of scope

- What a plan does with lane-use signs on a ramp, and what an incident on an exit ramp does to the carriageway.
- Queue protection across a join: it works on one corridor at a time (spec 006).
- Any change to `crates/proto`, and so to what the API shows.
- `docs/invariants.md`. INV-13 is kept as it is written.

## Assumptions

- **A1** The normal limit of a sign is the limit of its place. `corridor` gives the limit at the start, and each
  `limit` line the one from there on. It is also the sign's default display.
- **A2** A road whose normal limits drop by more than the largest step between two consecutive speed signs is refused
  when it is read, because it would break INV-13 before anything has happened.
- **A3** A plan leaves a sign alone whose normal limit is no higher than the limit planned for it, and all signs before
  that one. So nothing ever shows more than the normal limit of its place.
- **A4** The largest distance decides whether the speed signs respond at all: the nearest one that works must be within
  it. Once one responds, the limit rises by one step per sign until it is normal, and those signs may be further away.
  Stopping at the distance instead would leave a sign at 110 before one at 40, against INV-13.
- **A5** Without a `max-distance` line there is no largest distance, as before. 5 km for the freeway is PROVISIONAL.
- **A6** The largest distance is for speed signs only, as the owner asked. Lane-use and message signs have none.
- **A7** Queue protection keeps to the same distance, from the detector to the nearest sign before it.
- **A8** A ramp is a corridor of its own, which has its own lanes, limits and signs. A `joins` line says how long it is
  and where its traffic enters another corridor. A plan for an incident after that place goes on up the ramp: the speed
  and message signs there are treated as if they stood on the carriageway. Lane-use signs of a ramp are not touched,
  because lane 1 of a ramp is not lane 1 of the carriageway.
- **A9** An exit ramp is a corridor without a `joins` line. An incident on it sets the signs on it.
- **A10** Static signs are part of the road, for people to see. No calculation uses them.
- **A11** A release before this one cannot read a road file with the new lines, and refuses it. So such a version of the
  road is added only when both sites run this release. A road without them has the same digest as before.
- **A12** Of the static signs, a plate of 60 within 5 m of a sign "60 All Trucks and Buses" is part of that sign, and no
  limit for everybody. Plates without a published number are not on the road. `data/sef/NOTICE.md` lists where the plates
  and the published limits disagree.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-13 | Tapers where the normal limit differs from place to place, and where a ramp joins |
| INV-17, INV-30 | New inputs to the planner and to queue protection |

## Acceptance criteria

- [x] AC1 (INV-13): With any limits by place, any ramps and any signs out of use, any number of plans together never
  drop the limit by more than one step, unless the normal limits there do and the second sign shows its own, and no
  sign shows more than its normal limit. Test: `inv_13_no_drop_on_a_road_with_zones_and_ramps`.
- [x] AC2: No speed sign responds if the nearest that works is too far away, and a taper that has begun is finished.
  Test: `the_nearest_speed_sign_has_to_be_near_enough`.
- [x] AC3: An incident after a join sets the signs of the ramp, and one before it does not. Test:
  `a_plan_goes_on_up_a_ramp`.
- [x] AC4 (INV-13): Queue protection keeps to the normal limit of each place and to the largest distance. Tests:
  `inv_13_limits_never_drop_by_more_than_the_step`, `a_queue_far_from_any_sign_sets_none`.
- [x] AC5 (INV-17, INV-30): Two replays on such a road are identical. Test: `inv_17_30_two_replays_on_a_road_with_ramps`.
- [x] AC6: A road file says all of it, and mistakes in it are refused with their line. Test: `mistakes_are_refused`.
- [x] AC7: A road without anything new has the digest and the behaviour of the release before. Tests:
  `the_digest_tells_corridors_apart`, `inv_30_the_behaviour_is_that_of_the_last_release`.
- [x] AC8: The freeway has the published limits, the ramps that have signs and the static signs whose text is published,
  and no plan on it shows more than the published limit. Tests: `crates/noded/tests/sef.rs`.
- [x] AC9: The simulator checks INV-13 across joins, and its random runs on the freeway break no rule. Tests:
  `catches_a_step_that_is_too_steep`, `random_runs_on_the_corridor_break_no_rule`.

## Plan

1. The model, the planner, queue protection, the road file and the checks of the simulator.
2. The freeway, its golden plans and the lab.

## Handoff

- **Done:** both steps. The freeway has 5 corridors, three of them ramps, and 91 static signs.
- **Measured** on 2026-12-25: 3,000 random seeds, 8,280 runs, broke no rule. `just integration` and `just lab-test` pass.
- **Next:** see "For people to decide".
- **Failing:** nothing.
- **Blocked:** nothing.
- **For people to decide:** the largest distance of 5 km (A5), whether lane-use and message signs need one (A6), and what a
  plan does with the lane-use signs of a ramp (A8).
- **Known limits:**
  - Queue protection works on one corridor at a time, so a queue after a join does not lower the limit on the ramp.
  - The number by which releases compare queue protection (`behaviour`) is made on a road without zones and without a
    largest distance. A later release that treats those two differently needs a second number, as its comment says.
  - The ramps without variable or lane-use signs are not on the road: there is nothing on them to set.
- **For whoever merges ADRs 0013 to 0015:** `docs/handover.md` says how to resolve the conflict in `propose`.
