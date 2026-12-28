# Review queue

Every milestone merged into `main` without a human review, oldest first. For each: what it
added, the assumptions that need a yes or no, and what to read first. The full list of
assumptions is under the Assumptions heading of each spec; the ones here are those that would
cost most to change later, or that affect what drivers see.

Delete an entry once you have reviewed it.

## Changes to `crates/lease` and to the acceptance of commands

These need your sign-off (CLAUDE.md). Read them before anything else here. Changes to existing protobuf
messages are listed here as well. The last ones carry out ADRs 0013 to 0016. The others each repair a defect
that a failing test proved.

- **The epoch after the lease store has lost its data** (M18 step 1, pull request 21, by the first
  session). It began again at 1, and every cabinet would have refused every command. In
  `crates/lease`: `StoreOp::Acquire` has a field `above`, and the manager remembers the highest
  epoch it knows of. Proved by `inv_04_05_the_epoch_goes_on_after_the_loss_of_the_store`.
- **Epochs whose holder wrote no event** (pull request 22, by the second session). The change above
  learned epochs from the event log only. A node that held the lease and did nothing but probe, or
  run the algorithm, left no event. If it was then lost together with the store's data, its epoch
  was given out again, for other commands. In `crates/lease`: `StoreOutcome::Held` tells the epoch of
  the holder, and the manager remembers it. Proved by
  `inv_04_05_an_epoch_without_events_is_not_given_out_again` (it gave the epochs 1, 2, 3, 4, 1).
- **A late answer of a sign driver** (pull request 25, by the second session). Not the acceptance itself, but
  what the agent then says of a command: it could acknowledge one as applied while the sign showed something else.
  See the entry at the end. Proved by `inv_10_nothing_is_said_of_a_sign_that_is_not_so`.

- **Blank when unknown** (spec 019, ADR 0013). In `crates/fp-agent`: each device has a saved mark that nobody
  knows what it should show, set by the end of the claim hold and by a start with nothing saved. A new command,
  `SHOW_DEFAULT`, takes it away, and passes the same checks of epoch, sequence and expiry as any other. A claim
  of a plan may be blank: it is the weakest claim of the plan slot, and is kept even if the controller refuses
  it, so that a dark sign lights up blank. In `field.proto`, all new and optional: `OutputValue.blank`,
  `Slots.unknown`, `COMMAND_ACTION_SHOW_DEFAULT` and `Welcome.settles_unknown`. Proved by the tests with
  `inv_33` in their name.
- **The gate in the node** (spec 021, ADR 0015). Only messages, all new and optional fields. In `log.proto`:
  `Status.standing` (what a node runs and has found) and `HandoverAsked.overridden`. In `api.proto`:
  `HandOver.override_reason`, `NodeStatus.shadow_steps`, and `ShadowCount.differed` and `blind`.

## Open questions, with provisional defaults

`docs/architecture.md` leaves these open. The code does not decide them. Where it needs a
value it takes one from the configuration.

| Question | What the code does now |
| --- | --- |
| Break-glass procedure to force one site active | Nothing. A site without the other site and the witness stays passive. |
| Who may sign plugins | Nothing. Plugins exist since M7 and are not signed. |
| Operator identity and sessions | A list of names, roles and token hashes in each node's configuration (spec 008, A5). No sessions, no local break-glass accounts. |
| Replication and failover of the database (ADR 0008 asks for both and names no product) | Nothing. A node reads from the first server that answers (spec 011, A3). |
| How many steps must agree before a newer release or road drives the signs (ADR 0011 gives no number) | `shadow-steps` in `node.conf`. Provisional default 360, which is an hour (spec 014, A4, and 021, A6). |
| How long telemetry waits for a site that cannot be reached (no document gives it) | `buffer` in `fp-agent.conf`. Provisional default 60 min (spec 015, A5). |
| How long to keep history (no document gives it) | Measurements 90 days, a provisional default that `caudalis history keep` changes. Everything else for ever (spec 012, A8). |
| Operator UI stack | Out of scope of this run. |

## M0 Scaffold: pull request 1, merged 2026-12-24 as f8f53a1

- **Added:** the workspace, toolchain pin, `just` recipes, lints that enforce CLAUDE.md, CI,
  and the Claude hooks. Edited CLAUDE.md (setup line, read the Handoff first) and README.md.
- **Confirm:** 000 A2 (tools are built from crates.io, not downloaded as binaries).
- **Read first:** `justfile`, `clippy.toml`, `.github/workflows/check.yml`.

## M1 One command end to end: pull request 2, merged 2026-12-24 as c9dc5d2

- **Added:** the field protocol, command acceptance by epoch, sequence and expiry in the
  field processor agent, the gateway, the core's command tracking, and the simulator.
- **Confirm:** 001 A9 (a command nobody acknowledged is not repeated by itself), A10 (a
  restart finishes a command that was interrupted between saving and showing), A3 and A4
  (what counts as an epoch seen).
- **Read first:** `crates/fp-agent/src/acceptance.rs`, then `crates/sim/src/checks.rs`.

## M2 Lease and fencing: pull request 3, merged 2026-12-24 as a6de8c9

- **Added:** the lease manager with self-fencing, a model of a five-member etcd, and the
  outage scenarios.
- **Confirm:** 002 A2 (TTL 2 s, fence 300 ms earlier), A3 (needs `CLOCK_BOOTTIME`), A5 (a
  holder may resume under the same epoch), A7 (assumed etcd tuning).
- **Read first:** `crates/lease/src/manager.rs` and `crates/lease/src/store.rs`.
- **Known limit:** the timings are modelled, not measured. M5 is to measure them.

## M3 Slots, claims and plans: pull request 4, merged 2026-12-24 as 98cbd21

- **Added:** priority slots and claims in the field processor, response plans as pure
  functions over a road model, operator confirmation, and alarms for signs that stop
  following a plan.
- **Confirm:** A12 and A13 (sign choice and speed steps; A16 was decided by ADR 0013), A18 (priorities, speeds and texts are placeholders until the road authority gives a
  table), A5 to A9 (fallback behaviour), A25 (reading state saved by M2).
- **Read first:** `crates/control/src/plan.rs`, then `crates/fp-agent/src/slots.rs`.

## M4 Replication and handover: pull request 5, merged 2026-12-24 as 71d18b4

- **Added:** the operator event log at all four nodes, projections with final deletion, drift
  detection and repair, the readiness gate, setting aside bad events, planned handover, and
  runs in which some machines play another release.
