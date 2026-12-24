# Spec 013: Availability probe

- Branch: `m13/probe`
- Status: Done
- ADRs relied on: 0001, 0003, 0004

## Goal

ADR 0001 promises 99.999% and asks that this is measured, not argued: once a second and at each
site something does what an operator at a console does, commands a sign, and the result is
published. The same measurement tells how long every outage, handover and upgrade really took.

## Out of scope

- Metrics for a monitoring system (M16). This is a report for people.
- Alarms. A probe logs when an interruption begins and ends.
- Whether the roadside works. ADR 0001 leaves field communications and devices out of the claim.

## Assumptions

- A1. The probe is a program of its own, `caudalis-probe`, one at each site and best not on a
  machine with a node: what measures must not fail with what it measures. It is a client of the
  operator API. Each second it asks every node at once, because only the one in control takes a
  command, and a console would have to find that too.
- A2. The command goes to a canary: a sign on the road model that stands on no road, given by the
  line `canary` in `road.conf`. It should have a field processor of its own, with the sample
  driver, because each command is saved to the disk there. It goes the way of every other command
  through the core, the gateways of both sites and the field processor.
- A3. The command is a no-op: it sets the algorithm slot of the canary to what it has already. An
  operator's command would add an event to the event log every second, for ever. Operators, plans
  and algorithms cannot set the canary.
- A4. A probe has succeeded if the canary applied the command and the answer was back 900 ms after
  the question. The node waits 500 ms for the second way and 800 ms for the first. The answer
  names the sites through whose gateways the canary answered, so the
  report also has each way by itself. One way is enough for success (INV-08).
- A5. An interruption lasts from the first probe that failed to the first that succeeded again. It
  has the reason of its first failure: no node answered, no node was in control, the canary did
  not answer, or a node refused. If the canary itself fails, that counts too, because a probe
  cannot tell it from a broken gateway. The reason tells people where to look. Planned work counts
  (ADR 0001).
- A6. The report has each UTC day of the last 400 and the last 1,000 interruptions. The program
  keeps it in a file, written every 10 s. Time in which the probe did not run counts neither way,
  but the report shows how much was measured.
- A7. The report is text, at `/availability` beside `/healthz`, and from `caudalis-probe report`.
  It needs no login: it has only times and counts. The address is 127.0.0.1 unless somebody
  changes it.
- A8. A new role `probe` may see everything and use the probe, and do nothing else. A token that
  is on one more machine should not open more than that.
- A9. The two sites have a report each. Nobody adds them up, because an operator at a site has only
  that one. If only the link between the sites is cut, control stays where it is (INV-27), and the
  probe of the other site fails for as long as that lasts, as an operator there would. Its reason
  is that no node that answered was in control.
- A10. A probe that comes back more than 200 ms after its time has not measured the nodes, but its
  own machine, which stood still. It counts neither way.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-02 | A probe is a command, so only the lease holder issues it. |
| INV-08 | Both ways to the field processor are measured, not only that one of them works. |
| INV-26 | Measured in operation: every interruption with its length. |
| INV-28 | The same for a planned handover. |
| INV-29 | New fields: `via_site` in the acknowledgement and `sent_at_ms` in the telemetry. A release without them leaves them out. |

## Acceptance criteria

- [x] AC1 (INV-02, INV-08): The node in control sends a probe through both sites and says which of
  them brought an answer. No other node does.
  Test: `sim inv_02_08_a_probe_goes_through_both_sites_and_changes_nothing`, `api
  a_probe_says_which_ways_work`, and the random workload of the simulator.
- [x] AC2: A probe changes nothing: no event, no entry for each command that stays in memory, no
  display that history would record. Nobody can set the canary in another way.
  Test: `sim inv_02_08_a_probe_goes_through_both_sites_and_changes_nothing`, `api
  a_probe_says_which_ways_work`.
- [x] AC3 (INV-26): In simulation, with the loss of a node, a site or the network of the site in
  control, the probe of a site that still reaches the rest misses no more than 5 s. It misses
  nothing while nothing is wrong. The probe of a site that is cut off from control fails (A9).
  Test: `sim inv_26_probes_miss_no_more_than_five_seconds`.
- [x] AC4: Days, percentages and interruptions are right, over midnight, a restart of the probe and
  a clock that is set.
  Test: `probe report::tests`, `probe ask::tests`.
- [x] AC5: The role `probe` may do nothing on the road.
  Test: `api nobody_gets_in_without_a_token_or_beyond_a_role`.
- [x] AC6 (INV-26, INV-28): In the lab: a node is lost and control is handed over, and the reports of
  both sites say how long that took.
  Test: `integration inv_15_26_the_lab_plays_outages`.

## Plan

1. `proto`, `gateway`, `core`, `sim`: the canary and its command (AC1 to AC3).
2. `api`: the route and the role (AC5).
3. `crates/probe`: the program (AC4).
4. The lab, a unit and the review queue (AC6).

## Handoff

- **Open** as pull request 14, on 13.
- **Done:** all of the plan, and what a review by a fresh agent found.
- **Next:** merge. Confirm A4 and A5, what counts as an interruption.
- **Failing:** nothing.
- **Blocked:** the merge. GitHub Actions does not start because of the billing of the account.
