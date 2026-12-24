# Spec 003: Slots, claims and response plans

- Branch: `m3/slots-claims-plans`
- Status: In progress
- ADRs relied on: 0005, 0006, 0007, 0012

## Goal

Several sources can want different things from one sign, and the field processor settles it
the same way every time. On top of that, an incident becomes a proposal, an operator
confirms it, and the confirmed values go to every sign at once. The operator hears about
every sign that did not follow.

## Out of scope

Control algorithms, beyond the slot they would use. Replicating plans and incidents between
sites (spec 004); until then a new active node learns the active plans from the field
processors. Offering a recomputed plan when a sign fails after confirmation: the system
raises the alarm, and the operator can ask for a new proposal. Loading and staging the road
model. The operator UI.

## Assumptions

Open questions in `docs/architecture.md`:

- A1. The claim hold time, the algorithm timeout and the plan acknowledgement timeout have
  no default in the code. Each must be configured. The simulator uses 60 s, 20 s and 3 s.

Slots and claims:

- A2. Lane states from least to most restrictive: open, merge arrow, closed. If two plans
  ask one sign for opposite arrows, the higher-priority plan's arrow shows. The conflict was
  flagged to the operator beforehand (INV-20).
- A3. If two text claims tie on priority and distance, the lower plan ID wins, so that the
  result never depends on arrival order.
- A4. With every slot empty a device shows its configured default display. That is also what
  a new field processor shows first.
- A5. The centre cannot write the local maintenance or local fallback slot. Such a command
  is refused as malformed.
- A6. If the controller refuses a new value, the slot goes back to what it was, so the
  refused claim is not kept. If the controller refuses what is left after a release, the
  release stands and the agent tries again every second.
- A7. When both sites have been unreachable for the hold time, the algorithm and local
  fallback slots are cleared along with the operator and plan slots. INV-16 says each device
  then returns to its default display, which it would not if a fallback value stayed.
- A8. The local fallback slot is filled only if the algorithm slot was occupied. The next
  algorithm command empties it.
- A9. A restarted agent counts the outage from its restart, because nothing on disk says how
  long it was cut off. A restart can lengthen the hold but not shorten it.

Reports:

- A10. A field processor sends a full snapshot on every connect and every 5 s, and the
  changed devices at once. The periodic snapshot replaces any lost report. A counter saved
  with the state puts reports in order.
- A11. A device is unavailable for planning if it has not been reported for 12 s, is faulty,
  or is under local maintenance.

Plans:

- A12. Lanes are numbered from the left in the direction of travel. The nearest working lane
  sign upstream of the incident shows closed for each blocked lane, and the next one shows a
  merge arrow towards the nearest open lane, or the left one if two are equally near.
- A13. The speed rises by the maximum step from each working sign to the next one upstream
  until it reaches the normal limit. A dark or unreachable sign is skipped.
- A14. A proposal is out of date once the active plans or the road model have changed, or a
  sign it uses has become unavailable. It cannot be confirmed then, and the operator asks
  for a new one. Confirming a proposal with conflicts needs an
  explicit yes to them.
- A15. A plan ID is made of the epoch and a counter, so two nodes never make the same one.
- A16. A sign that was skipped and then comes back shows its default between two reduced
  speeds, which can break INV-13's step rule although every command was acknowledged. The
  docs do not cover this. The system raises an alarm when it happens.
- A17. An unacknowledged plan command is not repeated automatically (as in spec 001, A9).
- A18. Without a table from the road authority, the priorities, speeds and texts per
  incident type are placeholders in `PlanRules`.
- A19. A node that loses control while a plan is unconfirmed raises the alarm at once. The
  new active node sees the claims that were made, but not which were meant to be, until spec
  004 replicates plans.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-10, INV-11, INV-12, INV-31 | Slot and claim resolution in the agent. |
| INV-13 | Taper computation and composition of plans. |
| INV-14 | Rejections carry the plan ID; the plan is shown as partially applied. |
| INV-15 | Claims are restored from disk. |
| INV-16 | Loss of both sites. |
| INV-17, INV-20 | Plan computation in `control`. |
| INV-18, INV-19, INV-32 | Confirmation and dispatch in `core`. |
| INV-21 | Live state built from reports only. |
| INV-30 | Plan computation is a pure step function. |

## Acceptance criteria

- [ ] AC1 (INV-10): The output is the value of the highest occupied slot, over arbitrary
  writes and releases.
- [ ] AC2 (INV-11): The lowest speed and the most restrictive lane state win, in any order.
- [ ] AC3 (INV-12): After any adds and removals the output equals a reference computed from
  the claims that remain.
- [ ] AC4 (INV-31): Text follows plan priority, then distance, in any order.
- [ ] AC5 (INV-13): With any set of overlapping plans on working signs, consecutive signs
  never drop by more than the maximum step.
- [ ] AC6 (INV-14): A frame the controller refuses is reported against the plan ID, and the
  plan is partially applied.
- [ ] AC7 (INV-15): Restarting an agent in the middle of a plan changes no display, and the
  claims still combine correctly afterwards.
- [ ] AC8 (INV-16): With both sites unreachable, the algorithm slot moves to fallback at its
  timeout, and at the hold time every device returns to its default display.
- [ ] AC9 (INV-17, INV-20): Golden files fix the plan for known cases, including a dark sign
  and opposing merge arrows.
- [ ] AC10 (INV-18): Changing the road model after confirmation changes nothing sent.
- [ ] AC11 (INV-19): All commands of a plan leave together, and a plan not fully
  acknowledged in time raises an alarm that names the signs.
- [ ] AC12 (INV-32): A detected incident sends nothing until an operator confirms.
- [ ] AC13 (INV-21): A node that starts with nothing rebuilds its live state, including the
  active plans, from field processor reports.
- [ ] AC14 (INV-30): Two replays of the same events give identical bytes.
- [ ] AC15: Local maintenance outranks every command from the centre, and the centre can see it.

## Plan

1. `proto`: release, plan claim, slots and reports.
2. `fp-agent`: slots, claims, timeouts and reports.
3. `control`: road model, plan computation, conflicts, golden files.
4. `core`: live state and plan desk.
5. `sim`: plans, maintenance, blocked frames, loss of both sites, and a checker that
   recomputes every display from the history.

## Handoff

- **Done:** plan steps 1 to 4: messages, agent, plan computation, live state and plan desk.
- **Next:** step 5, the simulator.
- **Failing:** `caudalis-sim` does not compile until step 5 moves it to the new interfaces.
- **Blocked:** nothing.
