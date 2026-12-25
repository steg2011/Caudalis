# Spec 003: Slots, claims and response plans

- Branch: `m3/slots-claims-plans`
- Status: Done
- ADRs relied on: 0005, 0006, 0007, 0012

## Goal

Several sources can want different things from one sign, and the field processor settles it
the same way every time. On top of that, an incident becomes a proposal, an operator
confirms it, and the confirmed values go to every sign at once. The operator hears about
every sign that did not follow.

## Out of scope

Control algorithms, beyond the slot they would use. Replicating plans and incidents between
sites (spec 004); until then a new active node learns the active plans from the field
processors. Offering a recomputed plan by itself when a sign fails after
confirmation: the system raises the alarm, and the operator can ask for a new proposal. Loading and staging the road
model. The operator UI.

## Assumptions

Open questions in `docs/architecture.md`:

- A1. The claim hold time, the algorithm timeout and the plan acknowledgement timeout are
  configurable. Their defaults, 60 s, 20 s and 3 s, are constants marked `PROVISIONAL`. (ADR 0016 has decided them since: spec 020.)

Slots and claims:

- A2. Lane states from least to most restrictive: open, merge arrow, closed. If two plans
  ask one sign for opposite arrows, the higher-priority plan's arrow shows. The conflict was
  flagged to the operator beforehand (INV-20).
- A3. If two text claims tie on priority and distance, the lower plan ID wins, so that the
  result never depends on arrival order.
- A4. (Changed by ADR 0013, spec 019, for signs of which nobody knows what they should show.)
  With every slot empty a device shows its configured default display. That is also what
  a new field processor shows first.
- A5. The centre cannot write the local maintenance or local fallback slot. Such a command
  is refused as malformed.
- A6. If the controller refuses a new value, the slot goes back to what it was, so the
  refused claim is not kept. If the controller refuses what is left after a release, the
  release stands and the agent tries again. Refusing controllers take turns, one a second
  (spec 007, A13).
- A7. When both sites have been unreachable for the hold time, the algorithm and local
  fallback slots are cleared along with the operator and plan slots. INV-16 says each device
  then returns to its default display, which it would not if a fallback value stayed.
- A8. The local fallback slot is filled only if the algorithm slot was occupied. The next
  algorithm command empties it.
- A9. A restarted agent counts the outage from its restart, because nothing on disk says how
  long it was cut off. A restart can lengthen the hold but not shorten it.

Reports:

- A10. A field processor sends a full snapshot on every connect and every 5 s, and the
  changed devices at once. The periodic snapshot replaces any lost report. Reports are in
  order of a revision, saved with the state, and then of a serial number that starts again
  with each process.
- A11. A device is unavailable for planning if it has not been reported for 12 s, is faulty,
  or is under local maintenance.

Plans:

- A12. Lanes are numbered from the left in the direction of travel. The nearest working lane
  sign upstream of the incident shows closed for each blocked lane, and the next one shows a
  merge arrow towards the nearest open lane, or the left one if two are equally near. The other lanes show speeds: spec 033.
- A13. The speed rises by the maximum step from each working sign to the next one upstream
  until it reaches the normal limit. A dark or unreachable sign is skipped.
- A14. A proposal is out of date once what is known of the active plans or the road model
  has changed, a sign it uses has become unavailable, or a sign it passed over is available
  again. It cannot be confirmed then, and the operator asks for a new one. Confirming a
  proposal with conflicts needs an explicit yes to them. A proposal that uses no sign cannot
  be confirmed.
- A15. A plan ID is made of the epoch and a counter, so two nodes never make the same one.
- A16. (Superseded by ADR 0013, spec 019: it is blank.) A sign that was skipped and then comes back shows its default between two reduced
  speeds, which can break INV-13's step rule although every command was acknowledged. The
  docs do not cover this. The system raises an alarm when it happens.
- A17. An unacknowledged plan command is not repeated automatically (as in spec 001, A9).
- A18. Without a table from the road authority, the priorities, speeds and texts per
  incident type are placeholders in `PlanRules`.
- A19. A node that loses control while a plan is unconfirmed raises the alarm at once. The
  new active node sees the claims that were made, but not which were meant to be, until spec
  004 replicates plans.
- A20. If a field processor cannot save that a controller refused a command, it answers
  `STORAGE_FAILED` and not `CONTROLLER_REJECTED`. A restart will offer the command to the
  controller again, so nobody knows yet how it ends.
- A21. The random simulation uses 5 s and 12 s for the two outage timeouts, so that both
  are reached within a run.
- A22. A sign that confirmed a plan and then goes dark or silent, is taken over at the
  cabinet, or drops the claim raises an alarm that names the plan, once each time (ADR 0007).
  The plan then counts as partially applied. No plan is recomputed by itself.
- A23. A controller may refuse a claim long after it was accepted, because a higher slot hid
  it. The field processor reports the refusal with its state, and the core raises the same
  alarm as for a refusal at once.
