# Spec 035: Speed signs on their own

- Branch: data/standalone-speed-signs
- Status: In progress
- ADRs relied on: 0013 (blank when unknown), 0017 (reference corridor), 0018 (what a place shows)

## Goal

Every variable speed sign is a device of its own. On the freeway they mostly stand in twos, one on the left and one in the median,
and spec 030 (A4) had made one device of each two, such as `VSS-195-196`. The owner tried an incident on 26 December 2026 and said
that this is wrong. Each sign is now commanded, watched, overridden, failed and drawn by itself.

## Out of scope

- Lane-use signs. Dataset 2594 publishes them as sites of LUMS, and one of those still has a sign over each lane (030 A5).

## Assumptions

- **A1** This replaces 030 A4. The published number is the name of the device: `VSS-195` and `VSS-196`. No name of the old kind stays.
- **A2** (Replaced by spec 036, A5 to A7.) Two that stand side by side are at one place on the road, that of the left one, though they are up to 73 m apart in the
  dataset (VSS 193 and 194, the next being 50 m). So a plan gives them the same limit, and they are one step of the taper
  together, not two. As with lane-use signs (033 A1), a place where one of them does not work is no step.
- **A3** `gantry` in `road.conf` takes `speed ID` more than once, from left to right as traffic sees them. A release before this
  one refuses such a road, so every node is upgraded before it is published. The digest of any other road is as it was.
- **A4** `GET /v1/road` has an entry for each of them with the same position. No message changes.
- **A5** An operator may set the two to different limits. The interface then says what the one beside it shows, and
  does not refuse it.
- **A6** Queue protection gives all speed signs of a place the same limit too.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-13 | Signs at one place are one step |
| INV-17, INV-30 | The planner and queue protection stay pure functions |
| INV-20 | One that does not work is skipped, and the one beside it is still used |

## Acceptance criteria

- [x] AC1: A plan gives both signs of a place the same limit, and the next place one step more. With one of them out of use, the
  other is set and the step moves on. The same events give the same bytes. `crates/control/tests/side_by_side.rs`, INV-13, INV-20,
  INV-30.
- [x] AC2: Queue protection does the same. The same file, INV-13, INV-30.
- [x] AC3: Every VSS of the dataset is a device of its own on the road. `crates/noded/tests/sef.rs`.
- [x] AC4: The API shows each by itself. `crates/api`.
- [x] AC5: The map, the strip and the panel have each by itself, and somebody has tried it in a browser.

## Handoff

- **Done:** everything. AC5 on 2026-12-26 in Chrome, 1500 pixels wide, with the owner's incident: lane 1 blocked at 72,666 m inbound.
  VSS 195 and 196 are two signs on the map, in the strip and in the table, and one of them was set to 60 by hand while the other
  stayed at 40. Also changed there: a sign that no plan uses and that would cover another on the map is a dot.
- **Failing:** nothing.
- **For people to decide:** whether a plan should ever give two signs side by side different limits. It never does (A2).