- **Confirm:** 004 A5 (a deletion beats every later edit, and entity IDs are never reused),
  A7 (an operator's action waits for neither the disk nor another node, so losing a node can
  lose its last events), A8 (the road corrects the log), A9 (a node alone starts after 10 s),
  A10 (what counts as returning: a node that hears a site again after 10 s, or cannot keep
  up for 2 s, may not take the lease until it has caught up), A14 (a handover is called off
  after 500 ms).
- **Review found and fixed:** plans that never reached the road were dropped without an alarm;
  a plan made up from the road beat the operator's own event when that came back; a node with
  a full disk stayed ready; repairing a difference could bring back an event that had been set
  aside. The simulator's checkers would not have noticed, and now do.
- **Not met in full:** INV-29 asks for the previous release's binaries. There are none yet, so
  the harness changes messages on the wire (A16).
- **Read first:** `crates/core/src/replica.rs`, `crates/core/src/projection.rs`, then
  `crates/sim/tests/replication.rs`.
- **Known limit:** a node keeps the state of every command of its tenure in memory.

## M5 Integration tier: pull request 6, merged 2026-12-24 as 4dccff7

- **Added:** real hosts for the node and the field processor, the etcd adapter in
  `crates/etcd`, the event log as a file, NATS sessions, and `just integration`: thirteen tests
  against five etcd members and four NATS servers in Docker, with links that can be cut. CI
  runs them.
- **Measured:** control returns 3.9 s after a site loses power and 3.6 s after a node does.
  The limit is 5 s. A planned handover takes 0.4 s. The table is in spec 005.
- **Confirm:** 005 A3 (uptime from `/proc/uptime`), A7 (four separate NATS servers, not a
  cluster), A8 (a session needs a working gateway behind the server), A12 (what is synced to
  disk), A13 (a disk that hangs costs the node the lease), A18 (a node whose own bus server
  stops gives up control after 2.5 s: a new rule that no document has), A20 (an event may not
  exceed 256 KB).
- **Review found and fixed:** one failed read of the uptime clock could leave a node with
  authority for ever; a node whose own NATS server stopped kept control but heard nothing;
  dropped connections went on reconnecting; a long backlog made messages that NATS refuses;
  a damaged length in the log file passed for a torn write.
- **Changed in `lease`:** only a comment and a getter. The etcd adapter no longer revokes a
  lease it did not use, because a late request could have ended a tenure.
- **New dependencies:** `etcd-client` in `etcd`, `async-nats` in `host`, `node` and `fp-agent`,
  `futures-util` in `host`. None in `lease` or `control`.
- **Read first:** `crates/node/src/host.rs`, `crates/etcd/src/lib.rs`, then
  `crates/integration/tests/scenarios.rs`.

## M6 One control algorithm in shadow: pull request 7, merged 2026-12-24 as 4d91657

- **Added:** detector measurements from the field processors to both sites, queue protection
  by speed limits as a pure function, and a comparator. The active node publishes each step
  with its inputs, every other node repeats it and raises an alarm if the result differs.
- **Confirm:** 006 A1 (the algorithm commands nothing, at the active node neither), A2 (its
  thresholds are provisional and need a traffic engineer), A11 (what the gate asks for:
  no mismatch, enough steps compared, and that the node by itself would set the same limits),
  A12 (whether changes of the road model go through the shadow step is not settled).
- **Also fixed:** two faults of M4 that longer simulation runs found (006 A15): what a field
  processor said before a restart, or could not save, was taken for final.
- **To think about:** a release that changes the algorithm on purpose never passes the gate,
  because ADR 0011 allows no override. That needs a decision before the first such release.
- **Read first:** `crates/control/src/speed.rs`, `crates/core/src/shadow.rs`.

## M7 Plugin SDK and a sample driver: pull request 8, merged 2026-12-24 as 9512318

- **Added:** the public contract `caudalis/plugin/v1`, `crates/plugin-sdk` for drivers and for
  integrations that may run only once, `caudalis-conformance` to check a driver in any
  language, the agent's link to driver processes, and `plugins/sample-sign`.
- **Confirm:** 007 A1 (drivers run in the cabinet, over a NATS server there), A3 (the agent
  waits up to 300 ms for a driver, and does nothing else meanwhile), A4 (no answer counts as
  a refusal, and a sign that shows something else is corrected within about a second), A7 (an
  integration gets its lease through its node, not from etcd).
  Also A14 (an acknowledged command can be lost if the power fails within a tenth of a second and
  the controller then refuses it) and A13 (how patiently a sign is corrected that shows the wrong thing, and that refusing
  controllers are asked in turn, one a second, not each of them every second).
- **Review found and fixed:** a driver that started later than the agent left signs dark for good
  and lost an acknowledged command; a status could make the agent undo its own command; a slow
  driver cost the sessions with both sites.
- **Not decided here:** who may sign plugins. Nothing is signed yet.
- **Read first:** `crates/proto/proto/caudalis/plugin/v1/plugin.proto`, then
  `crates/fp-agent/src/driver_link.rs` and `crates/plugin-sdk/src/single.rs`.

## M8 Operator API: pull request 9, merged 2026-12-24 as fc77be2

- **Added:** `crates/api`: HTTP with JSON made from protobuf messages, a WebSocket that sends
  a snapshot and then every change, three roles, and a client. Events now name the operator.
- **Confirm:** 008 A2 (a node not in control refuses and names the site that is, it does not
  pass requests on), A5 (PROVISIONAL identity: a list of names, roles and token hashes in each
  node's configuration), A6 (a new field in the event log), A13 (a browser cannot sign in to
  the WebSocket yet), A16 (limits on what an override may be, for example 200 km/h), A17.
- **Read first:** `crates/proto/proto/caudalis/api/v1/api.proto`, then
  `crates/api/src/routes.rs`.

## M9 Programs, units, health and a lab in Docker: pull request 10, merged 2026-12-24 as c2d13f2

- **Added:** the programs `caudalis-node` and `caudalis-fp-agent` with their configuration files,
  `/healthz` and `/readyz`, the systemd watchdog, units and Quadlet files in `deploy/`, a lab of
  two sites, a witness and two cabinets (`just lab`), and a mark in the lease store that keeps
  nodes of a lab, or of another network, from its leases.
- **Confirm:** 009 A2 (a text format of our own for configuration), A5 (a program that hangs for
  10 s is restarted), A7 and A8 (the mark), A9 (images need a signature. The key and the
  registry are placeholders, because who may sign is open), A12 (limits for times).
