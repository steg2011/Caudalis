# Spec 004: Replication and handover

- Branch: `m4/replication-handover`
- Status: Done
- ADRs relied on: 0002, 0005, 0008, 0011

## Goal

What operators do outlives the node they did it on. The active node writes incidents, plans
and overrides to an event log, which reaches every other node. Each node builds the same
picture from it. A node that returns catches up before it may take control, a bad event
cannot stop a node, and control moves between sites on request in under a second.

## Out of scope

- Real NATS, Postgres and etcd. The log's storage is a trait, with a simulated disk.
- Configuration, users and history as data classes. Only operator events are replicated.
- Shadow comparison before an upgrade (ADR 0011, step 2) and the upgrade procedure itself.
- Trimming the log and saving projections. A node reads its whole log when it starts.
- Operator sessions as such. What is tested is that a node which is not ready refuses the
  operator's requests.

## Assumptions

- A1. Every node keeps its own copy of the log, not one copy per site. The readiness gate
  of ADR 0008 is about nodes, and this way one lost disk loses nothing.
- A2. An event is named by the epoch it was written under and its place in that epoch. Only
  the holder of the lease writes, so the names never clash and need no clock.
- A3. Replication is a comparison of how far each node has come in each epoch, five times a
  second, and the sending of what is missing. New events are also sent at once.
- A4. An active node can die with events that nobody else has. When it returns they are
  replicated like any others. They may then arrive after events of later epochs, so the
  projection does not depend on the order of arrival. For each entity the event with the
  highest name decides. A plan that a new holder made up from the road (A8) is marked, and
  gives way to the event of the operator who confirmed it.
- A5. A deletion is final and beats every other event for that entity, later ones too.
  Otherwise an operator could see an incident reappear because somebody at the other site
  edited it without knowing. Entity IDs are therefore never used again. A detector that
  repeats the ID of a closed incident gets no proposal.
- A6. The entities are incidents, plans and operator overrides. Algorithm commands are not
  operator events and are not logged.
- A7. An operator's action does not wait for any other node, nor for the disk. If the disk
  fails, the event is replicated from memory and saved as soon as possible.
- A8. Twelve seconds after it takes control, and every five seconds from then on, the active
  node compares the log with the road, which is right by definition (ADR 0005):
  - A plan or override that no sign holds any more, though all its signs report, is deleted
    from the log, with an alarm for whatever the operator has not been told yet. A field
    processor that lost both sites for long enough does this. Only reports count that come
    11 s or more after the last command that could change them: it is valid for 10 s.
  - A claim or override that the log does not know is added to the log. Its event was lost
    with the node that wrote it. For an override there is an alarm, as somebody may have
    released it.
  - After a takeover, the operator is told once which signs do not hold the plan they
    should, or still hold one that was cleared. This replaces spec 003, A19.
- A9. "Caught up" means that the node has everything that each of the other nodes had when
  it was asked, and has processed it. A node that does not answer is waited for, for 10 s at
  most. After that there is nobody to catch up with, and a site that is alone must be able to
  start.
- A10. A node counts as returning when it starts, when it hears a site from which it has
  heard nothing for 10 s, and when it has lacked events it knows of for 2 s, which happens
  if its disk takes nothing. The gate never takes the lease from a node that holds it. If one
  node of a returning site stays away, the others wait 10 s for it. A failure of the active
  node in that time is a second failure, and control may take that much longer to return.
- A11. An event is tried 3 times, then set aside with an alarm. The count is saved before
  each try, so that an event which kills the process is counted too. The event stays in the
  log and is still passed on.
  What a node has set aside it never tries again, not even to repair a difference (A13).
  Nodes that have set aside different events do not compare their projections: the alarm has
  been raised already.
- A12. An event of a kind that this release does not know is not a bad event. It is kept,
  takes part in the comparison and is understood after the upgrade.
- A13. Every 5 s the active node sends a hash per corridor, with how far its log went. A node
  whose log is just as far, and whose hash differs, raises an alarm and asks for that
  corridor. The active node rebuilds the corridor from its own log before it answers, so
  damage at the active node is not copied. The hash is FNV-1a, which finds accidents and not
  attacks.
- A14. A planned handover names a site. The active node refuses unless a node there is ready.
  It then accepts no more commands, waits until that node has the whole log, and releases the
  lease. If that takes more than 500 ms it stays in control and says so. Nodes at
  other sites leave the lease alone for 1 s, so that the chosen site gets it. If the chosen
  site does not take it in that second, another one may, and there is no alarm for that.
- A15. The release names the chosen site in the lease store, in the same transaction, so
  every node learns it from there.
- A16. INV-29 asks for a run against the previous release's binaries. There is no previous
  release. The harness instead changes messages on the wire: to and from a node of the
  previous release it removes every field that is not in a frozen copy of the schema, and
  from a node of the next release it adds fields that nobody knows. The frozen copy is an
  earlier state of this milestone's schema, which lacks four fields. A field processor of
  that release cannot report a refusal that comes after its answer, and the checker for
  INV-14 allows for that. The event log is new in this milestone, so its frozen schema is
  the present one, and **no run mixes different releases of the log**. That a node keeps
  fields and kinds of event it does not know is shown by unit tests only (AC1, A12).
  **INV-29 is met in part only**, until there are two releases.
