# Spec 011: Versioned configuration and road model

- Branch: `m11/configuration`
- Status: Done
- ADRs relied on: 0002, 0008, 0011

## Goal

The road, its devices and their wiring become numbered versions in one database. A version
reaches the site that is not in control first and the other site last, and either can go back at
once. A node never needs the database to run.

## Out of scope

- Who hands over, and the one command that does all steps (M14). The steps are here.
- Failover of the database. See A3.
- Editing through the operator API.

## Assumptions

- A1. A version is the text of a `road.conf` (spec 009, A3) as somebody wrote it, with a number,
  a time, an author and a note. It is never changed or deleted. People can compare two versions
  as text, and every release reads it with its own parser.
- A2. ADR 0008 counts users and plan rules as configuration too. Users stay in a file on each
  node, because how operators prove who they are is an open question. The plan rules are a part
  of the release.
- A3. ADR 0008 asks for one writable primary with one-way replication and automated failover. A
  node is given several servers and reads from any that answers, so a replica will do. The
  tool that writes needs the primary. Replication and failover are those of Postgres and of
  whatever supervises it, which no document chooses, so this milestone does not set them up.
  Assignments are numbered. A node remembers the latest that it has heard of for each site, also
  over a restart. It goes by those and not by an older one, because a replica may lag, and the
  status says so.
- A4. `assignment` in the database says for each site which version it is to run, and which one it
  ran before. That is all that staging, activating and reverting change. Version 0 is the
  `road.conf` of each node, which it runs if nothing was assigned.
- A5. The order of ADR 0011 is kept by the tool: `stage` gives a version to the site that is not
  in control. Until that site has control, another version can take the place of a staged one.
  `finish` gives it to the other site, once the first one has control and runs it. `revert`
  undoes the last of these steps at any time, and both sites then have the same version again.
  It goes back one step only: nobody can tell whether an older version would still work. The tool
  asks the nodes who has control. If they do not answer, it refuses to stage or finish, and there
  is no way around that. `revert` never asks. `stage` also gives a site the version again that
  both sites have, for a node that has refused it (A7).
- A6. A node reads its assignment every 2 s and checks a new version completely before it uses any
  of it. It keeps the text on its own disk and starts from there, so the database can be away.
- A7. A node goes back to its last known good version by itself, if it stopped twice while it was
  trying a new one, or refused it. It does not try that version again until somebody assigns it
  anew. A version is good once the node has run with it for 60 s *(config)*. Only the node's own
  running counts: whether the traffic is better is for people to judge. A stop in good order does
  not count, nor does one before the node has read the version, or for a reason that the program
  can tell apart: a broken configuration, event log or key for etcd.
- A8. A sign that an operator or a plan has set must stay reachable until it is released, even if
  a new version does not have it. So a node knows the routes of every version that some node may
  run: its own, that of the other site, and the latest assigned to either site, even if it waits
  with that (A9) or has refused it. When a sign is in none of them any more, the
  node keeps the way to it, also over a restart, until it has evidence that nobody holds it: every
  node runs what it was assigned, the event log is up to date and does not name the sign, and its
  field processor has reported that nothing is set. No version waits for that. The status lists
  these signs. A cabinet that is gone for good stays on that list, which does no harm. An
  operator can release such a sign but not set it again, because other nodes may have forgotten
  the way.
  **Gap:** a node cannot know the way to a sign of a version that it has not heard of. If the database, or its
  replica, does not tell it for long, an operator sets such a sign through another node, and this node
  then takes over, it cannot release the sign until it hears of the version. The nodes would have to tell each other
  what they know, which needs a new field in their messages (seed 28604).
- A8a. For the same reason a device may not be on one field processor in one version and on
  another in the next. The tool refuses that. It has to leave the road with one version and come
  back with a later one. The old way then counts until the sign is free, or until its old field
  processor has been silent for 60 s and neither an operator nor a plan wants the sign to show
  anything. That holds even while another node is away, or a node in repair would keep the sign out
  of use. A node does not refuse a move, because one that was away may have missed the version
  between: for it the later version counts, and the old way is kept like any other.
- A9. A version that only its own site is to run goes live by a handover, whose gate asks for
  evidence (ADR 0011). So a node does not take it if its site is in control, for instance because
  the other site has failed, or if it does not know who is. Everything else a node in control
  takes at once, like any other node: confirmed plans keep their values (INV-18), and open
  proposals are made anew.