- **Read first:** `deploy/README.md`, then `crates/etcd/src/lib.rs` for the mark.

## M10 Identities, TLS and scoped credentials: pull request 11, merged 2026-12-24 as 6f6819c

- **Added:** TLS 1.3 on every bus, to etcd and for the operator API; a certificate for every
  program; rights on each bus that our programs write from the configuration (`bus-users`);
  `scripts/dev-ca.sh`; the lab with TLS everywhere.
- **Confirm:** 010 A2 (every site's authority is trusted for every identity, so one that is
  stolen can speak as anybody), A5 (no revocation lists: whoever leaves the configuration loses
  the rights, once the bus reloads), A7 (`no-tls` exists, for labs), A9 (whoever has an etcd
  certificate may do everything there), A12 (`ring`, without post-quantum key exchange).
- **Read first:** `deploy/README.md` under Certificates, then `crates/host/src/tls.rs` and
  `crates/integration/tests/tls.rs`.

## M11 Versioned configuration: pull request 12, merged 2026-12-24 as 9ebbdc2

- **Added:** numbered versions of the road in Postgres (`crates/db`); the administrator's program
  `caudalis` with `config add, list, show, stage, finish, revert, migrate`; nodes that follow the
  database, keep their own copy and go back to the last version that worked; a unit that tells
  the bus about new field processors; the database and a third cabinet in the lab.
- **Confirm:** 011 A2 (users and plan rules are not versioned yet, though ADR 0008 lists them), A3
  (nobody has chosen replication and failover of the database), A5 (`stage` and `finish` need a
  node in control that answers, with no way around), A7 (back after two stops within 60 s), A8 (nodes
  keep the way to a sign that left the road until they know that nobody holds it), A8a (a device
  moves to another field processor only by way of a version without it), A9 (a staged version does
  not go live because the other site failed), A10 (what the gate asks of a corridor that has
  changed).
- **Reviews found and fixed:** two rounds. Mostly signs that a node could no longer release after it
  was away, waited with a version, or read a server of the database that lagged behind.
- **Read first:** `deploy/README.md` under Versions of the road, then `crates/core/src/course.rs`,
  `crates/noded/src/versions.rs` and `crates/db/src/assignment.rs`.

## M12 History and audit log: pull request 13, merged 2026-12-24 as bcd7044

- **Added:** a TimescaleDB at each site with the operator events, an audit log, what every sign
  showed with its reason, and the measurements; a recorder in each node on a thread of its own;
  `caudalis history events, sign, station, keep, migrate`, which merges both sites when it reads;
  a new field with changes of signs in the messages of the field processors.
- **Confirm:** 012 A1 and A2 (two separate histories that are merged only when somebody reads them),
  A5 (what is in the audit log, and that it drops the newest entries after 16 MiB without a
  database), A6 (measurements wait in memory only), A8 (**90 days**, and the Timescale License,
  which is not an open source license), A9 (what counts as a wrong clock), A11 (history is not
  in the operator API).
- **Read first:** `crates/db/src/history/`, then `crates/noded/src/recorder.rs`.

## M13 Availability probe: pull request 14, merged 2026-12-24 as 3a4613d

- **Added:** a canary, which is a sign on no road; `POST /v1/probe` and the role `probe` in the
  operator API; the program `caudalis-probe`, one at each site, with a report of every day and every
  interruption; its unit and its place in the lab, whose test now reads the reports.
- **Confirm:** 013 A1 (a machine of its own), A2 and A3 (what the canary is, and that a probe sets
  the algorithm slot, so that the event log does not grow), A4 (**900 ms**, and one way is enough),
  A5 (**planned work and a broken canary count as interruptions**), A8 (the new role), A9 (two
  reports, which nobody adds up, and **a cut between the sites counts at the site without control**).
  Two existing messages have a new optional field, which CLAUDE.md has you sign off:
  `CommandAck.via_site` and `Telemetry.sent_at_ms`.
- **Read first:** `crates/probe/src/report.rs`, then `probe` in `crates/core/src/site.rs`.

## M14 Admin CLI: pull request 15, merged 2026-12-24 as ebd22d9

- **Added:** `caudalis status`, `caudalis handover SITE` and `caudalis upgrade`, with the gate of
  ADR 0011; the lab command `play upgrade`, and a lab test that plays an upgrade and the way back.
- **Confirm:** 014 A4 (**360 steps, an hour, before anything newer may drive the road**; the number
  is provisional), A5 (rounds without any measurement count as agreement, because no detector can
  be connected yet), A6 (the way back needs only one node that is ready, and the monthly swap an answer
  from every node), A11 (no new road while two releases run), A7
  (**the gate is in the program and not in the node**: a supervisor who calls the API directly goes
  around it), A9 (nothing enforces the soak period).
- **Review found and fixed:** the gate compared the numbers of road versions and not when they were
  assigned, ignored a node that did not answer, and let a node through that was deaf to its detectors.
- **Read first:** `crates/cli/src/gate.rs`, then "Upgrades" in `deploy/README.md`.

## M15 Field processor hardening: pull request 16, merged 2026-12-24 as 28a87f2

- **Added:** the time without a site is counted over restarts, so that an agent that restarts again
  and again still clears the algorithm slot; an hour of telemetry in memory for a site that cannot
  be reached; `caudalis-fp-agent signs` and `maintain` for somebody at the cabinet; `just arm`, which
  builds the programs of a cabinet for ARM64 and runs their tests in an emulator, also in CI.
- **Confirm:** 015 A1 (how the time over a restart is counted; **an agent that restarts every few
  seconds holds claims for up to 205 s instead of 60 s**), A7 (after an outage new measurements wait
  behind the old ones, for seconds as a rule and 2 minutes at worst), A3 (**whoever is root at the cabinet
  may take a sign over**, there is no other check, and only a log says who it was), A5 (**an hour** and
  8 MiB, in memory, so a restart loses it).
- **Read first:** "At a cabinet" in `deploy/README.md`, then `crates/fp-agent/src/cabinet.rs` and
  `outbox.rs`.

## M16 Metrics and logs: pull request 17, merged 2026-12-24 as 4838ad7

- **Added:** a page of metrics at each node, agent and probe; the name of the program in every line
  of a log; three lines that tell the way of a command, with who asked for it; a warning before a
  certificate expires; a table of what is worth an alert in `deploy/README.md`.
