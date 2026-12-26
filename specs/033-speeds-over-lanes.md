# Spec 033: Speeds over lanes

- Branch: control/lane-signs-show-speeds
- Status: In progress
- ADRs relied on: 0006 (claims), 0007 (plans), 0018 (a lane-use sign shows a speed, an arrow or a cross)

## Goal

A lane-use sign is a variable speed sign over one lane. With the left lane of three blocked, traffic sees, from the incident
backwards:

| Gantry | Left | Middle | Right |
|---|---|---|---|
| Nearest to the incident | cross | 40 | 40 |
| The one before | merge right | 60 | 60 |
| The one before that | 80 | 80 | 80 |

and so on until the limit is back to normal. The owner explained it so on 26 December 2026.

## Out of scope

- Queue protection on lane-use signs. It runs in shadow only and uses speed signs, as before.
- A least distance between two steps. See the assumptions.

## Assumptions

- **A1** A gantry with a speed sign, lane-use signs or both is one step of the taper. All its signs that show a speed show the
  same, also if an earlier plan passed one of them over. Where a lane has no sign over it, its traffic reads those beside
  it.
- **A2** A blocked lane is closed at the nearest sign over it that works, and has the arrow at the one before that, as spec 003 has
  it. The other lanes of those gantries show the limit.
- **A3** From the first cross that traffic meets, up to the incident, the limit is that of the incident. It begins to rise at the
  gantry before that cross.
- **A4** If a sign that should show the limit, an arrow or a cross does not work, the others show what they should, but the
  limit does not rise there: the next gantry has the same again. So traffic in that lane meets no step that is too large either.
- **A5** A gantry on which no lane is left to show a speed, because all are closed, is no step. Nor is one where a lane has no sign
  of its own, and the arrows and crosses of all plans together leave it no limit to read. A plan that hides a limit in this
  way sees to it that the signs before are low enough for the other plans too.
- **A6** INV-13 holds for each lane by itself, along the speed signs and the signs over that lane. A cross or an arrow
  begins anew, because the lane is to be empty behind it.
- **A7** Usually a lane-use sign shows the normal limit of its place, as the owner decided. The configuration of a field processor takes
  a number for it. `open`, the green arrow, still exists for an installation that wants it.
- **A8** The largest distance (spec 032, A1) is as before. A sign that is too far away for its arrow or cross shows the limit, if
  the slow-down reaches as far. A sign further away than that is set only if the plan hides a limit that another plan counts on (A5).
- **A9** PROVISIONAL: every gantry is a step, however near the next one is. Towards Adelaide in the Heysen Tunnels the
  gantries stand about 70 to 90 m apart. For an accident at 69,700 m, 80 is at 69,515 m, 60 at 69,588 m and 40 at
  69,656 m: from 90 to 40 in 141 m, which a car at 90 km/h drives in under 6 seconds. A least distance is for a
  traffic engineer to decide.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-10, INV-12 | A speed on a lane-use sign goes through the same slots |
| INV-11 | The order of ADR 0018 |
| INV-13 | Holds for each lane |
| INV-17, INV-30 | The planner stays a pure function |
| INV-18, INV-20 | As before |

## Acceptance criteria

- [x] AC1: The table above, for each lane, two lanes and all lanes. Tests in `crates/control/tests/lanes.rs`.
- [x] AC2 (INV-13): On any road with speed signs and lane-use signs, limits by place, broken signs and several plans, no lane has a
  drop of more than one step that the road did not have before. Property test in the same file.
- [x] AC3 (INV-11, INV-12): Closed beats an arrow, an arrow beats a speed, the lowest speed wins, and any of them beats open, in
  whatever order the claims come. Property tests in `crates/fp-agent/tests/slots.rs`.
- [x] AC4 (INV-04 to INV-07): A lane-use sign takes a speed, and a speed sign still takes no lane state. Test in
  `crates/fp-agent/tests/acceptance.rs`.
- [x] AC5: The simulator checks INV-13 for each lane at the end of every run.
- [x] AC6: The signs of the freeway show the normal limits over the lanes, and its golden plans have speeds beside the crosses.
- [x] AC7: The interface shows it.

## Handoff

- **Done:** the roadside program, the planner, the simulator, the freeway, the lab and the interface.
- **Found on the way:** without ADR 0018 the order was wrong, not just missing: a 40 from one plan would have hidden the
  cross of another. `inv_11_12_a_speed_never_opens_a_closed_lane` fails on the earlier code.
- **Fixed later:** two plans that together leave a lane without a sign no limit to read (A5). No gantry of the freeway lacks the sign of
  a lane, so its plans are the same.
- **Before an upgrade:** field processors first. One of an earlier release refuses a speed over a lane, and the plan is
  then partly applied. A configuration with `lane open` still works, and shows a green arrow when nothing happens.
- **For people to decide:** A3 and A9 (`docs/review-queue.md`).
