# Spec 005: Integration tier against real etcd and NATS

- Branch: `m5/integration-tier`
- Status: Done
- ADRs relied on: 0001, 0002, 0003, 0004, 0005, 0008

## Goal

Everything so far has run in the simulator, with a model of etcd and no real network. This
gives the same state machines a real host: real clocks, files, NATS connections and an etcd
cluster. The outage scenarios of specs 002 and 004 then run against it, and the interruption
is measured, not modelled.

`just integration` runs it. It needs Docker, so it is not part of `just check`.

## Out of scope

- Programs to install, their configuration files and systemd units (M9). The hosts here are
  libraries that a test starts.
- TLS and authorisation on the bus (M10).
- Postgres (M11, M12).
- An operator interface (M8). Tests call the node's handle.

## Assumptions

Crates:

- A1. `crates/etcd` turns the lease manager's requests into etcd calls. `crates/node` hosts
  the core and the gateway. The host of the field processor agent is a module of
  `crates/fp-agent`. `crates/host` has what both hosts need: clocks, files and the bus.
  `crates/integration` has the harness and the scenarios. `lease` and `control` gain no
  dependency.
- A2. New dependencies: `etcd-client` in `etcd`; `async-nats` and `tokio` in `host`, `node`
  and `fp-agent`; `futures-util` in `host`, which `async-nats` brings along in any case.

Clocks:

- A3. The uptime clock is read from `/proc/uptime`, which counts suspended time as
  `CLOCK_BOOTTIME` does, needs no `unsafe` and no further dependency. It has a resolution of
  10 ms, which the 300 ms fence margin covers.

Lease store:

- A4. The epoch is a counter beside the lease key, incremented in the transaction that takes
  the lease, as `crates/lease/src/store.rs` says.
- A5. etcd counts a TTL in whole seconds, and the smallest it grants follows from its election
  timeout. The adapter asks for the TTL rounded up and reports what etcd says is left. etcd
  rounds that down, and the lease manager counts it from before it asked, so the node always
  believes that it has less time than it has.
- A6. etcd 3.5.10 or later is needed. From then on a deposed leader no longer answers a
  keep-alive.

Bus:

- A7. Every node runs its own NATS server, and the servers do not know each other. A cluster
  across sites would be shared fate (ADR 0002). A node connects to all four servers and
  reaches another node through that node's server.
- A8. A field processor keeps one connection to each site. It says hello twice a second, and
  the gateway behind that server answers. Without an answer for 2 s the session is over and
  it tries the site's other node. If that does not answer either, it gives the next 4 s, and then 8 s,
  because a server to which everybody comes back at once may need that long (spec 018). So a NATS server without a working gateway counts as
  unreachable, and INV-16 is about gateways, not about TCP.
- A9. Nothing is queued for a server that cannot be reached. What cannot be sent at once is
  dropped, as in the simulator: reports are repeated, events are compared, and an operator
  is told of a command that was not acknowledged.
- A10. A node that was frozen may have commands on their way out of the process. The host
  checks the fence again immediately before it hands a command to the NATS client. What is
  already in the client's buffer then is stopped by the epoch and the expiry (ADR 0003).
- A11. Identifiers become part of a subject, so an identifier may only hold letters, digits,
  `-` and `_`. A host refuses to start with any other.

- A18. A node whose own bus server fails can still renew its lease, but hears no reply, no
  report and no other node. No document says what it does then. Here every node sends itself
  a message five times a second through its own server. After 2.5 s without one it raises an
  alarm, is no longer ready to take control, and hands back the lease if it holds it. Its
  neighbour takes over. If every node is in that state nobody is in control, which is what
  the road would see in any case, because no command could be delivered.
- A19. A node or agent that cannot read its uptime clock stops, and systemd starts it again.
  Nothing it works out from then on could be trusted.
- A20. NATS refuses messages above 1 MB. Events are sent in batches of at most 512 KB, a
  corridor in as many messages as it needs, and an event above 256 KB is refused when it is
  written.

Files:

- A12. The event log is one file of records, each with its length, a checksum of the length
  and a checksum of the record. A record
  that was cut short by a crash is dropped at the start. If a checksum is wrong the damaged
  file is kept beside the new one, the records before the damage are used, and the rest is
  fetched from the other nodes. Events are synced to the disk. The count of tries is only
  written: it must outlive a process that an event kills, not a power failure.
- A13. The disk is written from the node's only task. A disk that hangs for longer than the
  fence therefore costs the node the lease, which is what should happen.

Harness:

- A14. etcd and NATS run in containers. Nodes and field processors run in the test process,
  each node on a thread of its own, so that it can be frozen by blocking the thread and
  killed by dropping its runtime. Every connection passes through a proxy in the harness that
  can cut it without closing it, as a dead link does. That includes the links between etcd
  members.
