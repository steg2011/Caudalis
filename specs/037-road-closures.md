# Spec 037: Road closures and hazards

- Branch: road/closures-divert
- Status: In progress
- ADRs relied on: 0006 (claims), 0012 (pure planner), 0017 (reference corridor), 0018 (what a place shows)

## Goal

If every lane is blocked, the road is closed, and traffic has to leave it before. The owner asked on 26 December 2026 that the signs
divert traffic at the exits before the closure, with a message such as "COLLISION AHEAD EXIT NOW", and that "hazard" is a kind of incident.

Until now a closure was treated as three lanes blocked at once. The nearest gantry had a cross over every lane, also where that gantry
stands before the exit that traffic has to take.

## Out of scope

- Which way round traffic takes once it has left. No sign off the freeway is known.
- Static signs, barriers and people who close the road. The signs do not close it by themselves.

## Assumptions

- **A1** A road is closed if every lane that is there at the place of the incident is blocked. Nobody has to say so separately.
- **A2** `exit CORRIDOR METRES "NAME"` in `road.conf`: traffic can leave there, always on the left. Those of the freeway are where the
  State Maintained Roads have a ramp "FROM ADELAIDE" or "FROM SWANPORT" (or "TAILEM BEND") begin at the carriageway, and "ADELAIDE RD" outbound at Murray
  Bridge. The two short roads near 2.9 and 3.1 km that are called MOUNT BARKER RD are left out: the dataset does not say which way they lead.
- **A3** Provisional: the last two exits before the closure are used. The nearest message sign before each of them that works, with no
  other exit in between, says `COLLISION AHEAD EXIT NOW`, with the words of the kind of incident. A sign before any other exit does
  not say it, because traffic would leave too early.
- **A4** Other message signs, up to the usual number, say how far away it is and `ROAD CLOSED`.
- **A5** Crosses over all lanes stand only after the last exit, so that nobody is stopped before the way out.
- **A6** Provisional: before the last exit, the signs over the lanes move traffic to lane 1, with an arrow and then a cross over each other
  lane, as if those lanes were blocked at the exit. The largest distance of the corridor (031 A5) is still counted from the closure.
- **A7** A ramp that joins between the last exit and the closure leads into it. A lane sign on it shows a cross. Without one, the operator
  is warned, because somebody has to close it.
- **A8** Warnings, which an operator can override with a reason as any other (032): no exit before the closure, no message sign that
  sends traffic off at the last exit, a ramp that leads into the closure, and no lane sign after the exit to show that the road is closed. The
  last one takes the place of one warning for each lane.
- **A9** A road with no `exit` line works as before, with the words `ROAD CLOSED` and the warning that no exit is known.
- **A10** Hazard, such as debris, an animal or a spill. Provisional: 60 km/h, or 40 with a lane blocked as for every kind, `HAZARD` as the
  words, and a priority between a collision and a breakdown.
- **A11** The kind is a new value of the enum `IncidentKind` in the event log: `INCIDENT_KIND_HAZARD = 5`. No field changes. A node of an
  older release refuses to plan one, and shows one that it finds in the log as an incident of no known kind.
- **A12** A release before this one refuses a road with an `exit` line, so every node is upgraded first. The digest of any other road is as it
  was.
- **A13** The names of exits for the map come with the map file, as segments do (036 A10).

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-13 | The limit still falls by one step at a time, now towards the last exit |
| INV-17, INV-30 | The planner stays a pure function of the road and what happened |
| INV-18 | Nothing changes a plan that is in force |
| INV-20 | A message sign that does not work is passed over for the one before it |

## Acceptance criteria

- [x] AC1: A closure sends traffic off at the last two exits, moves it to lane 1 before the last one, and closes every lane only after it. The
  same events give the same bytes. `crates/control/tests/closures.rs`, INV-13, INV-17, INV-20, INV-30.
- [x] AC2: Every warning of A8 appears where it should, and also after an operator has changed the plan. `crates/control/tests/closures.rs`.
- [x] AC3: The exits of the freeway are those of the State's data, each on its carriageway, with golden plans. `crates/noded/tests/sef.rs`.
- [x] AC4: A hazard is planned, confirmed and logged through the API. `crates/api/tests/api.rs`.
- [x] AC5: `just sim` with closures and hazards, INV-10, INV-13, INV-20.
- [x] AC6: The interface calls it a road closure, shows the exits it uses and offers Hazard. Somebody has tried it in a browser.

## Handoff

- **Done:** all criteria. AC6 was tried in headless Chrome on the demonstration: a road closed on the descent, changed to a hazard and back to two
  lanes, moved, put in force and ended from the Incidents page.
- **Next:** nothing in this spec.
- **Known limit:** after the last exit, only the gantry nearest to the closure has crosses. Those between show 40.
- **Known limit:** the message signs are synthetic (030 A8). Outbound there is none before the exit to Stirling, so the operator is warned.
- **For people to decide:** how many exits to use (A3), whether to move traffic to lane 1 before the exit (A6), and the limit and priority
  of a hazard (A10).