- **Confirm:** 016 A1 (the format is written by our own code), A2 (no metric names a sign or a plan),
  A5 (an operator's name is in the log for each command), A7 (the warning comes **14 days** before,
  and only for certificates of our own programs), A9 (whoever reaches the address can read the page).
  The limits in the table are my guesses. Nobody has watched a real installation yet.
- **Read first:** `crates/node/src/metrics.rs`, then "Metrics" in `deploy/README.md`.

## M17 Runbooks: pull request 18, merged 2026-12-24 as 1ea15d8

- **Added:** `docs/runbooks/`, one page for each thing that goes wrong or is done on purpose, and a
  test that every alarm is explained there, that every name of a metric, command, file and test exists,
  and that each procedure says which test has played it, or that nobody has.
- **Confirm:** 017 A1 to A4. **Several procedures have never been tried** (they say so): replacing
  members of the lease store with `--force-new-cluster` and restoring a database are among them. Try
  them on a test installation before somebody needs them.
- **Read first:** `docs/runbooks/README.md`, then `nobody-in-control.md`.
- **Review found and fixed:** steps that would have failed in an outage: adding members back to the lease
  store, a diagnosis that needed the quorum whose loss it was for, a change of authority that would have
  stopped the lease store, and nothing at all about the loss of both sites.

## The first handover: pull request 19, merged 2026-12-24 as d1ad721

- **Added:** `docs/handover.md`, for whoever takes the repository over.

## The lab waits for its database: pull request 20, merged 2026-12-24 as d651503

- **Fixed:** the health check of the lab's database asked the socket, where a server answers that only
  prepares the database. A lab test failed once in CI because of it. Only the lab changes.

## M18 Strengthening, step 1: pull request 21, merged 2026-12-24 as 77cefcc

- **Added:** a node that asks for the lease names the highest epoch that it knows, and the store
  never gives out one that is not higher. So a lease store that has lost its data no longer locks every cabinet
  out. A new alarm, `epoch_refused`, for when a cabinet knows a higher one all the same.
- **Confirm:** 018 A4 and A5. It changes `crates/lease`: see the top of this file.
- **Read first:** `StoreOp::Acquire` in `crates/lease/src/store.rs`, then `on_ack` in `crates/core/src/site.rs`.

## Epochs that nobody wrote down: pull request 22, merged 2026-12-25 as c3f582d

- **Fixed:** the second change at the top of this file. The same for the leases of plugins, in
  `crates/node`: the SDK has systems outside compare a plugin's epoch, which began again at 1 after a loss.
- **Left:** if every node restarts and the store has lost its data as well, an epoch without events
  is still not known to anybody but the cabinets. The alarm `epoch_refused` tells of it.
  The same goes for an epoch that was given out less than 150 ms before the loss, if its holder is lost too:
  the others read the store that often.
- **Read first:** `StoreOutcome::Held` in `crates/lease/src/store.rs`, then `crates/node/src/plugin_lease.rs`.

## M18 Strengthening, step 3, the storm: pull request 23, merged 2026-12-25 as 2f32adc

- **Fixed:** 5,000 field processors that came back at once kept a bus server busy with connections that they
  had given up already. Before, the last was connected after 23 s, or never if the server had less to spare.
  Now it takes 4 s. The session gives a new connection 2 s, then 4 s, then 8 s, and nothing shortens that any more. An
  established session is still over after 2 s of silence, and the first try of the other server comes as soon as before.
- **Added:** `just storm`.
- **Confirm:** that TLS starts with X25519 instead of P-384 (`provider` in `crates/host/src/tls.rs`). Both are still
  allowed. It nearly halves the work of the bus server for each connection. And `timeout: 10` for TLS in
  `deploy/config/nats.conf`, by default 2 s: somebody who opens connections and says nothing can hold
  each for longer.
- **Read first:** `patience` in `crates/fp-agent/src/session.rs`, and "The storm, measured" in spec 018.
- **Left:** the NATS client reads all that the system trusts for every connection, though it is not used. That is a few
  milliseconds of a cabinet's time, and a system whose list cannot be read could not connect at all.

## M18 Strengthening, step 4, the profile: pull request 24, merged 2026-12-25 as 5e554e0

- **Fixed:** each tick of the node in control looked at every command of its tenure and at every plan and
  override that was ever deleted. After some 4 million commands of the algorithm a tick would have
  taken longer than the time between two. It could not have shown before the algorithm sets limits
  by itself.
- **Confirm:** a node forgets commands of the algorithm that are settled, but for the last 1,000. The API then
  answers "not sent" for them. Those of operators and plans are kept until the tenure ends.
- **Read first:** `forget` and `expire` in `crates/core/src/commands.rs`, then "The profile" in spec 018.

## Late answers of a sign driver: pull request 25, merged 2026-12-25 as 7b8fdbb

- **Fixed:** while a driver hung, the answer to an old correction could count for a newer command. The agent then took
  the sign to be right, for up to about a second, and would have acknowledged a command for it without asking.
  There were two ways to this. Both need a driver that hangs for longer than 0.3 s while it corrects a sign, and a
  command for the same sign at that moment.
- **Why no test saw it:** the test of the link did not tell it what the agent wants after a failure, as the agent
  does, and looked only at how things end. Now it does both, after every step.
- **Read first:** `on_answer` in `crates/fp-agent/src/driver_link.rs`.

## Members of the lease store that do not answer: pull request 26, merged 2026-12-25 as 1e8381d

- **Added:** the metric `caudalis_lease_store_answers`, for each member at each node. The lease manager asks only
  until one member answers, so nobody noticed that the others were gone until the last spare was. Each node reads
  the lease from each member every 5 s for it. Nothing decides by it.
- **Confirm:** that a metric is enough. It could be an alarm for operators too, but they can do nothing about it.
- **Read first:** `crates/node/src/members.rs`.

## The audit, and M18 step 2, the matrix: pull request 27, merged 2026-12-25 as 7ae2785

- **Added:** `docs/audit.md`, with a verdict on the test of every invariant, and `docs/coverage.md`, the list of all
  tests for each, which a test keeps up to date. 119 lines were broken on purpose. 11 breaks went unnoticed or hung a
  test, and are noticed now. No code of a program changed in this pull request, only tests.
- **Confirm:** INV-13 and INV-29 do not say what the code can do (findings 5 and 6). Either the rule or the code has to
  change, and that is for you.
- **Read first:** the table and the findings in `docs/audit.md`.

## M18 step 5, many seeds: pull request 28, merged 2026-12-25 as 89c7365

