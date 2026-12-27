# Spec 036: Lanes by place, groups of speed signs, segments of a road

- Branch: road/lanes-groups-segments
- Status: In progress
- ADRs relied on: 0011 (one site at a time), 0017 (reference corridor), 0018 (what a place shows)

## Goal

The owner tried the interface again on 26 December 2026 and asked for:

1. The number of lanes that the road really has, place by place. It was 3 everywhere.
2. Speed signs within 100 m of each other on one carriageway act together, such as VSS 193 and 194. Others do not. An administrator can
   put signs together or apart on the Signs page.
3. The Road page shows the road, its carriageways and ramps, and their segments, one inside the other.
4. Side panels that fold away, and that open when a sign, a plan or a place is picked.
5. Ending an incident from its page goes to the map and shows which plan and which signs it is about.
6. The words "collision" and "congestion" in place of "accident" and "queue", also on message signs.

## Out of scope

- Changing any message that exists, any invariant, or what a field processor accepts.
- Off-ramps, which have no signs.
- A site node that writes versions of the road. Its database user may only read them, and that stays (A8).

## Assumptions

- **A1** `lanes CORRIDOR FROM COUNT SIDE` in `road.conf`: from this place on there are so many lanes, and the ones that begin or end are on
  this side. The number of lanes on the `corridor` line is that at the start. A lane is numbered from the left at the place where it is, so
  the same strip of road can be lane 1 at one place and lane 2 after a lane has begun on its left.
- **A2** Traffic in a lane that ends goes on in the lane beside it. An incident's lanes are those of its place. Further back, the lanes
  that lead into them are closed, with an arrow before that. Where every lane leads into a blocked one, although one is open at the
  incident, no sign shows a cross, because that would close the road. The operator is warned that the lane is not closed.
- **A3** The lanes of the South Eastern Freeway. No dataset of the State gives lanes by place. These come from the number of
  lane signs that dataset 2594 gives for a site (two at 071, 073 and 178, three at 072 and 179), and from where the State's own road
  data has a ramp begin or end or the median end.

  | Carriageway | From (running m) | Lanes | From what |
  |---|---|---|---|
  | Outbound | 0 | 3 | |
  | Outbound | 7,945 | 2, the left one ends | Halfway between the Crafers exit (7,518) and site 071 (8,372). **Provisional**, also the side |
  | Outbound | 8,599 | 3, one begins on the left | The ramp from Crafers |
  | Outbound | 8,979 | 2, the left one leaves | The exit to Stirling |
  | Outbound | 70,830 | 1 | The median ends (Swanport Bridge) |
  | Outbound | 72,800 | 2 | The median begins |
  | Inbound | 73,740 | 2 | |
  | Inbound | 72,800 | 1 | The median ends |
  | Inbound | 70,830 | 2 | The median begins |
  | Inbound | 9,049 | 3, one begins on the left | The ramp from Stirling |

  OpenStreetMap was used to check them, and nothing was taken from it: it has the same numbers in the same order, within 100 m
  up to Stirling. A ramp has one lane.
- **A4** This replaces 030 A5 and A7 as far as they say which lanes there are. A site of two signs in two lanes has lanes 1 and 2.
- **A5** `group-within METRES` in `road.conf`: speed signs that stand alone at their places are put together if they are no further apart
  than this, seen from the first one, and nothing else that shows a speed stands between. The freeway has 100, as the owner said.
  Without the line nothing is put together, so no road that exists means something else now.
- **A6** `group SIGN...` puts exactly these together, by hand, and `group SIGN` keeps one apart. A road is refused if such a group is on two
  carriageways, has another sign with a speed between its own, or is longer than 100 m where the usual limit changes. Signs at
  exactly the same place cannot be kept apart, because the same drivers read both at once. They are one gantry whichever line names them, with or
  without a rule for groups (spec 043, A6).
- **A7** A group acts as one place, as in spec 035 (A2): the same limit in a plan and in congestion protection, and one step. Its place
  is that of the first of its signs that traffic meets, or of the first one with the lowest usual limit, so that no sign shows
  more than is allowed where it stands. This replaces 035 A2, where the left one gave the place. An operator may still set one of them alone. Where a pair is put apart, the value its cabinet shows with no contact stays the
  lower limit of the two, until somebody changes the road file.
- **A8** `PUT /v1/groups` changes a group, and needs the new role `administrator`, which may do everything. The demonstration does it at
  once, at both sites. A site node cannot: its database user may not write versions, and a new version goes to one site after the
  other (ADR 0011). It says so, and `caudalis config group` makes the version, which is then staged as any other.
- **A9** `GET /v1/layout` is new: lanes by place, groups, and where each speed sign stands itself. `GET /v1/road` is as before.
- **A10** Roads, their names and their segments are for people only and come with the map file. A segment lies between two
  interchanges, and its end is the middle of the ramps of an interchange in the State's road data.
- **A11** A release before this one refuses a road with the new lines, so every node is upgraded before it is published. The digest of
  any other road is as it was.
- **A12** The names of the kinds in the protocol stay (`INCIDENT_KIND_ACCIDENT`, `INCIDENT_KIND_QUEUE`), because the event log has them.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-10 | A group set by hand is each of its signs set by hand |
| INV-13 | A group is one step. Steps follow a lane where lanes begin or end |
| INV-17, INV-30 | The planner stays a pure function of the road and what happened |
| INV-18 | Another road or another group changes no plan that is in force |
| INV-20 | A sign of a group that does not work is skipped, and the others are still used |

## Acceptance criteria

- [x] AC1: Lanes are closed along the way that traffic takes where lanes begin and end. The same events give the same bytes.
  `crates/control/tests/lanes_by_place.rs`, INV-13, INV-30.
- [x] AC2: On the freeway the lanes are those of A3, and every lane sign is over a lane that is there. `crates/noded/tests/sef.rs`.
- [x] AC3: Signs within 100 m are a group, others are not, and a group by hand counts before that rule. Bad groups are refused with a
  reason. `crates/noded/src/groups.rs`.
- [x] AC4: An administrator changes a group, and nobody else can. A plan in force stays as it is. `crates/api`, `crates/demo`, INV-18.
- [x] AC5: `just sim` with the new road, INV-10, INV-13, INV-20.
- [x] AC6: No page and no sign says accident or queue. The panels fold, and open by themselves. Ending goes to the map. The Road page has
  three levels. Somebody has tried it in a browser.

## Handoff

- **Done:** all criteria. AC6 was tried in headless Chrome on the demonstration: a collision planned, ended from the Incidents page,
  signs grouped, put apart and refused, the Road page, and each panel folded.
- **Next:** nothing in this spec.
- **Not done:** a site node cannot change a group itself (A8). That needs the right to write versions, and a way to stage them from the
  interface.
- **For people to decide:** where exactly the third lane ends before Crafers outbound, and on which side (A3).
