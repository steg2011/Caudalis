# Handover

For somebody, or a session of Claude Code, who takes this repository over and has seen nothing of how it
was made. First written on 2026-12-24 at the end of the first unattended run, and kept up to date since by the
second.

Read in this order: `CLAUDE.md`, this file, `docs/review-queue.md`, and the Handoff at the end of the
spec that you work on.

## In one minute

- `main` has milestones 0 to 18, and the decisions of ADRs 0013 to 0016 are being carried out. GitHub Actions runs again, and is the gate: a pull request is merged when its
  checks are green.
- Milestone 18 was strengthening: `specs/018-strengthening.md`. The test of every invariant has been audited:
  `docs/audit.md` has the results.
- Everything has been tried in simulation and in Docker. **Nothing has ever run on real machines, with
  systemd, or with a real sign.**
- No person has reviewed any of it yet.

## To see it work

`just demo` runs the platform on the simulated motorways of Adelaide and prints a link for a browser. Nothing else has to
be installed or started: `specs/028-operator-interface.md`.

## State of each milestone

| Milestone | Spec | Pull request | State |
| --- | --- | --- | --- |
| M0 Scaffold | 000 | 1 | Merged as f8f53a1 |
| M1 One command end to end | 001 | 2 | Merged as c9dc5d2 |
| M2 Lease and fencing | 002 | 3 | Merged as a6de8c9 |
| M3 Slots, claims, plans | 003 | 4 | Merged as 98cbd21 |
| M4 Replication, handover | 004 | 5 | Merged as 71d18b4. INV-29 is met in part only: there is no previous release to test against |
| M5 Integration tier | 005 | 6 | Merged as 4dccff7 |
| M6 Algorithm in shadow | 006 | 7 | Merged as 4d91657 |
| M7 Plugin SDK | 007 | 8 | Merged as 9512318 |
| M8 Operator API | 008 | 9 | Merged as fc77be2 |
| M9 Deployment, lab | 009 | 10 | Merged as c2d13f2 |
| M10 Identities, TLS | 010 | 11 | Merged as 6f6819c |
| M11 Versioned road | 011 | 12 | Merged as 9ebbdc2 |
| M12 History, audit log | 012 | 13 | Merged as bcd7044 |
| M13 Availability probe | 013 | 14 | Merged as 3a4613d |
| M14 Admin CLI | 014 | 15 | Merged as ebd22d9 |
| M15 Field hardening | 015 | 16 | Merged as 28a87f2 |
| M16 Metrics, logs | 016 | 17 | Merged as 4838ad7 |
| M17 Runbooks | 017 | 18 | Merged as 1ea15d8 |
| M18 Strengthening | 018 | 21 to 30 | Merged. 30 only writes down the last measurements |

The owner decided the open questions on 25 December 2026 (ADRs 0013 to 0016). They are carried out in this order,
each with a spec, a branch and a pull request of its own:

| Step | Spec | Pull request | State |
| --- | --- | --- | --- |
| 1. Blank when unknown (ADR 0013) | 019 | 33 | Merged |
| 2. Timers (ADR 0016) | 020 | 38 | Merged |
| 3. The gate in the node, with the audited override (ADR 0015) | 021 | 39 | Merged |
| 4. Break-glass (ADR 0014) | 022 | | Not begun |
| 5. Detector measurements | 045, not 023 | | Done in part: an operator is told, and queue protection stays in shadow |
| 6. Availability accounting in the probe | 024 | | |
| 7. Plugin signing | 025 | | |
| 8. Identity: local accounts, sessions, LDAP | 026 | | |
| 9. Patroni in the lab | 027 | | |
| 10. Operator UI | 028 | 41 | The map, incidents and plans. What it lacks is in its Handoff |

`docs/review-queue.md` says what each brought, what to confirm, and lists the pull requests that belong to no
milestone.

## ADR 0017: the sign drivers and the corridor

Kept by the session that works on ADR 0017.

- **The NTCIP driver** is `plugins/ntcip-dms`, for NTCIP 1203 version 03 (`specs/040-ntcip-sign-driver.md`), published at
  <https://www.ntcip.org/file/2018/11/NTCIP1203v03f.pdf>. It has **never driven a real sign**, only the simulated ones of
  `crates/ntcip-controller`, which were written apart from it.
- TSI-SP-003 is published by Transport for NSW, in issue 5.0 of 28 June 2017, which the owner has chosen (ADR 0020):
  <https://standards.transport.nsw.gov.au/_entity/annotation/80962df5-b735-ed11-9db1-000d3ae011f9>.
- TCS 060 could not be downloaded: the site of VicRoads answers 403 to a program. A person can open it in a browser:
  <https://www.vicroads.vic.gov.au/-/media/files/technical-documents-new/its-specifications-tcs/specification-tcs-060--vr-extensions-to-rta-protocol.ashx>.
  It extends version 2.1 of TSI-SP-003.
- The documents are in `refs/` on the laptop only. Git ignores that folder there, and none of them may be committed.
- **The RTA driver** is `plugins/rta-sign`, for TSI-SP-003 issue 5.0 (ADR 0020, `specs/039-rta-sign-driver.md`). It has **never driven a
  real controller**, only the simulated ones of `crates/rta-controller`, which were written apart from it. The extensions of TCS 060 are
  not in it, because that document could not be had. Nobody has confirmed which protocol the signs of South Australia speak.