- **Fixed:** for the moment in which nodes know different versions of the road, one gateway could refuse a command that
  another had passed on, and a node could keep a sign for ever that its neighbour had forgotten. "The seeds" in
  spec 018 has both.
- **Confirm:** a node now passes on to the other node of its site what a cabinet says of a sign that it does not know
  itself. The other one checks it. One of the previous release does not, so while a site is being upgraded, a cabinet
  that somebody has broken into could speak for a sign that only the older node knows.
- **Read first:** `relay_report` and `filter_report` in `crates/gateway/src/lib.rs`, and `on_ack` in
  `crates/core/src/commands.rs`.

## Longer runs of the simulator: pull request 29, merged 2026-12-25 as b152c0a

- **Changed:** only the simulator and its checkers. 40,000 seeds, 105,600 runs, found three things more. "The seeds" in
  spec 018 has them.
- **Decide:** whether nodes should tell each other which versions of the road they have heard of. That closes the gap in
  011 A8, and needs a new optional field in a message between nodes, for which CLAUDE.md asks for your sign-off.
- **Read first:** `look_for_lost_signs` in `crates/sim/src/world.rs`, which does not report that gap any more.

## Blank when unknown, spec 019: pull request 33

- **Added:** ADR 0013. A sign is blank, and not at its default, when it comes back into a plan that skipped it,
  when the claim hold has run out, and when its field processor starts with nothing saved. INV-13 and INV-16 are
  changed as the ADR directs, and INV-33 is new.
- **Confirm:** 019 A2 (only the site in control lets a sign show its default again, after it has compared its log
  with the road), A6 (a sign that lost its part of a plan is blank as well), A9 (what happens with a site of the
  release before).
- **Confirm:** how INV-13 is read. The step is measured across blank signs, from one lit sign to the next. If a
  sign has lost its part of a plan, that plan is no longer fully acknowledged, so the hole that it leaves is
  reported by an alarm and is not a breach.
- **Confirm:** 019 A11, a gap that is left. An earlier plan holds a speed sign, and a later plan skipped it because
  it was dark. When it comes back it shows the earlier plan's limit, which can be more than one step above the
  later plan's next one. The operator gets the alarm. Blank would close the gap for speeds, but the same rule
  would take away a closed lane or a text that the earlier plan still wants.
- **Confirm:** 019 A10, a change to how proposals are worked out: next to a plan that skipped a sign, the limit on
  that sign can be lower than the table of responses says.
- **Confirm:** 019 A13 and A14, found when limits by place (spec 031) met blank signs: a new plan lights a blank sign at
  which its limit is back to normal. Before that, traffic could meet 40 straight after 70.
- **Read first:** `crates/core/src/site/blank.rs`, then `change` and `on_connect` in `crates/fp-agent/src/agent.rs`.

## The timers, spec 020: pull request 38

- **Changed:** the defaults that ADR 0016 decides. Algorithm hold 60 s (it was 20), plan timeout 5 s (it was 3),
  claim hold 60 s as before. They are no longer called provisional.
- **Confirm:** 020 A1. An algorithm's value and the claims now go at the same moment, so nobody ever sees the
  fallback of a sign, unless `algorithm-timeout` is set shorter than `claim-hold`.
- **Read first:** `inv_16_33_everything_is_held_for_a_minute` in `crates/sim/tests/plans.rs`.

## The gate in the node, spec 021: pull request 39

- **Added:** ADR 0015. The node in control asks the gate of ADR 0011 itself, so nobody goes around it through the
  API. `caudalis handover SITE --override REASON` goes past different results, once. The audit log has who, when,
  why, both releases and the corridors.
- **Confirm:** 021 A4 (what an override does not cover), A3 (the way back is never shut, also to a node that does
  not say what it runs), A8 (the node hands over to an equal site while a node there is silent, and only `caudalis`
  minds), A9 (refused tries are recorded).
- **Confirm:** until spec 026 brings roles, any supervisor may override.
- **Read first:** `crates/core/src/gate.rs`, then `hand_over` in `crates/core/src/site.rs`.

## The South Eastern Freeway, step 1 of spec 030, the data and the road: pull request 34, merged 2026-12-25 as b33bd19

- **Added:** `data/sef/`: cuts of six public datasets with their licences, the scripts that fetch them and make a road
  version from them, and golden plans for five incidents. No program changed.
- **Confirm:** the download of dataset 2594. No page links to it: `data/sef/NOTICE.md`, "How dataset 2594 was found".
- **Confirm:** 030 A4 (a left sign and a median sign are one device), A5 (3 lanes where the dataset does not say, and which
  two where it says 2), A6 (normal limits of 100 and 90), A8 (where the made-up message signs are).
- **Decide:** "What the road model cannot say" in spec 030. A real road has several normal limits, and the planner has
  no largest or smallest distance: in the Heysen Tunnels a merge arrow stands 60 m before the closed lane.
- **Read first:** `data/sef/NOTICE.md`, then `data/sef/golden/`.

## The South Eastern Freeway, step 2 of spec 030, the simulator: pull request 35, merged 2026-12-25 as fadd5d4

- **Added:** `WorldConfig::sef` and `run_sef_seed` in `crates/sim`, and the freeway in `just sim`. Known seeds of the other
  runs mean what they did. No code of a program changed.
- **Confirm:** 030 A14 (the invented roads stay beside it), A15 (the simulator depends on `caudalis-noded`).
- **Read first:** `crates/sim/src/sef.rs`.

## The South Eastern Freeway, step 3 of spec 030, the lab: pull request 36

- **Added:** the lab runs on the freeway, with files that `data/sef/build.py` makes. `just lab-test` plays the same outages
  as before on signs of the freeway. No code of a program changed.
- **Confirm:** 030 A10 (three made-up cabinets, two of them with about 50 signs each) and A16.
- **Read first:** `deploy/lab/road.conf` and the names at the top of `crates/integration/tests/compose.rs`.

## The road model, spec 031: limits by place, a largest distance, ramps and static signs: pull request 37

- **Added:** four optional lines of a road file: `limit`, `max-distance`, `joins` and `static`. A road without them does what
  it did, with the same digest. The planner, queue protection and the check of INV-13 in the simulator changed.
- **Confirm:** 031 A4. The distance decides whether speed signs respond at all. Once one does, the limit goes on rising
  step by step beyond that distance, because INV-13 forbids 110 straight before 40.
