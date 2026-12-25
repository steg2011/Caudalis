# Spec 028: The operator interface, and a demonstration to try it on

- Branch: ui/operator-interface
- Status: Done
- ADRs relied on: 0002 (an operator confirms), 0007 (plans), 0016 (TypeScript, React and MapLibre), 0017 (the corridor)

## Goal

An operator picks a place on the map, says which lanes are blocked, and sees at once which lanes the signs would close,
which limits they would show and why. They confirm it, or override its warnings with a reason, and see the signs follow. A
demonstration runs all of it on one machine, without Docker and without a real sign, so that people can try it.

The owner asked for this on 25 December 2026.

## Out of scope

- Signing in with a password: spec 026. Here it is the token of the API.
- Serving the interface from a production node, and packaging it.
- Signs set one by one, handover, history and cameras.

## Assumptions

- **A1** The interface is in `ui/` and talks to the operator API and to nothing else of the platform. It works out no plan
  itself: every value and every reason on the screen comes from the planner.
- **A2** The demonstration, `caudalis-demo`, runs the simulator in real time on the freeway of spec 030: four nodes at two
  sites, three cabinets, and all signs. The operator API is that of node `a1`. So it is the code of the platform with
  simulated signs, and no copy of it. It listens on 127.0.0.1 only, unless told otherwise.
- **A3** `ApiConfig::pages` lets a program serve files beside the API without a token. Nothing under `/v1/` can be replaced
  by them.
- **A4** The place of a sign on the map comes from its running distance on the published centreline,
  `data/sef/map.geojson`. Running distance and the length of the line differ by up to 200 m in places.
- **A5** PROVISIONAL: the street map in the background comes from OpenStreetMap over the Internet. It can be turned off, and
  without it the freeway, the signs and everything else work as before. A control room needs a tile server of its own.
- **A6** The interface asks for the view once a second. A browser cannot send the token when it opens a WebSocket (spec 008,
  A13).
- **A7** While an operator changes an incident that is not confirmed, each change is reported under the same ID, so that there is
  one incident and one proposal. Giving up closes it.
- **A8** The demonstration can make a sign fail and repair it, because warnings are about signs that are missing. Only the
  demonstration has that.
- **A9** What the demonstration does is not recorded, so that it can run for days.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-18, INV-32 | The interface shows exactly the proposal, and sends nothing until somebody confirms |
| INV-20 | Conflicts are shown and have to be accepted |

## Acceptance criteria

- [x] AC1 (INV-32): In the demonstration, an incident with the left lane blocked gives a proposal with that lane closed and
  limits from 40 up by 20, and no sign changes before it is confirmed. Test: `crates/demo/tests/demo.rs`.
- [x] AC2: After it is confirmed, the signs show it within 5 s, and after it is cleared they show what they did before. Same
  test.
- [x] AC3: A proposal with warnings is confirmed only with a reason, and a sign that was made to fail is passed over. Same test.
- [x] AC4: Files are served without a token, and no part of the API is. Same test.
- [x] AC5: A click near the road gives the corridor and the position there. Tests: `ui/src/geometry.test.ts`.
- [x] AC6: Somebody has done all of it in a browser.

## Plan

1. `caudalis-demo`.
2. The interface.
3. `just ui`, `just demo` and CI.

## Handoff

- **Done:** all three steps. AC6 on 2026-12-25 in Chrome 1500 pixels wide: a place picked on the map, left lane blocked,
  direction changed, signs set, cleared, a sign failed and repaired, warnings overridden with a reason.
- **Since then:** signs set one by one, handover, plans changed in force, pages for signs, field processors and servers, and a page to
  break the simulation in place of the switch at each sign: `specs/034-management-pages.md`.
- **Next, none of it begun:** history, and serving the interface from `caudalis-node`.
- **Not tried:** a telephone, a screen reader, and more than one operator at once.
- **Failing:** nothing.
- **For people to decide:** how early a lane closes, and the source of the street map (`docs/review-queue.md`).