- A18. A report carries a random number that marks the start of the field processor. Reports
  of one start are put in order however late they come. Between two starts the rule of
  spec 001 stays: after 12 s of silence a site believes whatever comes, because the field
  processor may have been replaced. This field is an addition to `StateReport`.
- A17. A new kind of event may be written only by a release whose predecessor can carry it,
  as with database migrations: first expand, then contract.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-01, 02, 04 | A handover releases the lease after it stops commanding |
| INV-21 | Live state still comes from reports only; the log never sets it |
| INV-22 | Deletions are final |
| INV-23 | Projections are equal once replication has settled |
| INV-24 | A returning node waits |
| INV-25 | Bad events are set aside |
| INV-26, 27 | The gate and the log do not slow a takeover |
| INV-28 | A planned handover takes less than a second |
| INV-29 | Messages survive the previous and the next release, in part (A16) |

## Acceptance criteria

- [x] AC1 (INV-22, INV-23): the projection is the same whatever order events arrive in,
  however often, and a deleted entity stays deleted. Property test.
  Test: `core inv_22_*`, `core inv_23_*`.
- [x] AC2 (INV-22): an incident is closed at one site during a partition and edited in the
  events the other site still has. After healing it is gone everywhere.
  Test: `sim inv_22_a_closed_incident_does_not_come_back_after_a_partition`, and the `INV-22` checker.
- [x] AC3 (INV-23): at the end of every simulation run all nodes have equal hashes, and they
  match a reference worked out from the history alone.
  Test: the `INV-23` checker over every random run (`sim random_runs_keep_every_invariant`).
- [x] AC4 (INV-23): a damaged projection, at the standby or at the active node, is repaired
  within 15 s, with an alarm. Without damage there is never such an alarm.
  Test: `sim inv_23_a_damaged_projection_is_repaired`, and the `INV-23` checker.
- [x] AC5 (INV-24): a node restarted behind the log takes no lease and answers no operator
  until it has what the others had when it started. The same goes for a node that hears
  another site again, or cannot save events. A node alone starts after 10 s.
  Test: `sim inv_24_*`, `core inv_24_*`, and the `INV-24` checker.
- [x] AC6 (INV-25): a malformed event reaches all nodes. Each sets it aside after 3 tries,
  goes on with later events, and raises an alarm.
  Test: `sim inv_25_a_malformed_event_is_set_aside`.
- [x] AC7 (INV-25): an event that kills the process does so 3 times at most on each node,
  restarts included, and also if it does no harm on the active node.
  Test: `sim inv_25_an_event_that_kills_*`, `core inv_25_the_repair_does_not_bring_back_what_was_set_aside`, and the `INV-25` checker.
- [x] AC8 (INV-28): in 100 handovers the time without control is under 1 s, and the new
  holder is at the chosen site.
  Test: `sim inv_28_a_hundred_planned_handovers`, `sim inv_28_the_new_holder_knows_everything_at_once`.
- [x] AC9 (INV-02, INV-28): a handover to a site that is unreachable or behind does not take
  place and control goes on.
  Test: `sim inv_28_no_handover_to_a_site_that_is_gone_or_behind`, and the scenario `handover-called-off`.
- [x] AC10 (INV-22, ADR 0008): after the loss of the active site the new holder shows the
  plans in force, tells which signs lack theirs, records claims whose events were lost, and
  drops plans that never reached the road. No plan shrinks or disappears without an alarm.
  Test: `sim inv_22_the_next_site_knows_what_the_lost_site_wanted`, `sim inv_22_the_log_follows_the_road_after_a_site_is_lost`, `sim adr_0008_the_real_plan_comes_back_with_the_lost_site`, and the `INV-19`, `event-log` and `log-and-road` checkers.
- [x] AC11 (INV-29, in part): the scenario and random suites pass with each site, and the
  field processors, at the previous or next release in turn. This covers the field protocol,
  not the event log (A16).
  Test: `sim inv_29_every_mix_of_releases_works_together`, and `just sim`.
- [x] AC12 (INV-29, in part): a test fails if a message in the frozen schema loses a field,
  or if a field changes number, type or meaning of its number.
  Test: `proto` tests in `compatible.rs`.
- [x] AC13 (INV-26, INV-27): the scenario suite of spec 002 still passes with its limits.
  Test: `sim inv_26_27_every_scenario_ends_as_it_should`.
- [x] AC14 (INV-01, INV-02, INV-04): the lease property tests still pass with handovers mixed
  in.
  Test: `lease` property tests.

## Plan

1. `proto`: event log and peer messages, checks, frozen schema.
2. `lease`: candidate gate, release to a site.
3. `core`: log, projection, bad events, replication, readiness, drift.
4. `core`: operator actions write events; takeover and comparison with the road; handover.
5. `sim`: node disks, peer messages, checkers, scenarios, random steps.
6. `sim`: mixed versions.

## Handoff

- **Merged** into `main` with pull request 5, as 71d18b4.
- **Done:** all plan steps, and the fixes from the review by a fresh agent. `just check` and
  `just sim` pass.
- **Next:** a run against the binaries of the previous release (A16), once there is one.
- **Left open by the review:** every tick of the active node looks at all plans, deleted ones
  included, and the log is never trimmed. Both are for the profiling after M17.
- **Failing:** nothing.
- **Blocked:** nothing. INV-29 can be met in part only (A16).
