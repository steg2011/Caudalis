# Spec 030: The South Eastern Freeway as reference corridor

- Branch: data/sef-corridor, then sim/sef-corridor and lab/sef-corridor
- Status: Done
- ADRs relied on: 0017 (the corridor and its sources), 0007 (plans), 0011 (versions of the road)

The number leaves room for the specs of the session that implements ADRs 0013 to 0016.

## Goal

A road version made from what the South Australian Government publishes about the South Eastern Freeway: the
centreline and running distance, the variable speed and lane-use signs, the Bluetooth sites and the static
signs. The simulator and the lab run on it, and golden files say what is proposed for incidents on it.

## Out of scope

- Control of the real freeway. Nothing here is connected to anything, and cabinets, lanes and message signs are
  assumptions.
- Ramps, and changes to the road model in `crates/control`. `specs/031-road-model.md` made them later, and replaces A3,
  A6, A11 and A12 below.

## The data

`data/sef/NOTICE.md` has source, licence, date and how each dataset was cut. `data/sef/fetch.py` downloads and cuts,
`data/sef/build.py` makes the road from the cuts and needs no network. Both need only Python 3.

## Assumptions

- **A1** Distances are the published running distance of road 04500, which begins at Glen Osmond. A sign is put on
  the nearest point of its carriageway, and the distance is interpolated along the section's geometry. The Bluetooth
  sites are in WGS 84 and the rest in GDA2020, which is ignored: it makes 2 m at most.
- **A2** Two corridors: `sef-outbound`, away from Adelaide, where the position is the running distance in metres,
  and `sef-inbound`, where it is 73,740 less the running distance, because traffic must move towards higher
  positions. 73.74 km is where the freeway ends.
- **A3** `sef-outbound-approach` is a corridor of its own for VSS 053 and 054, which stand in the 60 km/h zone
  before the freeway. In `sef-outbound` a plan could show 80 there.
- **A4** (Replaced by 035: each sign is a device of its own.) Variable speed signs stand in pairs, one on the left and one in the median. A pair is one device, named
  after both, for example `VSS-055-056`: two signs side by side must never show different limits, and the road
  model has one speed sign for each place. The pairs are written out in `build.py`. The left sign gives the place.
- **A5** A site of lane-use signs has one sign over each lane: `LUMS-072-1` is lane 1 of site 072. The dataset gives
  the number of signs for a few sites only. Where it gives none, there are 3. Where it gives 2, they are lanes 2
  and 3, because there a ramp becomes or takes lane 1.
- **A6** The normal limit of a corridor is the lowest that is published where its speed signs stand, except that of
  VSS 195 and 196: 100 outbound and 90 inbound. So no plan shows more than the published limit, which a test
  checks for incidents everywhere. VSS 195 stands 11 m inside the zone of 80.
- **A7** The largest step is 20 km/h, the default of INV-13. Every carriageway has 3 lanes. Spec 036 (A3, A4) replaces this, and what A5
  says about sites of two signs: lanes differ by place.
- **A8** Message signs are synthetic: one in each direction at every odd kilometre of running distance from 1 to 13,
  named `SYNTH-VMS-OUT-01` and so on. This puts none in the Heysen Tunnels.
- **A9** A Bluetooth site sees both carriageways, and the road model has a station on one corridor. So each site is
  two stations, `BT-4054-OUT` and `BT-4054-IN`. A real site measures travel time, not counts and occupancy.
- **A10** Cabinets are made up: `fp1` has everything outbound, `fp2` the descent inbound, `fp3` what is inbound east
  of Crafers.
- **A11** Ramp signs (VSS 170, LUMS 070 and 177) are not on the road. `places.csv` lists them with the reason.
- **A12** Static signs are in `static-signs.csv` with their places, because the road model has nothing for them.

- **A13** Traffic in the simulator is that of a busy hour: a tenth of the published volume of a day, half of it in each
  direction, at 85 km/h in 3 lanes. The published volumes are of both directions together.
- **A14** The invented roads of the simulator stay for the tests that count on their shape, and for most of the random
  runs, which cost ten times as much on the freeway. `just sim` runs a tenth of its seeds on the freeway, and
  `just check` twelve. `just sim-replay SEED sef` repeats one.
- **A15** The simulator depends on `caudalis-noded` to read the road, so that both read it the same way.

- **A16** The lab starts without the signs of `fp3`, and gets them with version 2 of its road. The sample driver drives
  all signs. In the lab a sign's default is the normal limit of its corridor, or the published one if that is lower.
  `deploy/config/road.conf` stays the small invented example that explains the format.

## What the road model cannot say

The owner asked for 1, 2 and 4 on 25 December 2026: `specs/031-road-model.md`. 3 is still open.

1. **One normal limit for a corridor.** Inbound the published limits are 110, 100, 90 and 80. A taper that ends at
   the normal limit of 90 leaves signs further up at 90 as well, where 110 is published.
2. **No largest distance.** An incident at 40 km outbound sets the last signs before it, which are 30 km away.
3. **No smallest distance between an arrow and a closed lane.** In the Heysen Tunnels the sites are about 60 m apart, so
   the arrow is 60 m before the closed lane.
4. **No ramps**, and no static signs.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-12, INV-19 | A plan on the corridor in simulation |
| INV-13 | Tapers over the real distances between signs |
| INV-17 | Golden files for incidents on the corridor |

## Acceptance criteria

- [x] AC1: Every published site in the cuts is on the road or is left out with a reason, and nothing else on the
  road looks like a published one. Test: `every_published_sign_is_on_the_road`.
- [x] AC2: The committed road is what `build.py` makes of the cuts. Test: `scripts/test-roads.sh`.
- [x] AC3 (INV-17): Golden plans for incidents on both carriageways. Test: `inv_17_golden_sef_*`.
- [x] AC4 (INV-13): Wherever an incident is, no plan shows more than the published limit, and neighbouring signs differ
  by 20 km/h at most. Test: `inv_13_no_plan_shows_more_than_the_published_limit`.
- [x] AC5 (INV-12, INV-19): The simulator runs its random workload on the corridor, and a plan there comes and goes.
  Tests: `random_runs_on_the_corridor_break_no_rule`, `inv_12_19_a_plan_on_the_descent_comes_and_goes`.
- [x] AC6 (INV-10, INV-15, INV-18, INV-26, INV-28, INV-30): The lab runs on the corridor, and `just lab-test` passes.

## Plan

1. Cuts, notice, road version and golden plans.
2. The simulator.
3. The lab.

## Handoff

- **Done:** step 1: `data/sef/` has the cuts, the notice, the road and the golden plans. Step 2: `crates/sim/src/sef.rs`
  makes a world of it, and `just sim` runs it. Step 3: the lab runs on it.
- **Next:** nothing here. `specs/031-road-model.md` goes on with the road model.
- **Failing:** nothing.
- **Measured:** 1,000 random seeds on the freeway, and 200 on mixed releases, on 2026-12-25, broke no rule.
- **Blocked:** nothing. Another session changes the simulator and the planner at the same time (ADRs 0013 to 0016). When a
  golden plan changes after a merge of theirs, read the difference before rewriting it.
