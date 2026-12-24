# Spec 002: Lease and fencing

- Branch: `m2/lease-fencing`
- Status: Done
- ADRs relied on: 0001, 0002, 0003, 0004

## Goal

Two sites of two nodes each compete for one control lease, with a witness to break ties. The
holder commands the road through both sites' gateways and stops by itself when it cannot
renew. Any single failure hands control over within 5 seconds, and at no moment can two
nodes command.

## Out of scope

Planned handover and the readiness gate (spec 004). The break-glass procedure for a double
failure, which is an open question. A real etcd client. The standby's shadow algorithms,
because there are no algorithms yet. TLS and credentials.

## Assumptions

- A1. The interface to the lease store is a pair of messages, `StoreRequest` and
  `StoreReply`. The lease manager emits one and is given the other. The simulator answers
  them from `MemoryStore`; an etcd adapter will answer them from etcd.
- A2. Timings: TTL 2 s, renewal every 400 ms, request timeout 250 ms, self-fence 300 ms
  before the TTL runs out, standby reads every 150 ms. The holder can therefore try its two
  local etcd members and the witness before its fence.
- A3. The self-fence deadline is counted from when the request was sent, on the holder's own
  uptime clock, using the remaining time the store reports. It needs clocks that run at
  about the same rate, not clocks that agree. The margin covers a 15% rate error. The uptime
  clock cannot be set and must count time spent suspended: `CLOCK_BOOTTIME` on Linux. The
  wall clock is used only for command expiry.
- A4. "Prefer a local peer" (ADR 0002) means that when the lease comes free, a node at the
  last holder's site tries at once and a node at the other site waits 300 ms more.
- A5. A holder whose fence has passed may resume under the same epoch if the store then
  confirms that it still holds the lease. No other node can have held it in between.
- A6. The client picks the lease ID, as etcd allows. A repeated acquire is then harmless if
  the first reply was lost.
- A7. The simulated etcd is one linearizable store that answers only while an elected leader
  reaches three of the five members. Losing the leader takes 500 to 1000 ms to repair, and
  the new leader restarts the TTL of every lease and adds an election timeout, as etcd
  does. A lease that has run out is freed by a check every 500 ms. This assumes etcd is tuned
  to a 500 ms election timeout, with pre-vote on.
- A8. An etcd member that cannot reach the leader does not answer. The client times out and
  tries its next endpoint. This is worse than etcd's usual quick error.
- A9. The NATS client is expected to report when a session comes up or goes down. The
  simulator plays that part: one session per site from each field processor, moved to the
  site's other node when its node stops answering for 2 s. The server notices a dead
  connection up to 2 s after the field processor does, so sessions carry an ID.
- A10. A gateway without a session to the field processor drops the command silently. The
  other node or site has the session.
- A11. A gateway sends each acknowledgement to all four nodes. Only the node that issued the
  command recognises it.
- A12. An interruption is measured as the longest gap between commands applied on the road,
  with an operator trying every 50 ms.
- A13. A real etcd adapter does not exist yet. `lease/src/store.rs` states what it must do
  where etcd has no single call for an operation. The timings here are modelled, not
  measured.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-01 | Lease manager and store. Checked over every history. |
| INV-02 | Self-fence deadline, checked at the moment a command is issued. |
| INV-04 | The store increments the epoch with every new lease. |
| INV-08 | Commands go through both sites' gateways. |
| INV-09 | Now with real takeovers. |
| INV-26 | Scenario suite with timing assertions. |
| INV-27 | Scenario suite. |

## Acceptance criteria

- [x] AC1 (INV-01): No two nodes ever have authority at the same moment, under partitions,
  pauses, clock offset and clock drift.
  Test: `lease inv_01_02_04_one_authority_at_a_time`, `sim random_runs_keep_every_invariant`.
- [x] AC2 (INV-02): A holder cut off from the quorum issues nothing after its fence deadline,
  and the deadline comes before any other node acquires the lease.
  Test: `lease inv_02_fence_comes_before_the_lease_can_run_out`, `sim inv_02_an_isolated_holder_stops_before_the_next_starts`.
- [x] AC3 (INV-02): A holder that is paused past its lease issues nothing when it resumes.
  Test: `sim inv_02_a_frozen_holder_commands_nothing_when_it_wakes`.
- [x] AC4 (INV-04): Epochs strictly increase over repeated takeovers.
  Test: `lease inv_04_*`, `sim inv_04_epochs_increase_over_repeated_takeovers`.
- [x] AC5 (INV-08): With the active site cut off from a cabinet, commands still arrive
  through the other site.
  Test: `sim inv_08_commands_travel_through_both_sites`.
- [x] AC6 (INV-26): Loss of the active node, the active site, the witness or the inter-site
  link interrupts control for at most 5 s, whichever member leads etcd.
  Test: `sim inv_26_27_every_scenario_ends_as_it_should`.
- [x] AC7 (INV-27): Loss of the witness alone, or of the inter-site link alone, does not
  change the holder.
  Test: as AC6.
- [x] AC8: After the active node is lost, its local peer takes over.
  Test: as AC6, and `lease a_node_at_the_last_holders_site_goes_first`.
- [x] AC9: A site cut off from both the other site and the witness stops commanding, and
  the other site takes over.
  Test: as AC6, and `sim inv_02_an_isolated_holder_*`.
- [x] AC10 (INV-05, INV-09): No history interleaves two epochs at a field processor.
  Test: `sim random_runs_keep_every_invariant`.
- [x] AC11: Each new checker reports a violation when given a history that contains one.
  Test: `sim tests/checkers.rs`.

- [x] AC12 (INV-01, INV-02): Setting the holder's wall clock, in either direction, does not
  move its fence.
  Test: `sim inv_02_setting_the_clock_does_not_move_the_fence`, `core inv_02_nothing_is_issued_without_a_valid_lease`.
- [x] AC13 (INV-08): A field processor that reconnects before the server notices the old
  connection is dead stays reachable.
  Test: `gateway a_late_disconnect_leaves_the_new_session_alone`, `sim a_quick_reconnect_leaves_a_working_session`.

## Plan

1. `lease`: store messages, in-memory store, manager, property tests.
2. `core`: tie the lease to the command desk, so nothing is issued without authority.
3. `gateway`: field processor sessions.
4. `sim`: four nodes, etcd model, sessions, fault injector, new checkers.
5. Scenario suite, in `just check` for a few seeds and in `just sim` for many.

## Handoff

- **Merged** into `main` with pull request 3, as a6de8c9.
- **Done:** all plan steps, and the review's findings. `just check` and `just sim` (9,500
  runs) pass. The longest interruption in any scenario was 4.06 s, on loss of the active
  site; the limit is 5 s.
- **Next:** nothing here. Milestone 18 changes how the epoch goes on after a loss of the store (spec 018).
- **Failing:** nothing.
- **Blocked:** nothing.
- **Found by the review:** the fence ran on the wall clock, so setting that clock back gave
  two commanding nodes. A late disconnect removed a field processor's new session. The
  simulated etcd freed leases sooner than etcd does, and its links were never bad.
- **Found by the property test:** a delayed acquire could start a second tenure under an old
  lease ID, which the first holder then renewed and used under its old epoch. Renewals now
  name the epoch as well.