- A15. etcd's election timeout is 500 ms, as spec 002 A7 assumes.
- A16. The leader of etcd is moved to the node in control before each fault, so that what
  takes the node takes the leader too. That is the worst case for the interruption.
- A17. Messages between sites take 5 ms each way.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-01, INV-02, INV-04 | Shown on real etcd, with real clocks |
| INV-05, INV-06 | Decisions of field processors that get each command over two real paths |
| INV-15, INV-16 | Restart from a real file, and both sites cut off |
| INV-22, INV-23, INV-24 | The log on a real disk, over real links |
| INV-26, INV-27, INV-28 | Interruption measured |

## Acceptance criteria

- [x] AC1 (INV-01, INV-04): the etcd adapter gives the same answers as `MemoryStore` to random
  sequences of operations.
  Test: `integration inv_01_04_etcd_answers_as_the_model_does`.
- [x] AC2 (INV-01, INV-02, INV-04): with four lease managers on real etcd, frozen and cut off
  at random, there are never two holders at one moment and every tenure has a higher epoch.
  Test: `integration inv_01_02_04_never_two_holders`.
- [x] AC3 (INV-26, INV-27): the outage scenarios of specs 002 and 004 end with the right
  holder and an interruption below their limits.
  Test: `integration inv_26_*`, `integration inv_27_*`.
- [x] AC4 (INV-28): a planned handover interrupts control for less than a second.
  Test: `integration inv_28_planned_handover`, `integration inv_28_handover_called_off`.
- [x] AC5 (INV-05, INV-06): in every scenario no field processor applies a command below an
  epoch it has seen, or one command twice. Each command arrives over both sites.
  Test: `Record::check` in every scenario.
- [x] AC6 (INV-15): a field processor that is stopped and started shows what it showed.
  Test: `integration inv_15_16_24_what_is_on_disk_survives`.
- [x] AC7 (INV-16): with both sites cut off, the claims are held and then cleared.
  Test: the same.
- [x] AC8 (INV-22, INV-23, INV-24): after an outage the returned nodes have the same log and
  the same hashes as the others.
  Test: `Lab::wait_until_equal` after every scenario.
- [x] AC9: a log file that ends in half a record, or has a damaged one, loses nothing before
  it.
  Test: `node keeps_events_and_tries_over_a_restart`, `node half_an_entry_*`, `node damage_*`.
- [x] AC10 (INV-02): a command that waited in a frozen node beyond the fence is not sent.
  Test: `host inv_02_a_message_past_its_time_is_not_sent`.
  With real links: `integration inv_02_a_command_that_was_held_up_is_not_sent`.
- [x] AC12 (INV-26): if only the bus server of the active node fails, its neighbour takes
  over within the limit, and the returned node does not count as ready while it hears
  nothing.
  Test: `integration inv_26_active_node_bus_loss`, simulator scenario
  `active-node-bus-loss`, `core a_node_that_hears_nothing_is_not_ready`.
- [x] AC13 (INV-02): an uptime clock that failed once never gives a time again.
  Test: `host inv_02_a_clock_that_failed_once_never_goes_back`.
- [x] AC14 (INV-24): a backlog of several megabytes is made up for in messages that NATS
  accepts.
  Test: `core inv_24_a_large_backlog_comes_in_small_messages`.
- [x] AC11: `just integration` runs all of this and leaves no container behind. CI runs it.
  Test: the `integration` job in CI.

## Plan

1. `proto`: messages for the lease key, the session and the log file. `host`: clocks, files,
   bus.
2. `etcd`: the adapter and its contract test (AC1, AC2).
3. `node`: event log file, node host (AC9, AC10).
4. `fp-agent`: state file and host (AC6).
5. `integration`: harness, scenarios, `just integration`, CI (AC3 to AC8, AC11).

## Measured

On four cores, with everything on one machine, and etcd's leader at the node in control:

| Scenario | Control interrupted for | Limit |
|---|---|---|
| Active node loses power | 3.6 s | 5 s |
| Active node freezes for 6 s | 2.3 s | 5 s |
| Active site loses power | 3.9 s | 5 s |
| Active site cut off | 2.2 s | 5 s |
| Bus server of the active node stops | 0.2 s | 5 s |
| Standby site loses power | 0.06 s | 5 s |
| Partition, witness loss, active site cannot reach the cabinets | 0.06 s | 1 s |
| Planned handover | 0.38 s | 1 s |
| Handover called off | 0.56 s | 1 s |

Commands are sent every 50 ms, so nothing below 0.06 s can be seen.

## Handoff

- **Merged** into `main` with pull request 6, as 4dccff7.
- **Done:** all plan steps, and the findings of the review: a clock that fails once, a bus
  server that fails alone (A18), links that went on connecting after they were dropped,
  messages too large for NATS (A20), and a damaged length in the log file. `just check` and
  `just integration` pass.
- **Next:** nothing here.
- **Failing:** nothing.
- **Blocked:** nothing.