- **Confirm:** 5 km as the largest distance on the freeway. It is PROVISIONAL (031 A5).
- **Decided** by the owner on 25 December 2026: lane-use signs keep to the largest distance too, and message signs do not (032 A1).
- **Decide:** whether an incident on the carriageway should close the lane-use sign of a ramp (031 A8), and what one on an
  exit ramp does to the carriageway (031 A9).
- **Known limit:** queue protection works on one corridor at a time. A queue just after the Crafers ramp sets 60 on the
  carriageway, and `VSS-170` on the ramp, 242 m before that sign, goes on showing 90.
- **Before an upgrade:** a release older than this one refuses a road file with the new lines (031 A11).
- **Read first:** `Respond` in `crates/control/src/plan.rs`, then `crates/control/tests/zones.rs`.

## Warnings that an operator can override, spec 032: pull request 40

- **Added:** a proposal says what the road has no signs for: too few speed signs to come down by 20 km/h each, a ramp
  that joins too fast, a blocked lane that no sign closes. It is confirmed only with a reason, which everybody sees as
  an alarm. `GET /v1/road` and the working of a proposal, for the operator interface.
- **Changed:** the limit at an incident is 40 km/h whenever a lane is blocked (032 A2), also for breakdowns and roadworks,
  which had 60. Lane-use signs keep to the largest distance (032 A1).
- **Confirm:** 032 A3, when each warning is given. On the freeway most incidents have at least one, because six of the
  nine ramps have no speed sign. A warning that always comes is soon ignored.
- **Known limit:** `VSS-170` stands 29 m after the place where the limit on the Crafers ramp rises from 60 to 90. The
  planner takes it that traffic does 90 there and warns, although nobody can reach that in 29 m.
- **No existing message of `crates/proto` changed.** The override is in the audit log as an alarm.
- **Read first:** `signs_end` in `crates/control/src/plan.rs`, then `crates/control/tests/zones.rs`.

## The operator interface and a demonstration, spec 028: pull request 41

- **Added:** `ui/`, in TypeScript with React and MapLibre (ADR 0016), and `crates/demo`, which runs the simulator in real time
  behind the operator API. `just demo` starts both.
- **Changed:** `ApiConfig::pages` lets a program serve files without a token. `caudalis-node` serves none.
- **Decide:** how early a lane closes. See the entry for spec 033 below.
- **Decide:** the street map comes from OpenStreetMap over the Internet (028 A5). A control room needs its own.
- **Confirm:** 028 A8. The switches that make a sign fail take no token, and exist in the demonstration only.
- **Read first:** `crates/demo/src/site.rs`, then `ui/src/App.tsx`.

## Speeds over lanes, spec 033 and ADR 0018: pull request 42

- **Corrected** by the owner on 26 December 2026: a lane-use sign is a variable speed sign over one lane. With the left lane
  blocked, the nearest gantry has a cross, 40 and 40, and the one before it merge right, 60 and 60.
- **Decided** by the owner: the change to what a field processor accepts and in which order claims win (INV-11, ADR 0018),
  and that a lane-use sign usually shows the normal limit of its place.
- **Changed in `crates/fp-agent`, signed off:** a lane-use sign takes a speed, and closed beats an arrow, which beats the
  lowest speed, which beats open.
- **Decide:** a least distance between two steps (033 A9). Every gantry is a step now. Towards Adelaide in the Heysen Tunnels
  that takes traffic from 90 to 40 in 141 m, and the arrow is 68 m before the cross. A traffic engineer has to say
  how much is needed.
- **Confirm:** 033 A3. From the first cross up to the incident, the limit stays that of the incident.
- **Confirm:** 033 A4. Where one sign of a gantry is dark, the slow-down begins one gantry earlier.
- **Before an upgrade:** field processors first. An earlier one refuses a speed over a lane.
- **Read first:** `strongest` in `crates/fp-agent/src/slots.rs`, `Respond` in `crates/control/src/plan.rs`, then
  `crates/control/tests/lanes.rs`.

## A sign that refused its saved value at a restart: pull request 43

- **Bug that was on `main`, found by the random runs of spec 034:** a field processor whose disk is behind stops
  and starts again, and the sign refuses at that moment the value that the disk names. The agent took it that the sign showed it
  already. It never asked again and reported the wrong value.
- **Changed in `crates/fp-agent`:** `restore` in `agent.rs` forgets what the disk says a sign shows if the sign has just refused
  exactly that. What commands are accepted has not changed.
- **Changed in the checker of the simulator:** a command that may have been carried out before a crash is settled by what
  the field processor reports, also if another plan has set the sign since.

## Plans and signs changed by hand, and management pages, spec 034: pull request 44

- **Added:** an operator changes a plan before it is confirmed or while it is in force: other lanes, the limit at the incident,
  where it begins, and each sign. The new plan is sent whole, and the one before it is cleared only when every sign has
  confirmed. Two alarms belong to it: `plan_replaced` and `change_incomplete`.
- **Added:** `POST /v1/adjustments`, `GET /v1/plans/{plan}/adjustments`, `GET /v1/cabinets` and `GET /v1/nodes`. No existing message
  changed.
- **Confirm:** an operator may go past a drop of 20 km/h (INV-13) by hand. The proposal warns of it, and takes a reason that goes to the
  audit log.
- **Confirm:** an operator's override outranks every plan and algorithm, but not somebody who works at the cabinet (INV-10).
- **Confirm:** if a sign does not confirm the change in time, both plans stay in force, with an alarm. The stricter one
  shows. The operator ends one of them.
- **The demonstration only:** its operator is a supervisor, so that the handover can be tried, and its switches take no token.
- **Read first:** `crates/core/src/site/change.rs`, then `crates/control/src/adjust.rs` and `ui/src/Operations.tsx`.

## Speed signs on their own, spec 035: pull request 45

- **Changed:** the two signs of a place, such as VSS 195 and 196, were one device (030 A4). The owner said that this is wrong. Each is
  now commanded, watched, overridden and drawn by itself.
- **Confirm:** 035 A2. A plan still gives both the same limit, and if one is dark the step moves on, as with lane-use signs.
- **Confirm:** 035 A5. An operator may set them to different limits. The interface says so and does not refuse it.
- **Read first:** `crates/control/tests/side_by_side.rs`, then `Gantry` in `crates/control/src/road.rs`.

## Lanes by place, groups of speed signs and segments, spec 036: pull request 46

- **Changed:** the freeway had three lanes everywhere. It now has the lanes of each place, from one to three, and a plan follows a lane
  where others begin or end beside it.
