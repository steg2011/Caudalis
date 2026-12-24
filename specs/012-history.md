# Spec 012: History and audit log

- Branch: `m12/history`
- Status: In progress
- ADRs relied on: 0007, 0008, 0010, 0011

## Goal

Afterwards somebody can tell what was on the road, who decided it and what was measured. Each
site writes three things to a TimescaleDB of its own: the operator events and an audit log, what
every sign showed, and what the detectors counted. ADR 0008 asks for a history that is only added
to at each site and is merged by event ID.

None of this is in the control path. A database that is slow, full or gone costs history at worst,
and of operator events and the audit log not even that.

## Out of scope

- Any use of history by control algorithms.
- A field processor that keeps what it could not send while no site was reachable (M15).
- Metrics and traces (M16).
- Replication, failover and backup of the databases (spec 011, A3).
- Attempts to log in that failed. They are in the journal of the node.

## Assumptions

- A1. Each site has a history database of its own, apart from that of the configuration. It may be
  on the same server. Every node of the site writes everything it knows there, and the database
  drops what it has already. So there is no writer to choose or to replace.
- A2. Histories are merged when they are read. `caudalis history` asks both databases and takes
  each ID once. Nothing is copied between sites. If one of them does not answer, it says so and
  shows the rest. Two entries with the same ID and different content are both shown, with a
  warning: that should never happen.
- A3. IDs: an operator event has its epoch and index (ADR 0008). A measurement has its station and
  round. What a sign shows has the field processor, its start and a count from it. An audit entry
  has the node, its start and a count from it.
- A4. Operator events go to the database from the node's own event log, which is never trimmed. So
  after any outage the node goes on where the database ends. They are stored byte for byte beside
  the columns made from them, so that what an operator confirmed can be proved (ADR 0007).
- A5. The audit log has what operators or nodes did and the event log does not have: the start of
  a node, with its release and whether it is of a lab (ADR 0010); control taken and ended;
  a handover asked for, by whom, and whether it was refused; every alarm; every version of the
  road taken. A node keeps it in a file until the database has it. The file holds at most 16 MiB.
  After that the newest entries are dropped, counted and logged.
- A6. Measurements and what signs showed wait in memory while the database is away, at most
  500,000 of them. That is about a quarter of an hour of 5,000 stations. The oldest go first, and
  they are counted. The other site usually has them.
- A7. A field processor tells when what a sign shows changes, by its own clock, with the slot that
  decided it and the last command. It goes with the measurements and is lost with them if no site
  can be reached. The state report stays the only source of live state (INV-21).
- A8. Only measurements are ever deleted. **Provisional:** after 90 days, which
  `caudalis history keep DAYS` changes. No document gives a time. After 7 days they are
  compressed. Both use functions under the Timescale License, which is free of charge unless the
  database itself is sold as a service.
- A9. A time that is more than an hour ahead of the node's clock, or more than 400 days behind, is
  a wrong clock. Such a measurement is dropped and counted. What a sign showed is kept with the
  time at which the node heard of it, and marked.
- A10. The user of a node may add and read, and nothing else. The administrator may change the
  schema and how long measurements are kept.
- A11. History is read by the program `caudalis`. The operator API gets no route for it, because
  no document asks for one and a node should not have to answer long questions.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-18 | What was confirmed is stored as it was. |
| INV-21 | Changes of what signs show go to history only, never to live state. |
| INV-26 | No database can delay control. |
| INV-29 | New fields and messages only. An older field processor sends no changes. |

## Acceptance criteria

- [ ] AC1 (INV-18): Every operator event is in the history of both sites once, byte for byte, with
  who caused it, whichever nodes wrote it, and also if the database was away when it happened.
- [ ] AC2: A handover, a takeover, an alarm, a start and a new version of the road each leave an
  audit entry. One that was made while the database was away survives the end of the program.
- [ ] AC3 (INV-21): What a sign showed can be read afterwards with the time, the slot and the
  command, and equals what the sign itself recorded.
- [ ] AC4: Measurements are stored once each. Those older than the chosen time go, and nothing
  else does.
- [ ] AC5 (INV-26): With the database stopped, hanging or refusing everything, control goes on as
  before, and memory and files stay within their limits.
- [ ] AC6: Reading merges both sites by ID, in the order of time, also if one of them lacks a part
  or does not answer.
- [ ] AC7: A node's user can neither change nor delete anything. The rows of events, of the audit
  log and of signs cannot be changed by anybody without taking the rule away first.
- [ ] AC8: Text or times that Postgres cannot store do not stop what comes after them.
- [ ] AC9 (INV-29): A field processor may speak only for its own signs here too.

## Plan

1. `proto`, `fp-agent`, `gateway`: changes of what signs show.
2. `db`: schema, writing, reading, merging, and tests against TimescaleDB.
3. `node`, `noded`: the audit file and the recorder.
4. `cli`: `caudalis history`; the lab; the review queue.

## Handoff

- **Done:** this spec.
- **Next:** step 1.
- **Failing:** nothing.
- **Blocked:** nothing.