- A24. A clear goes to every sign known to have the plan. If one that was not known then
  reports the claim, the plan stays in force there, an alarm names the sign, and the
  operator clears it again.
- A25. The state saved by the release of spec 002 has no slots. Its last value is taken as
  the operator's, because only operators could command then.
- A26. A controller does not refuse at a restart what it accepted before it. If one did, the
  sign would go back to the value before the last command, which is still on disk.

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

- [x] AC1 (INV-10): The output is the value of the highest occupied slot, over arbitrary
  writes and releases.
  Test: `fp-agent inv_10_the_highest_occupied_slot_drives_the_sign`, `fp-agent inv_10_11_12_15_31_match_the_reference`.
- [x] AC2 (INV-11): The lowest speed and the most restrictive lane state win, in any order.
  Test: `fp-agent inv_10_11_12_15_31_match_the_reference`, `fp-agent inv_11_31_arrival_order_does_not_matter`.
- [x] AC3 (INV-12): After any adds and removals the output equals a reference computed from
  the claims that remain.
  Test: `fp-agent inv_10_11_12_15_31_match_the_reference`, `sim random_runs_keep_every_invariant`.
- [x] AC4 (INV-31): Text follows plan priority, then distance, in any order.
  Test: as AC2.
- [x] AC5 (INV-13): With any set of overlapping plans on working signs, consecutive signs
  never drop by more than the maximum step.
  Test: `sim inv_13_overlapping_plans_never_drop_the_limit_too_fast`, `control inv_13_no_drop_beyond_the_maximum_step`, `core inv_13_*`, and the `INV-13` checker.
- [x] AC6 (INV-14): A frame the controller refuses, at once or later, is reported against the
  plan ID, and the plan is partially applied.
  Test: `sim inv_14_a_blocked_frame_is_reported_against_the_plan`, `core inv_14_*`, `fp-agent inv_14_*`, and the `INV-14` checker.
- [x] AC7 (INV-15): Restarting an agent in the middle of a plan changes no display, and the
  claims still combine correctly afterwards.
  Test: `sim inv_15_a_restart_in_the_middle_of_a_plan`.
- [x] AC8 (INV-16): With both sites unreachable, the algorithm slot moves to fallback at its
  timeout, and at the hold time every device returns to its default display.
  Test: `sim inv_16_both_sites_unreachable`, `fp-agent inv_16_*`.
- [x] AC9 (INV-17, INV-20): Golden files fix the plan for known cases, including a dark sign
  and opposing merge arrows.
  Test: `control inv_17_golden_*`, `control inv_20_*`, `core inv_20_*`.
- [x] AC10 (INV-18): Changing the road model after confirmation changes nothing sent.
  Test: `sim inv_18_19_a_plan_leaves_at_once_and_is_never_recomputed`, `core inv_18_*`.
- [x] AC11 (INV-19): All commands of a plan leave together, and a plan not fully
  acknowledged in time raises an alarm that names the signs. So does a clear, and so does a
  sign that stops following its plan later.
  Test: `sim inv_19_the_alarm_names_every_sign_that_has_not_confirmed`, `core inv_19_*`, `sim inv_13_19_*`.
- [x] AC12 (INV-32): A detected incident sends nothing until an operator confirms.
  Test: `sim inv_32_a_detection_alone_sends_nothing`, `core inv_32_*`, and the `INV-32` checker.
- [x] AC13 (INV-21): A node that starts with nothing rebuilds its live state, including the
  active plans, from field processor reports.
  Test: `sim inv_21_the_next_holder_knows_the_plan_from_the_road`, `core inv_21_*`, and the `INV-21` checker.
- [x] AC14 (INV-30): Two replays of the same events give identical bytes.
  Test: `control inv_17_30_two_replays_are_identical`.
- [x] AC15: Local maintenance outranks every command from the centre, and the centre can see it.
  Test: `sim local_maintenance_outranks_the_centre`.
- [x] AC16 (INV-15, INV-29): An agent that finds the state of the release before slots
  changes no display.
  Test: `fp-agent inv_15_29_an_upgrade_from_a_release_without_slots_changes_no_sign`.

## Plan

1. `proto`: release, plan claim, slots and reports.
2. `fp-agent`: slots, claims, timeouts and reports.
3. `control`: road model, plan computation, conflicts, golden files.
4. `core`: live state and plan desk.
5. `sim`: plans, maintenance, blocked frames, loss of both sites, and a checker that
   recomputes every display from the history.

## Handoff

- **Merged** into `main` with pull request 4, as 98cbd21.
- **Done:** all plan steps, and the review by a fresh agent with its findings fixed. `just
  check` and `just sim` pass.
- **Next:** decide A18. A16 was decided by ADR 0013 and carried out by spec 019.
- **Failing:** nothing.
- **Blocked:** nothing.
- **Known limit:** a node keeps the status of every command of its tenure in memory. Spec
  004 should prune what the event log has.
