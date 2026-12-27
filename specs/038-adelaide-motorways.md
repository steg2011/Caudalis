# Spec 038: The motorways of Adelaide

The owner: "Please add all Adelaide its devices and motorways. Such as the northern connector, southern expressway, urban superway,
northern expressway etc."

## Scope

A second road in `data/adelaide/`: the South Eastern Freeway and all other motorways of Adelaide, with every published sign. The
demonstration runs on it. ADR 0019.

Not in scope: the tunnels between the River Torrens and Darlington, which are being built, and the lab.

## Assumptions

- **A1** The motorways, each carriageway in the direction of travel, made of sections of the State Maintained Roads:

  | Road | Corridors | Sections |
  |---|---|---|
  | North-South Motorway: Northern Expressway, Northern Connector, South Road Superway, Regency Road to Pym Street, Torrens Road to River Torrens | `nsm-southbound`, `nsm-northbound` | 05300, then 06203 up to 9.5 km |
  | Southern Expressway | `sx-southbound`, `sx-northbound` | 06780 |
  | Port River Expressway and Salisbury Highway | `pre-eastbound`, `pre-westbound` | 05424, then 05406 from 12.58 back to 7.4 km |

  The North-South Motorway is one corridor in each direction, because a slow-down does not end where its name changes. The names are
  those of its segments.
- **A2** Other roads that have published signs: Port Wakefield Road (Parafield Gardens to Cavan), Port Road and Adam Street
  (Hindmarsh), Main South Road (Darlington), the off-ramp to South Road at Wingfield, and the O-Bahn tunnel. They are as long as their signs need.
- **A3** Left out: the 14 signs numbered 571 to 586. They stand in pairs at rural junctions outside Adelaide and react to vehicles by
  themselves ("RJAWS"), so no operator sets them.
- **A4** A ramp is found by geometry: one of its ends lies on a carriageway. If the rest of it is further back, its traffic joins there. If
  it is further on, traffic leaves there. The direction in which it was drawn does not say this at Beach Road and Sherriffs Road, and at
  Marion Road its name does not. A ramp between two motorways is an exit of one and an on-ramp of the other.
- **A5** A sign is on the road or ramp whose number it has in dataset 2594, on the nearest side. On the Southern Expressway, where all have the
  same number, it is on the nearest line. `build.py` lists each exception with the reason: a remark that names another road, "1 sign", or a place on another ramp.
- **A6** PROVISIONAL. Lanes. No dataset gives them. In this order: the number of signs that dataset 2594 gives for a site, what the department says
  of the project, and what ramps joining and leaving imply. The department's site refuses automatic requests, so its statements were
  read as search results show them, not on its pages. OpenStreetMap was a check, and nothing was copied from it. Where the State gives nothing, the number is
  an assumption that agrees with that check. Extra lanes shorter than 300 m, and those for speeding up or slowing down, are left out.

  | Stretch | Lanes | From what |
  |---|---|---|
  | Northern Expressway | 2 | Assumption |
  | Northern Connector | 3 | The department: six lanes |
  | Superway | 3, and 4 for 1 km at Wingfield, between the ramps | The department: three in each direction. Another page of it says two south of Grand Junction Road |
  | Regency Road to River Torrens | 3 | The department, and "3 signs" at ten sites |
  | At the River Torrens, for 300 to 600 m | 2 | Assumption: the ramps to South Road take the others |
  | Southern Expressway, southbound | 3 to Reynella, then 2. 4 for 700 m and 2 for 700 m at Darlington | The department. Darlington: assumption |
  | Southern Expressway, northbound | 2 to Reynella, 3 to Majors Road, then 4 to the exit at Bedford Park | The owner, on 26 December 2026. That the fourth begins where the ramp from Majors Road joins, and ends at Bedford Park, is an assumption |
  | Southern Expressway, northbound at Darlington | 2, then 5, 4 and 3 | Assumption |
  | Port River Expressway, Salisbury Highway | 2, and 4 westbound from Wingfield to Hanson Road | Assumption |
  | Port Wakefield Road | 2 north of Mawson Lakes, then 3 | Assumption |
  | Port Road | 3 | Assumption |
  | Adam Street | 1, and 2 at Port Road | Assumption |
  | Ramps, O-Bahn tunnel | 1, and 2 on the twelve ramps that `build.py` lists | "1 sign" at four sites. Otherwise assumption |

- **A7** A site of lane signs has one over each lane. VSS 477 to 481 have three signs each ("left, outreach, centre") and VSS 221 and 222 two. Each of
  those is a device of its own, as the owner wants it, and those of one site act together.
- **A8** Message signs have no dataset. They are synthetic: 1,000 m before each exit of the three motorways, or 200 m after the exit before if that
  is nearer. So a closed road can send traffic off at each exit (spec 037).
- **A9** Cabinets are made up: `fp4` and on, one for each segment of a carriageway, with the ramps that join or leave there. A segment with
  fewer than four signs shares that of the next one.
- **A10** Static speed signs are those nearer to the carriageway than to any other State road. A plate that differs from the published limits within
  250 m is listed in `static-signs.csv` and not on the road: South Road runs below the Superway and beside the lowered motorway, and has
  plates of its own.
- **A11** The largest distance (5,000 m), the step (20 km/h) and the group distance (100 m) are those of the freeway.
- **A12** No detectors. The published Bluetooth sites are from 2017, before most of these motorways, and stand at junctions of other roads. So
  no queue is found by itself here, and an operator reports each incident.

- **A13** The interface has a list of roads and segments to go to. Below the map it shows the signs from two before the first that the plan uses, and
  says how many it left out: a carriageway is 45 km long now, and a slow-down 5.

## Invariants touched

| Invariant | How |
|---|---|
| INV-13, INV-17, INV-30 | As before, on a larger road |

## Acceptance criteria

- [x] AC1: Every sign of dataset 2594 is on the road, or is one of the 14 of A3. `crates/noded/tests/adelaide.rs`.
- [x] AC2: Each corridor has exits and on-ramps where the published ramps touch it, in order, and the freeway in it is that of `data/sef`. The same file.
- [x] AC3 (INV-13): An incident anywhere on the new roads gives a plan without a value above the usual limit, and no lane has a drop of more than a
  step without a warning. The same file, at places 300 m apart, with one lane and with all lanes blocked.
- [x] AC4: A site of lane signs has as many as its remark says. `build.py` stops if not.
- [x] AC5 (INV-17): Golden plans on the Superway, the Northern Connector and the Southern Expressway. `data/adelaide/golden/`.
- [x] AC6: `build.py --check` finds the files as they are made from `sources/`. `scripts/test-roads.sh`.
- [x] AC7: The demonstration shows all roads, finds a road by name, and plans an incident on them. `crates/demo/tests/demo.rs`, `ui/src/geometry.test.ts`, and
  somebody has tried it in a browser.

## Handoff

- **Done:** all criteria. AC7 was tried in headless Chrome: a lane blocked on the Superway, the Superway closed, and a collision on the Southern
  Expressway put in force and ended.
- **Checked:** the lanes at all sites of lane signs against OpenStreetMap, by hand. The differences left are lanes for joining and leaving.
- **Next:** nothing in this spec.
- **Known limit:** no sign with a speed is published for the Northern Expressway before 19.9 km, the Southern Expressway south of Majors
  Road, or the Port River Expressway west of Hanson Road. A plan there warns, and has only message signs, which are made up.
- **For people to decide:** the lanes (A6) and the signs of `FORCED` (A5). ADR 0019 was accepted by the owner on 2026-12-27.