- A10. ADR 0011 has a mismatch in shadow block a change of the configuration, but two nodes with
  different roads must differ (006 A12). So the steps of a corridor are compared if the corridor
  is the same in both versions, whatever their numbers. For one that has changed, the gate asks
  instead that the node has run the algorithm on it beside the active node for as many steps, and
  the status names it, so that whoever hands over knows what nobody compared.
- A11. The field processors on the road model decide who may use a bus (spec 010, A4). A systemd
  unit writes the users again and reloads the bus whenever the node has taken a version. By A8 a
  cabinet that a version leaves out keeps its rights until both sites run that version and nobody
  holds its signs. To lock one out at once, delete it from the file by hand.
- A12. The database client is `tokio-postgres`. It and the SQL are in a crate of their own,
  `crates/db`, as etcd is. Changes of the schema are numbered files, applied by the tool and
  never by a node. A node has a user that can only read.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-15 | Losing the database costs only the editing of the configuration |
| INV-17 | A plan is computed from one version of the road, which it names |
| INV-18 | A new version does not change a confirmed plan |
| INV-30 | The comparison in shadow goes on across versions |

## Acceptance criteria

- [x] AC1: a version that cannot be read, or describes a road that cannot be, is refused by the
  tool and by a node, and the node goes on with what it has. Tests: tool and node.
  Test: `integration inv_15_18_the_road_changes_one_site_after_the_other`, `noded
  a_text_that_cannot_be_read_is_refused`.
- [x] AC2: with a real Postgres: versions get numbers in order, also when two people add one at the
  same time; `stage`, `finish` and `revert` follow A5 and refuse everything else, in any order;
  the user of a node cannot write; a server that hangs does not hide another.
  Test: `integration versions_and_who_runs_them`, `db assignment::tests`.
- [x] AC3 (INV-15): nodes start, run and hand over without the database. What was assigned
  meanwhile is taken when it is back.
  Test: `integration inv_15_18_the_road_changes_one_site_after_the_other`.
- [x] AC4: a node that dies while it tries a version goes back to the last good one as A7 says,
  and tells operators.
  Test: `noded versions::tests`, `integration
  inv_15_18_the_road_changes_one_site_after_the_other`.
- [x] AC5 (INV-17, INV-18): in simulation: versions staged, activated and reverted between
  incidents and outages; no plan changes, and every invariant holds. A sign in use is not lost
  (A8).
  Test: `sim tests/configuration.rs`, `sim random_runs_keep_every_invariant`, `gateway
  inv_18_the_way_to_a_sign_is_kept`, `noded
  inv_18_signs_can_be_reached_after_they_are_gone`, `core course::tests`.
- [x] AC6 (INV-30): the gate opens after a change on one corridor, and stays shut for a mismatch on
  any corridor that is the same.
  Test: `core inv_30_a_corridor_that_has_changed_asks_for_new_evidence`, `sim
  inv_30_the_gate_opens_for_a_new_version`.
- [x] AC7: the status of a node names the version it runs, the one it should run, and why it does
  not.
  Test: `integration inv_15_18_the_road_changes_one_site_after_the_other`.
- [x] AC8: in the lab: a new gantry is staged, activated by a handover and finished; its field
  processor connects without a restart of anything.
  Test: `integration inv_15_18_the_road_changes_one_site_after_the_other`.

## Plan

1. `core`, `control`: compare by corridor, keep the way to a sign in use (AC5, AC6).
2. `db`: connection, schema, versions and assignments (AC2).
3. `node`: the versions on disk, trying and going back (AC1, AC3, AC4).
4. `cli`: the program `caudalis` with `config add, list, show, stage, finish, revert, migrate`.
5. API status, lab and units (AC7, AC8).

## Handoff

- **Merged** into `main` with pull request 12, as 9ebbdc2.
- **Done:** all of the plan, and what two reviews by fresh agents found. Core and simulator now
  share the rules for which version a node runs and knows (`crates/core/src/course.rs`). In the
  simulator each node reads the database or a replica of it that lags behind.
- **Next:** decide A3, replication and failover of the database, and A2.
- **Failing:** nothing known.
- **Blocked:** nothing.
- Not covered: a node that cannot read the database does not hear of a sign that is only in a
  newer version of the other site, and could not release it after a takeover. The status of the
  node shows the older version, and M14 should ask for it before a handover.
- Not covered: a node that was away while a version came and went does not know a sign that only
  that version had. If somebody still holds it, the nodes that ran the version can release it.
- Not simulated: signs that move to another cabinet, and versions that a node refuses. The tests of
  `caudalis-noded` cover both.
- Not covered: a node with a new disk does not know the signs that the others keep the way to.