- **Confirm, provisional:** 036 A3. No dataset of the State gives lanes by place. Outbound, the third lane ends somewhere between
  7.52 and 8.37 km, before Crafers. The road says 7.945 km, on the left.
- **Changed:** speed signs of one carriageway within 100 m act together, as the owner asked, also if they are not at the same place. Each is
  still a device of its own. An administrator can choose other groups (036 A5 to A7).
- **Added:** the role `administrator`, `GET /v1/layout` and `PUT /v1/groups`. No existing message changed. Only the demonstration
  changes a group at once. A site node answers `not_here`, because its database user may not write versions, and
  `caudalis config group` makes the version instead.
- **Upgrade first:** an older release refuses a road with the new lines `lanes`, `group-within` and `group` (036 A11).
- **Changed:** signs and pages say collision and congestion. The names in the protocol and the event log are as before.
- **Read first:** `crates/control/src/lanes.rs`, then `crates/noded/src/groups.rs` and `LANES` in `data/sef/build.py`.

## A gantry with a dark sign is no step for a later plan either: pull request 47

- **Fixed:** a plan made while another is in force took a gantry of that one as a step, although its speed sign was dark. A sign that came back could
  then show 80 where the next speed sign that works showed 40 (INV-13). Within one plan this was right already. A property test found it.
- **Found then, and fixed in pull request 49:** the same for a lane without a sign of its own.
- **Read first:** `most_for` in `crates/control/src/plan.rs`.

## Road closures and hazards, spec 037: pull request 48

- **Changed:** if every lane is blocked, the message signs before the last two exits say `COLLISION AHEAD EXIT NOW`, as the owner asked, and the
  crosses over all lanes stand only after the last exit. Before, they could stand ahead of the exit that traffic has to take.
- **Confirm, provisional:** 037 A3 (two exits), and A6: before the last exit, arrows and crosses move traffic to lane 1.
- **Confirm, provisional:** 037 A10. A hazard has 60 km/h, or 40 with a lane blocked, and a priority between a collision and a breakdown.
- **Confirm:** 037 A7. The lane sign of a ramp that leads into the closure shows a cross. Where there is none, a person has to close the ramp, and the
  proposal warns of it.
- **Changed in the event log:** `INCIDENT_KIND_HAZARD = 5` is a new value of `IncidentKind`. The owner asked for the kind. No field changed.
- **Added:** `exit` lines in `road.conf`, from the off-ramps in the State Maintained Roads.
- **Upgrade first:** an older release refuses a road with an `exit` line, and does not know the new kind (037 A11, A12).
- **Read first:** `crates/control/tests/closures.rs`, then `crates/control/src/closure.rs`.

## A lane without a sign, and two plans that hide its limit: pull request 49

- **Fixed:** traffic in a lane that has no sign at a gantry reads the signs beside it. Two plans together could put arrows or crosses on all of
  those, and the lane met a step that was too large (INV-13). Such a gantry is no step now, and the newer plan slows traffic down before it.
- **Confirm:** 033 A8. For this a plan may set a sign that is further away than its own largest distance.
- **Not on the freeway today:** each of its gantries with lane signs has one for every lane.
- **Read first:** `every_lane_sees_a_limit` and `most_after` in `crates/control/src/plan.rs`.

## The motorways of Adelaide, spec 038 and ADR 0019: pull request 50

- **Added:** `data/adelaide/`, cuts of three datasets of the State, and the road made of them and of `data/sef/`: the North-South Motorway from Gawler
  to the River Torrens, the Southern Expressway, the Port River Expressway with the Salisbury Highway, and the other roads of Adelaide with
  published signs. The demonstration runs on it. The lab and the random runs stay on the freeway.
- **Accept or change:** ADR 0019 is Proposed.
- **Confirm, provisional:** 038 A6, the lanes.
- **Decided** by the owner: the Southern Expressway northbound has three lanes from Reynella to Majors Road and then four (pull request 51).
- **Confirm, provisional:** 038 A5. `FORCED` in `data/adelaide/build.py` lists the signs that are not on the road whose number they have, with the reason. The
  least certain are sites 556 to 558 at Croydon, 668 at Bedford Park, and 801 and 802 in the O-Bahn tunnel.
- **Confirm:** 038 A7. VSS 477 to 481 are taken for three signs each, and 221 and 222 for two, from their remarks.
- **Left out:** 14 speed signs at rural junctions that work by themselves (038 A3), and detectors (038 A12).
- **Made up:** the message signs, called `SYNTH-VMS-`, and the cabinets `fp4` and on.
- **Read first:** `data/adelaide/build.py` from `WAYS` to `FORCED`, then `data/adelaide/golden/`.

## The RTA sign driver and simulated signs, spec 039 and ADR 0020: pull request 52

- **Added:** `plugins/rta-sign`, the driver, and `crates/rta-controller`, simulated message signs, lane use signs and variable speed signs. The
  demonstration drives all its signs this way, and its simulator page shows the picture on each.
- **Never tried on a real controller.** Two readings of the same document agree, which is less.
- **Decided** by the owner: issue 5.0, without the extensions of TCS 060 (ADR 0020).
- **Confirm, provisional:** 039 A4. The driver draws the faces itself. An authority may prescribe the pixels.
- **Confirm, provisional:** 039 A5. The document does not say how text falls on lines.
- **Confirm:** 039 A8, which faults make a sign faulty: `plugins/rta-sign/src/codes.rs`.
- **Confirm:** 039 A3. The driver takes a range of frame numbers for itself, and overwrites what is stored there.
- **Not encrypted:** the protocol cannot do it, and its password is weak. The line from driver to controller must stay inside the cabinet.
- **Read first:** `plugins/rta-sign/src/station.rs`, then `plugins/rta-sign/tests/signs.rs`.

## The NTCIP sign driver and simulated signs, spec 040: pull request 53

- **Added:** `plugins/ntcip-dms`, the driver, and `crates/ntcip-controller`, simulated signs of the three kinds. What both sign drivers need is now in
  `crates/plugin-sdk`: `controllers.rs` and `faces.rs`. In the demonstration the message signs speak NTCIP and all others the RTA protocol. `just demo`
  takes another choice.
- **Never tried on a real sign.** Two readings of the same document agree, which is less.
- **Confirm, provisional:** 040 A3. The red ring and the crosses are in the pixels that the driver draws, so such a sign needs a full matrix with
  colours and room for graphics.