- **The South Eastern Freeway** is in `data/sef/`, made from public data: `specs/030-sef-corridor.md`. The simulator and
  the lab run on it (pull requests 34 to 36). `data/sef/NOTICE.md` has the sources and licences.
- **All motorways of Adelaide** are in `data/adelaide/`, the freeway among them, and the demonstration runs on them:
  `specs/038-adelaide-motorways.md` and ADR 0019, which is Proposed. After a change of `data/sef/`, run both `build.py`. Most numbers of
  lanes there are provisional (A6).
- **The alarm page** lists what is wrong now and what nobody has acknowledged, the same at every node: `specs/044-alarms.md`. Its priorities are
  provisional.
- **Cameras and road loops** tell operators of incidents and congestion: `specs/045-detectors.md` and ADR 0023, which is Proposed. They
  have **never been tried with a product**. FLIR and Excel Technology have not published their formats, so the names of the OPC UA nodes and the
  lines of the loops are our own. The demonstration runs a real OPC UA server and client on this machine.
- **Signs on the network fail over** to other field processors, if the configuration shares them: `specs/042-shared-devices.md`, pull request 55, and ADR 0022, which
  is Proposed. `crates/core/src/holders.rs` decides who drives what. The demonstration
  shares all but one sign in ten, which is on a serial line.
- **A sign on the network can be on any field processor**, and an administrator can move it: `specs/046-any-field-processor.md` and ADR 0024, which is
  Proposed. The page of signs shows what each is, every table can be sorted, and the map has a filter. No driver has a serial line yet: a serial sign is
  one that is not `shared`.
- **A sign that missed the end of a plan is told again** when it is heard: `specs/047-ended-plan-told-again.md`.
- **Field processors are managed from the interface**: `specs/041-field-processor-management.md`, pull request 54, and ADR 0021, which is Proposed. The program is
  `caudalis-fp-manager`, apart from the agent.
- **The road model** has limits by place, a largest distance for speed signs, ramps and static signs:
  `specs/031-road-model.md`. A plan warns where the road has too few signs, and an operator can override that with a
  reason: `specs/032-warnings-and-lane-distance.md`, pull request 40.
- **Lane-use signs show speeds** as well as arrows and crosses: `specs/033-speeds-over-lanes.md` and ADR 0018, pull request 42.
- **Plans and signs changed by hand, and management pages** in the interface: `specs/034-management-pages.md`, pull request 44.
- **A closed road sends traffic off at the exits before it**, and hazard is a kind of incident: `specs/037-road-closures.md`, pull request 48. How
  many exits, moving traffic to lane 1, and the numbers of a hazard are provisional. Upgrade every node before a road with `exit` lines.
- **Lanes differ by place, and near speed signs act together**: `specs/036-lanes-groups-and-segments.md`, pull request 46. Where the third
  lane ends before Crafers outbound is an assumption (A3). A site node cannot change a group itself (A8).
- **Every variable speed sign is a device of its own**, also where two stand side by side: `specs/035-standalone-speed-signs.md`, pull
  request 45. Upgrade every node before a road with two `speed` on one line is published.
  Upgrade field processors before the sites.
- On a machine that has never run the lab, `docker pull timescale/timescaledb:2.32.3-pg17` first. The tests of `just
  lab-test` are stopped after 3 minutes, and downloading it took most of that.
- `fetch.py` downloads the data again. That can change `sources/`, and then `build.py` and the golden files have to be
  run again. Nothing needs it.

## Tests

CI runs `just check`, `just integration`, `just lab-test` and `just arm` for every pull request and for `main`.
It is green for every merge in the table. The simulation with many seeds is run by hand.

**Failing:** nothing known.

**Were flaky, and have been put right.** Look here first if they come back:

- `inv_18_26_the_history_tells_what_happened` (lab). It believed a node that had just started and said that its
  history was well, before the database had been asked. The node was wrong, and is corrected.
- `the_sample_keeps_to_the_contract` (slow tier). One answer took more than 300 ms while two installations and three
  other tests shared the machine of CI. The tests of the sample driver now take turns with the installations.
- `an_agent_without_a_site_lives_and_is_not_ready`. It expected telemetry to wait for exactly 0 seconds, and failed in
  the ARM emulator. The test was wrong.
- `inv_28_30_an_upgrade_goes_from_one_site_to_the_other` (lab). The database was called healthy before it took
  connections. The health check of the lab was wrong.

**Sensitive to a slow machine.** All of the slow tier measures time. The lab allows 10 s for a takeover, because it
shares its machine; the limit of 5 s (INV-26) is asserted in the scenarios of `just integration`. If one of these fails
on a busy machine, run it alone before you look for a fault, and look for a fault if it fails again.

**Worked around:** no test is skipped, ignored or repeated by itself. INV-29 is tested with
messages cut down to an earlier schema, because there is no previous release (004 A16).

## Known gaps