- **Confirm:** 040 A7. The driver activates with the highest priority, and with no end.
- **Confirm:** 040 A10, which faults make a sign faulty: `plugins/ntcip-dms/src/codes.rs`.
- **To measure:** 040 A12. A sign that is slower than about 12 ms for an answer shows a new text at the second attempt.
- **Not encrypted:** SNMP version 1 sends the community name as it is. The line from driver to sign must stay inside the cabinet.
- **Read first:** `plugins/ntcip-dms/src/station.rs`, then `plugins/ntcip-dms/tests/signs.rs`.

## Managing field processors, spec 041 and ADR 0021: pull request 54

- **Added:** `crates/fp-manager`, a program on each field processor that tells how the machine is, restarts services or the machine, and
  switches features on and off. The page "Field processors" of the interface shows and does all of that.
- **Accept or change:** ADR 0021 is Proposed. It gives a site the means to restart a machine at the road.
- **Confirm:** 041 A8. Only an administrator may order it, and only through the node in control.
- **Confirm:** 041 A5. A driver that no sign needs is switched off at the first start of the manager.
- **Needs an installation step:** a certificate `manager-ID`, the polkit rule and `fp-manager.conf` on each field processor. Without them all goes on as before, and
  the page says that nothing is known of the machine.
- **Never run on a real field processor.**
- **Read first:** `crates/fp-manager/src/manager.rs`, then `deploy/polkit/50-caudalis-manager.rules`.

## Failover of signs on the network, spec 042 and ADR 0022: pull request 55

- **Added:** a sign on the network can go to another field processor when its own is off, and goes home later. The node in control decides, and
  gives each to the one that is least full. Off unless `fp-agent.conf` shares a sign.
- **Accept or change:** ADR 0022 is Proposed. It ends the rule that a device has one field processor for good.
- **Approved** by the owner for the branch: a field processor refuses commands for a shared sign that it has no right to, and two new fields in
  `DeviceState`.
- **Confirm, provisional:** 042 A3. A failover takes about 90 s. It can only be shorter if signs also go blank sooner without a site (ADR 0016).
- **Confirm, provisional:** 042 A7. At most 64 signs on each, measured on a PC with simulated controllers. Measure it on a field processor.
- **Confirm, provisional:** 042 A5. Signs go home after 5 minutes, when no plan and no operator has anything on them.
- **Known limits:** the consequences in ADR 0022, such as a cabinet that cannot set a sign that it has no right to.
- **Made up:** which signs of the demonstration are on the network.
- **Read first:** `crates/core/src/holders.rs`, `crates/fp-agent/src/holding.rs`, then `crates/sim/tests/sharing.rs`.

## The alarm page, spec 044: pull request 57

- **Added:** each node works out what is wrong now, and the page "Alarms" shows it with a priority, the place and what to do. An alarm goes when it is
  over and somebody has acknowledged it. Nodes tell each other what was acknowledged.
- **Confirm, provisional:** 044 A5, the priority of each kind. It is in `crates/core/src/site/standing.rs`.
- **Confirm:** 044 A3. Any operator may acknowledge for all, also at a node that is not in control.
- **Confirm:** 044 A4. If all nodes stop at once, what was acknowledged is new again.
- **Needs an installation step:** the rights on the bus for `node.NODE.alarms`. `caudalis-node bus-users` writes them.
- **Read first:** `crates/core/src/alarms.rs`, then `crates/core/src/site/standing.rs`.

## Cameras and road loops, spec 045 and ADR 0023

- **Added:** incident detection cameras over OPC UA and road loops, both simulated. What they tell is an alarm. An operator can make an incident of it.
- **Accept or change:** ADR 0023 is Proposed.
- **Needs a document:** the OPC UA plugin of FLIR Cascade (10-0185), and the interface of Excel Technology's XL-1000. Until then their formats are
  stand-ins of ours.
- **Confirm:** that "eXcel" is Excel Technology in Brisbane.
- **Confirm, provisional:** 045 A5, the priority of each kind of incident. It is in `crates/core/src/site/detected.rs`.
- **Confirm, provisional:** 045 A9. Congestion is 40 km/h or less for 20 seconds, or loops that are covered half of the time with nobody passing, until 60 km/h. Both speeds are lower where the usual limit is.
  They do not know of a plan: traffic that obeys a 40 is congestion, too.
- **Made up:** where the cameras and loops of the motorways are (045 A11).
- **New dependency:** `async-opcua` (MPL-2.0), in `plugins/cascade` and `crates/camera-server`, and so in the demonstration.
- **Needs an installation step:** the rights on the buses for `plugin.PLUGIN.seen` and `driver.DRIVER.measured`. `caudalis-node bus-users` and
  `caudalis-fp-agent bus-users` write them.
- **Read first:** `crates/core/src/detectors.rs`, `crates/core/src/site/detected.rs`, then `plugins/cascade/src/watch.rs`.

## Signs on any field processor, and pages that show it, spec 046 and ADR 0024

- **Added:** each sign on the network can go to any field processor that has room, prefers the one that an administrator chose, and is tried elsewhere if its
  controller does not answer. The page of signs shows details of each. Tables are sorted by a click on a heading. The map has a filter, shows signs that act together
  as one, and marks what an operator has set.
- **Accept or change:** ADR 0024 is Proposed.
- **Approved** by the owner on 28 December 2026: the new kind of entry `Placement` in the event log.
- **Confirm, provisional:** 046 A4. A controller is tried elsewhere after 30 s without an answer, by three field processors at most.
- **Confirm:** 046 A3. An order by an administrator moves a sign at once, also with a plan on it.
- **Made up:** which signs of the demonstration are on a serial line, and all addresses.
- **Not there yet:** a serial line in a driver, and the maker, model and firmware of a sign.
- **Needs an installation step:** the rights on the buses for `node.NODE.signs`, `field.FP.signs` and `driver.DRIVER.signs`. `caudalis-node bus-users` and
  `caudalis-fp-agent bus-users` write them.
- **Read first:** `crates/core/src/holders.rs`, `crates/core/src/site/hold.rs`, then `crates/sim/tests/sharing.rs`.

## A sign that missed the end of a plan is told again, spec 047

- **Added:** a node in control tells a sign again to drop a plan that has ended, if the sign was out of reach at the time. Found by the owner.
- **Accept or change:** the checker for INV-32 in `crates/sim/src/checks.rs` allows this one order without an operator at that moment (047 A4). The
  invariant itself is as it was.
- **Read first:** `needed` in `crates/core/src/site/blank.rs`.