- **Detectors cannot be connected.** The contract for drivers (spec 007) has no message for what they measure,
  so the agent uses `NoDetectors`, and the algorithm sees nothing in a real installation.
- The unit and Quadlet files are checked by `systemd-analyze` and Podman's generator only.
- No sign protocol tried on a real sign, no signed plugins, no break-glass procedure: out of scope or undecided.
- A blank sign can stand inside a speed taper (ADR 0013). What that means to a driver has to be confirmed with the
  first road authority.
- A speed sign that an earlier plan holds and a later plan skipped can be more than one step above the next limit
  when it comes back. The operator gets the alarm for the sign, and has to decide (019 A11).
- During an upgrade, a node of the release before that takes over does not repeat the alarm for a sign that has lost
  its part of a plan, because it cannot read the blank claim that the sign has instead (019).
- A missing member of the lease store shows in the metric `caudalis_lease_store_answers` only. Operators and `caudalis
  status` say nothing of it.
- In the runbooks, "Three members are lost for good", "Both sites are gone", "Change an authority", "Replace a
  node" and "Replace a field processor" have been checked by reading only.
- Users and plan rules are not versioned, though ADR 0008 lists them (011 A2).
- A node that the database does not tell of a new version of the road cannot release a sign of it that somebody has set
  through another node (011 A8). It takes three faults at once, and passes when the database answers.
- The event log is never trimmed. What that costs is in "The profile" in spec 018.
- `Cargo.lock` was compared with the advisories of OSV for crates.io on 2026-12-25: 273 packages, none with a known
  one. Nothing repeats that by itself.

## What to do next, in this order

For the owner:

1. Have a person read the changes at the top of `docs/review-queue.md`, and then what decides about safety:
   `crates/lease/src/manager.rs`, `crates/fp-agent/src/acceptance.rs`, `crates/fp-agent/src/slots.rs`,
   `crates/core/src/site.rs`, `crates/control/src/plan.rs`.
2. Decide the [provisional defaults](#provisional-defaults) and confirm the assumptions in bold below.
3. Play the untried runbooks on test machines, and install the units on one.
4. Give the driver contract a message for measurements. Without it there is no automatic control.

For a session: the next step of the table under "State of each milestone" that is not done. ADR 0016 also lists what
is still provisional, and that is not to be decided.

## Provisional defaults

`docs/architecture.md` leaves the first group open. Nobody has confirmed any value.

| What | Value now | Where it is set | Where it is defined |
| --- | --- | --- | --- |
| Break-glass, to force one site active | Nothing exists | | `docs/architecture.md`, Open questions |
| Who may sign plugins | Nothing is signed | | spec 007 |
| Operators and sessions | Name, role, hash of a token | `operators.conf` | 008 A5 |
| Thresholds of the queue protection | Guesses | code only | `PROVISIONAL_SPEED_RULES`, `crates/control` |
| Priorities, speeds and texts of plans | Placeholders | code only | `PlanRules`, 003 A18 |
| Steps in shadow before something newer may drive | 360, an hour | `shadow-steps` in `node.conf` | 014 A4, 021 A6 |
| Telemetry that waits for a site | 60 min, 8 MiB | `buffer` in `fp-agent.conf` | 015 A5 |
| History of measurements | 90 days | `caudalis history keep DAYS` | 012 A8 |
| Warning before a certificate expires | 14 days | code only | 016 A7 |
| Limits for alerts | Guesses | `deploy/README.md`, Metrics | spec 016 |
| A probe counts as in time | 900 ms | code only | 013 A4 |
| Replication and failover of the database | None | | 011 A3 |

## Environment quirks, and commands that cost time

**Builds and tests**

- `scripts/setup.sh` builds `just` and `cargo-nextest` from crates.io, which takes some minutes once.
  `get.nexte.st`, `sh.rustup.rs` and downloads of GitHub releases were refused by the network of the
  development session. Nothing needs them.
- Allow roughly 5 minutes for `just check` on 4 cores, 6 to 15 for `just integration`, and 3 to 8 for `just
  lab-test`, by how much has to be built.
- A shell that cuts commands off after two minutes needs these in the background, with the output in a file.
- `just check` runs its parts side by side and ends with `cargo fmt --check` easily overlooked among the rest. Run
  `cargo fmt --all` before it.
- Never use one `CARGO_TARGET_DIR` for two worktrees at once. Even one after the other, cargo can take the
  build of the other one for its own. `touch crates/*/build.rs crates/*/src/lib.rs plugins/*/src/*.rs` after a
  change of worktree helps.
- Debug information fills a small disk. `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0` halves
  the target directory, and CI does the same.
- `cargo clippy` without the features `caudalis-integration/docker,caudalis-integration/lab,caudalis-sample-sign/docker`
  does not see the slow tests. `just check` has them.
- Clippy refuses `std::time::Instant::now` and `SystemTime::now`, in tests too. Take the clock that is given, or
  `tokio::time::Instant` in tests.
- `just arm` needs `apt-get install qemu-user-static` on a machine that is not ARM.

**Docker**

- `just integration` and `just lab-test` need a Docker daemon. In a cloud session it has to be started by hand:
  `dockerd` in the background, as root.
- Containers there cannot use the proxy of the session. So images are built from programs that were compiled
  outside, and nothing is downloaded during a build.
- A run that was killed leaves containers behind: `just integration-clean`.
- A test of the slow tier is stopped after 3 minutes (`.config/nextest.toml`), and only two run at a time.

**Simulator**

- A failed run prints its seed. `just sim-replay SEED` shows everything that happened.
- When a seed fails, suspect the checker (`crates/sim/src/checks.rs`, `displays.rs`, `outcome.rs`) as much as
  the code. In milestone 15 all 11 failures of a run were mistakes of the checker.
- The random world has signs `speed1`, `message1`, `lane1a`. The corridor has `s1` to `s8` and others.

**GitHub, from a cloud session**

- Only `gh api` (REST) works. `gh pr` and `gh run` are refused.
- A job that fails within two seconds and has no log is the billing. `gh api
  repos/steg2011/caudalis/check-runs/ID/annotations` says so.

## All assumptions

Everything that the documents did not decide, in the first sentence of each. The rest is in the spec that is
named, under Assumptions. **None has been confirmed.** Those in bold cost most to change later, or change what
drivers see: look at them first.

### Spec 000: Workspace scaffold (`specs/000-scaffold.md`)

- A1 "Current stable" is Rust 1.100.1, read from `channel-rust-stable.toml` on 2026-12-24.
- **A2** `just` and `cargo-nextest` are installed with `cargo install --locked` from crates.io at pinned versions, not from prebuilt binaries.
- A3 `protoc` comes from Ubuntu's `protobuf-compiler` package.
- A4 `just check` also type-checks `fp-agent` for `aarch64-unknown-linux-musl`, because that is the first field processor target and `cargo check` needs no cross linker.
- A5 The Stop hook does not block twice in a row.
- A6 Clippy enforces some CLAUDE.md conventions across the workspace: no `unwrap` or `expect` outside tests, no system clock calls, no `unsafe` without an explicit `#[allow]`.

### Spec 001: One command end to end (`specs/001-one-command.md`)

- A1 Services are state machines with no I/O of their own.
- A2 `Timestamp` and the identifier types live in `crates/proto`, because every message uses them and the workspace layout has no shared crate.
- **A3** The highest epoch seen is kept for the whole field processor, not per device.
- **A4** A well-formed command with a higher epoch raises the highest epoch seen even if it is then rejected, for example as expired.
- A5 Checks run in the order epoch, sequence, expiry.
- A6 The agent holds one sequence number per device (ADR 0003), so it can recognise only the last applied command as a duplicate.
- A7 A command is valid while the agent's clock is before its expiry time.
- A8 Sequence numbers restart at 1 in each epoch.
- **A9** The core does not retry a command that nobody acknowledged.
- **A10** The agent saves a command as pending before it drives the sign.
- A11 If the controller refuses a value, the sequence number is still used up and the sign keeps what it was showing.
- A12 The simulator is a small event queue of our own, not `turmoil`.
- A13 The epoch is a setting of the core until spec 002.
- A14 Only "applied", "already applied", "expired", "malformed", "unknown device" and "controller rejected" settle a command at the core.

### Spec 002: Lease and fencing (`specs/002-lease-and-fencing.md`)

- A1 The interface to the lease store is a pair of messages, `StoreRequest` and `StoreReply`.
- **A2** Timings.
- **A3** The self-fence deadline is counted from when the request was sent, on the holder's own uptime clock, using the remaining time the store reports.
- A4 "Prefer a local peer" (ADR 0002) means that when the lease comes free, a node at the last holder's site tries at once and a node at the other site waits 300 ms more.
- **A5** A holder whose fence has passed may resume under the same epoch if the store then confirms that it still holds the lease.
- A6 The client picks the lease ID, as etcd allows.
- **A7** The simulated etcd is one linearizable store that answers only while an elected leader reaches three of the five members.
- A8 An etcd member that cannot reach the leader does not answer.
- A9 The NATS client is expected to report when a session comes up or goes down.
- A10 A gateway without a session to the field processor drops the command silently.
- A11 A gateway sends each acknowledgement to all four nodes.
- A12 An interruption is measured as the longest gap between commands applied on the road, with an operator trying every 50 ms.
- A13 A real etcd adapter does not exist yet.

### Spec 003: Slots, claims and response plans (`specs/003-slots-claims-plans.md`)

- A1 The claim hold time, the algorithm timeout and the plan acknowledgement timeout are configurable.
- A2 Lane states from least to most restrictive: open, merge arrow, closed.
- A3 If two text claims tie on priority and distance, the lower plan ID wins, so that the result never depends on arrival order.
- A4 With every slot empty a device shows its configured default display.
- **A5** The centre cannot write the local maintenance or local fallback slot.
- **A6** If the controller refuses a new value, the slot goes back to what it was, so the refused claim is not kept.
- **A7** When both sites have been unreachable for the hold time, the algorithm and local fallback slots are cleared along with the operator and plan slots.
- **A8** The local fallback slot is filled only if the algorithm slot was occupied.
- **A9** A restarted agent counts the outage from its restart, because nothing on disk says how long it was cut off.
- A10 A field processor sends a full snapshot on every connect and every 5 s, and the changed devices at once.
- A11 A device is unavailable for planning if it has not been reported for 12 s, is faulty, or is under local maintenance.
- **A12** Lanes are numbered from the left in the direction of travel.
- **A13** The speed rises by the maximum step from each working sign to the next one upstream until it reaches the normal limit.
- A14 A proposal is out of date once what is known of the active plans or the road model has changed, a sign it uses has become unavailable, or a sign it passed over is available again.
- A15 A plan ID is made of the epoch and a counter, so two nodes never make the same one.
- A16 Superseded by ADR 0013 and spec 019.
- A17 An unacknowledged plan command is not repeated automatically (as in spec 001, A9).
- **A18** Without a table from the road authority, the priorities, speeds and texts per incident type are placeholders in `PlanRules`.
- A19 A node that loses control while a plan is unconfirmed raises the alarm at once.
- A20 If a field processor cannot save that a controller refused a command, it answers `STORAGE_FAILED` and not `CONTROLLER_REJECTED`.
- A21 The random simulation uses 5 s and 12 s for the two outage timeouts, so that both are reached within a run.
- A22 A sign that confirmed a plan and then goes dark or silent, is taken over at the cabinet, or drops the claim raises an alarm that names the plan, once each time (ADR 0007).
- A23 A controller may refuse a claim long after it was accepted, because a higher slot hid it.
- A24 A clear goes to every sign known to have the plan.
- **A25** The state saved by the release of spec 002 has no slots.
- A26 A controller does not refuse at a restart what it accepted before it.

### Spec 004: Replication and handover (`specs/004-replication-handover.md`)

- A1 Every node keeps its own copy of the log, not one copy per site.
- A2 An event is named by the epoch it was written under and its place in that epoch.
- A3 Replication is a comparison of how far each node has come in each epoch, five times a second, and the sending of what is missing.
- A4 An active node can die with events that nobody else has.
- **A5** A deletion is final and beats every other event for that entity, later ones too.
- A6 The entities are incidents, plans and operator overrides.
- A7 An operator's action does not wait for any other node, nor for the disk.
- **A8** Twelve seconds after it takes control, and every five seconds from then on, the active node compares the log with the road, which is right by definition (ADR 0005): - A plan or override that no sign holds any more, though all its signs report, is deleted from the log, with an alarm for whatever the operator has not been told yet.
- A9 "Caught up" means that the node has everything that each of the other nodes had when it was asked, and has processed it.
- **A10** A node counts as returning when it starts, when it hears a site from which it has heard nothing for 10 s, and when it has lacked events it knows of for 2 s, which happens if its disk takes nothing.
- A11 An event is tried 3 times, then set aside with an alarm.
- A12 An event of a kind that this release does not know is not a bad event.
- A13 Every 5 s the active node sends a hash per corridor, with how far its log went.
- A14 A planned handover names a site.
- A15 The release names the chosen site in the lease store, in the same transaction, so every node learns it from there.
- **A16** INV-29 asks for a run against the previous release's binaries.
- **A18** A report carries a random number that marks the start of the field processor.
- A17 A new kind of event may be written only by a release whose predecessor can carry it, as with database migrations: first expand, then contract.

### Spec 005: Integration tier against real etcd and NATS (`specs/005-integration-tier.md`)

- A1 `crates/etcd` turns the lease manager's requests into etcd calls.
- A2 New dependencies.
- **A3** The uptime clock is read from `/proc/uptime`, which counts suspended time as `CLOCK_BOOTTIME` does, needs no `unsafe` and no further dependency.
- A4 The epoch is a counter beside the lease key, incremented in the transaction that takes the lease, as `crates/lease/src/store.rs` says.
- A5 etcd counts a TTL in whole seconds, and the smallest it grants follows from its election timeout.
- A6 etcd 3.5.10 or later is needed.
- **A7** Every node runs its own NATS server, and the servers do not know each other.
- **A8** A field processor keeps one connection to each site.
- **A9** Nothing is queued for a server that cannot be reached.
- **A10** A node that was frozen may have commands on their way out of the process.
- A11 Identifiers become part of a subject, so an identifier may only hold letters, digits, `-` and `_`.
- **A18** A node whose own bus server fails can still renew its lease, but hears no reply, no report and no other node.
- **A19** A node or agent that cannot read its uptime clock stops, and systemd starts it again.
- **A20** NATS refuses messages above 1 MB. Events are sent in batches of at most 512 KB, a corridor in as many messages as it needs, and an event above 256 KB is refused when it is written.
- **A12** The event log is one file of records, each with its length, a checksum of the length and a checksum of the record.
- **A13** The disk is written from the node's only task.
- A14 etcd and NATS run in containers.
- A15 etcd's election timeout is 500 ms, as spec 002 A7 assumes.
- **A16** The leader of etcd is moved to the node in control before each fault, so that what takes the node takes the leader too.
- A17 Messages between sites take 5 ms each way.

### Spec 006: One control algorithm in shadow (`specs/006-shadow-algorithm.md`)

- **A1** The first delivery target has no automatic control, and nobody has said which algorithms the customer wants on the road.
- **A2** The algorithm is queue protection.
- A3 A detector station reports one measurement per round.
- A4 A node closes a round 3 s after its end, by its own wall clock.
- A5 Whole numbers only, so that x86 and ARM, and two compilers, agree to the last bit.
- A6 Two nodes may have received different measurements for one round.
- A7 Every node also runs the algorithm on what it received itself, and that is the state it goes on with when it takes control.
- A8 A step is compared only if both nodes have the same road version.
- A9 A mismatch raises an alarm at the node that finds it, for each corridor at the first mismatch and not again until a step has matched.
- **A11** The gate asks for these since the node started, for the release that it would take over from: no mismatch; a number of steps compared in every corridor; as many steps for which the node measured the same and set the same limits by itself; and no corridor where its own limits differ now, or where it alone has no measurements.
- **A12** ADR 0011 sends changes of the configuration through the same shadow step.
- A13 The name of a release is a setting, by default the version of the crate.
- **A15** Two faults of milestone M4 that longer simulation runs found are fixed here (seeds 1290 and 2643).
- A14 A clock set back by up to 4 rounds makes the algorithm wait, not start over.
- A10 The step also goes to the peer at the active site.

### Spec 007: Plugin SDK and a sample driver process (`specs/007-plugin-sdk.md`)

- **A1** A device driver runs in the cabinet beside the field processor agent, because the field processor runs the southbound drivers (`docs/architecture.md`).
- A2 The configuration of the agent says which driver has which devices.
- **A3** The agent waits up to 300 ms for a driver to show a value, and takes no other command meanwhile.
- **A4** No answer is reported as a refusal, with the reason.
- A5 A driver touches no sign when it starts, and showing again what a sign shows already must not blank it.
- A6 A driver that has said nothing for 2 s is gone, and its devices are faulty.
- **A13** A sign that shows the wrong thing is corrected, one at a time.
- **A14** What became of a command goes to disk within a tick of the agent, about a tenth of a second.
- **A15** A command for what a sign shows already is passed on to the sign if that is not healthy, so nothing is acknowledged for a sign that has failed.
- **A7** An integration runs on every node and talks only to the bus server of that node.
- A8 The SDK contains the same lease manager as the core, so the same fence.
- A9 The lease of an integration is independent of the control lease.
- A10 The SDK is `crates/plugin-sdk`.
- A11 `caudalis-conformance` checks a running driver against the contract.
- A12 The sample driver takes its settings from the environment.

### Spec 008: Operator API over HTTP and WebSocket (`specs/008-operator-api.md`)

- A1 `crates/api`.
- **A2** Every node serves the API. Only the node in control accepts anything that changes something.
- A3 A node that is not ready serves its status and nothing else (INV-24).
- A4 The API runs in the node's process but on a thread of its own, so that a slow request cannot hold up a lease renewal.
- **A5** PROVISIONAL, an open question in `docs/architecture.md`: an operator is a name, a role and the SHA-256 of a random token in the configuration of the node.
- **A6** The name of the operator goes into the event that the action writes.
- A7 It is plain HTTP until M10.
- A8 The ID of a proposal has a random part that is new at each start of the node.
- A9 A confirmation that is repeated because its answer was lost answers 404.
- A10 The last 1 000 alarms of this node are kept in memory.
- A11 Whether an override was carried out can be asked by the epoch and sequence that the answer has.
- A12 A node that has not answered for a second counts as not ready, so that nobody acts on what it last said.
- **A13** A browser cannot send a bearer token when it opens a WebSocket.
- A14 Everybody who connects is let in at once.
- A15 A request that has waited for the core for 2 s is not carried out any more.
- **A16** An override must be something that the sign can show at all: a speed from 1 to 200 km/h, a lane state, or a text of up to 500 characters.
- **A17** A client should send an `incident_id` with a report.

### Spec 009: Programs, units, health and a lab in Docker (`specs/009-deployment.md`)

- A1 Two programs.
- **A2** The configuration is a text file of lines: a key and words, with `#` for comments and double quotes around a word with spaces.
- A3 The road model and the wiring of field processors are in a second file with the same format, until M11 moves them to Postgres.
- A4 `GET /healthz` tells whether the program's loop turns, `GET /readyz` whether it can do its work: a node, whether it serves operators; an agent, whether it is connected to a site and can save its state, without which it refuses every command.
- **A5** systemd's watchdog restarts a program whose loop has not turned for 10 s.
- A6 etcd and NATS run as containers through Quadlet at each node, on the host's network and with fixed versions.
- **A7** A lab node must never hold the lease of a production network (ADR 0010), and two nodes whose configurations name different networks must not hold two leases for the same signs.
- **A8** One lease store is for one installation.
- **A9** Images are accepted only with a signature, by `deploy/containers/policy.json`.
- A10 Docker Compose is for the lab only (ADR 0009).
- A11 Logs go to the standard output as one line for each event, `key=value`.
- **A12** Times in the configuration have limits, because outside them the program would break an invariant without a word: a claim hold shorter than 10 s clears every plan at a restart, before a site can be reached.

### Spec 010: Identities, TLS and scoped credentials (`specs/010-identities.md`)

- A1 Every program, server and plugin has a certificate and key of its own in PEM files.
- **A2** A file `ca.pem` lists the authorities that a program trusts, and nothing else is trusted, not even the authorities of the operating system.
- A3 Only TLS 1.3, on the bus, to etcd and for the operator API.
- A4 The rights on a bus are written out by our own programs from the configuration that says what exists.
- **A5** Taking a field processor out of the configuration takes away its rights, whatever its certificate says.
- A6 A program reads its files again for each new connection, so a certificate can be replaced while it runs.
- **A7** Every program needs a line `tls CA CERTIFICATE KEY` or a line `no-tls` that says it does without.
- A8 The operator API serves TLS with the certificate of the line `api-tls CERTIFICATE KEY`.
- **A9** The members of etcd ask everybody for a certificate, each other included.
- A10 `scripts/dev-ca.sh` makes the authorities and certificates of a development installation with `openssl`.
- A11 The gateway checks as before that a field processor speaks only of devices wired to it (spec 001).
- **A12** The cryptography is that of `ring`, which the bus client and the API use already.

### Spec 011: Versioned configuration and road model (`specs/011-configuration.md`)

- A1 A version is the text of a `road.conf` (spec 009, A3) as somebody wrote it, with a number, a time, an author and a note.
- **A2** ADR 0008 counts users and plan rules as configuration too.
- **A3** ADR 0008 asks for one writable primary with one-way replication and automated failover.
- A4 `assignment` in the database says for each site which version it is to run, and which one it ran before.
- **A5** The order of ADR 0011 is kept by the tool.
- A6 A node reads its assignment every 2 s and checks a new version completely before it uses any of it.
- **A7** A node goes back to its last known good version by itself, if it stopped twice while it was trying a new one, or refused it.
- **A8** A sign that an operator or a plan has set must stay reachable until it is released, even if a new version does not have it.
- A8a For the same reason a device may not be on one field processor in one version and on another in the next.
- **A9** A version that only its own site is to run goes live by a handover, whose gate asks for evidence (ADR 0011).
- **A10** ADR 0011 has a mismatch in shadow block a change of the configuration, but two nodes with different roads must differ (006 A12).
- A11 The field processors on the road model decide who may use a bus (spec 010, A4).
- A12 The database client is `tokio-postgres`.

### Spec 012: History and audit log (`specs/012-history.md`)

- **A1** Each site has a history database of its own, apart from that of the configuration.
- **A2** Histories are merged when they are read.
- A3 IDs: an operator event has its epoch and index (ADR 0008).
- A4 Operator events go to the database from the node's own event log, which is never trimmed.
- **A5** The audit log has what operators or nodes did and the event log does not have: the start of a node, with its release and whether it is of a lab (ADR 0010); control taken and ended; a handover asked for, by whom, and whether the node refused it; every alarm; every version of the road taken.
- **A6** Measurements and what signs showed wait in memory while the database is away, at most 400,000 measurements and 100,000 changes of signs.
- A7 A field processor tells when what a sign shows changes, by its own clock, with the slot that decided it and the last command.
- **A8** Only measurements are ever deleted.
- **A9** A time that is more than an hour ahead of the node's clock, or more than 400 days behind, is a wrong clock.
- A10 The user of a node may add and read, and nothing else.
- **A11** History is read by the program `caudalis`.

### Spec 013: Availability probe (`specs/013-availability-probe.md`)

- **A1** The probe is a program of its own, `caudalis-probe`, one at each site and best not on a machine with a node: what measures must not fail with what it measures.
- **A2** The command goes to a canary: a sign on the road model that stands on no road, given by the line `canary` in `road.conf`.
- **A3** The command is a no-op: it sets the algorithm slot of the canary to what it has already.
- **A4** A probe has succeeded if the canary applied the command and the answer was back 900 ms after the question.
- **A5** An interruption lasts from the first probe that failed to the first that succeeded again.
- A6 The report has each UTC day of the last 400 and the last 1,000 interruptions.
- A7 The report is text, at `/availability` beside `/healthz`, and from `caudalis-probe report`.
- **A8** A new role `probe` may see everything and use the probe, and do nothing else.
- **A9** The two sites have a report each.
- **A10** A probe that comes back more than 200 ms after its time has not measured the nodes, but its own machine, which stood still.

### Spec 014: Status, handover and upgrades from the command line (`specs/014-admin-cli.md`)

- A1 `caudalis upgrade` changes nothing.
- **A2** The one step that this program takes is `caudalis handover SITE`, for an upgrade, for a new version of the road, for the monthly swap and for the way back.
- A3 Releases are compared as numbers between dots.
- **A4** The gate asks every node of the site, since any of them may take control.
- **A5** A round in which neither node has measured anything counts as one that agreed.
- **A6** The way back asks only for one node that is ready there.
- A7 The gate is in this program and not in the node. Superseded by spec 021.
- A8 A step of the upgrade that is waiting is no failure.
- **A9** The soak period starts when a node of the new release has taken control and none of the old one has since.
- A10 `status` says what a person should look at: a node that does not answer or is not ready, nobody or two in control, a road that waits, a history that is not written, a mismatch in shadow, more than two releases at once.
- **A11** `caudalis config stage` refuses a new road while two releases run, because the old site would then have something newer and the way back would be shut.

### Spec 015: Field processor hardening (`specs/015-field-hardening.md`)

- **A1** The time without any site counts on over a restart.
- A2 Time without power does not count.
- **A3** A technician uses `caudalis-fp-agent signs FILE` and `caudalis-fp-agent maintain FILE SIGN VALUE` or `release`, as root on the field processor.
- A4 The agent logs who it was, as far as `sudo` tells.
- **A5** What a field processor reports for history (measurements, and what signs show) waits in memory while a site cannot be reached, and then goes to that site.
- A6 A connection that breaks may have lost the last messages.
- **A7** What waited goes out as few large messages, at most 64 KiB each second.
- A8 The program for the field processor is one static file for `aarch64-unknown-linux-musl`, built by `just arm`.

### Spec 016: Metrics, logs and trace fields (`specs/016-metrics-and-logs.md`)

- **A1** The format is the text format of Prometheus, version 0.0.4, which most collectors read.
- **A2** Nothing has a label with the name of a sign, a plan or a field processor, except the agent for itself. 5,000 field processors with their signs would be too much for a collector.
- A3 The page is made once a second by the loop that also says that it lives.
- A4 A command is named by `device`, `epoch` and `sequence` in every line about it, in every program.
- **A5** Three lines of level `info` tell of a command that went well: who asked for it, that the agent carried it out, and that the node knows.
- A6 Every line starts with `program=`, the name that the program has in its certificate, for example `node-a1`.
- **A7** A certificate that expires stops the program from talking.
- A8 The time that a command takes is measured by the node which sent it, on its own clock, from the moment of issue to the first answer that settles it.
- **A9** The metrics say nothing that is secret, but the address is open to whoever reaches it.

### Spec 017: Runbooks (`specs/017-runbooks.md`)

- **A1** A runbook has four parts: what one sees, what happens without anybody, what to do, and how to tell that it worked.
- **A2** Each procedure names the test that plays it.
- **A3** Where a runbook has to go around the normal protection, it says what is lost by that, and that two people should do it.
- **A4** The alarms are ordered by kind, as operators see it, and a test compares the list with the code.

### Spec 018: Strengthening (`specs/018-strengthening.md`)

- **A1** The matrix is a file, `docs/coverage.md`, made from the names of the tests: a test that covers INV-NN has `inv_NN` in its name.
- **A2** Many seeds means 20,000 random runs in simulation, once, by hand: it takes about an hour.
- **A3** The storm is played against real NATS servers and real nodes, with field processors that are the real sessions and links but have no signs behind them, on one machine.
- **A4** A lease store that has lost its data starts again at epoch 1, and every cabinet would refuse every command from then on (INV-05).
- **A5** If a cabinet has seen a higher epoch all the same, it says so when it refuses a command.

### Spec 019: Blank when unknown (`specs/019-blank-when-unknown.md`)

- A1 "The platform does not know" is a mark on each device, which the field processor saves and reports.
- **A2** Only the site in control takes the mark away, once it has compared its log with the road.
- A3 A sign that a plan skipped gets a claim of that plan whose value is blank, the weakest in the plan slot.
- A4 A field processor keeps a blank claim even if the controller cannot show it now.
- A5 Only the platform sets blank. Operators, technicians and configuration cannot.
- **A6** A sign that lost its claim of an active plan in an outage gets a blank claim for that plan too.
- A7 If no sign holds a plan after an outage, the plan is deleted with its alarm, and the signs show their defaults.
- A8 A device that a new configuration adds to a running field processor starts blank as well.
- A9 State saved by the previous release counts as known, and a site of that release leaves no sign blank.
- A10 A proposal's limit on a sign that a plan in force skipped is at most one step above that plan's next limit.
- **A11** A sign that an earlier plan holds and a later plan skipped goes on showing the earlier plan's value.
- A12 A sign that has left the road is not blanked or set to its default while a plan still names it.

### Spec 020: The timers that the owner confirmed (`specs/020-confirmed-timers.md`)

- **A1** With both holds at 60 s, an algorithm's value and the claims go at the same moment, so the local fallback is never seen.
- A2 An installation that never set the timers gets the new ones with the upgrade of each cabinet and node.
- A3 The setting keeps the name `algorithm-timeout`.

### Spec 021: The gate in the node, and the audited override (`specs/021-gate-in-the-node.md`)

- A1 The gate is one function in `crates/core/src/gate.rs`. The node decides by it, and `caudalis` tells beforehand what it will say.
- A2 Each node tells the others five times a second what it runs and has found (`Status.standing`).
- **A3** A node that does not say it is of the release before, so going there is the way back, which is never shut.
- **A4** An override covers different results and what follows from them. Not a silent node, too few steps or missing measurements.
- A5 An override is part of one request and is kept nowhere. A reason that was not needed is not recorded as one.
- A6 `shadow-steps` is a setting of the node now. `cli.conf` counts only beside a node of the release before.
- A7 `caudalis` sends no reason to a node of the release before, which would take no notice of it.
- **A8** For the monthly swap the node asks for one node there that is ready. `caudalis` still wants an answer from all.
- A9 A request with a reason that is refused is in the audit log too.
