# Spec 042: Devices on the network go to another field processor when theirs fails

- Branch: fp/failover
- Status: Done, waits for the owner before it is merged
- ADRs relied on: 0022 (Proposed), 0003, 0004, 0005, 0006, 0010, 0013, 0016

## Goal

A sign controller on the network keeps working when its field processor is off: another one drives it, none gets more than it can carry,
and it goes home when its own is back.

The owner asked for this on 27 December 2026, with Nx Witness as the example.

## Out of scope

- Detector stations. No driver can read any yet.
- Devices that are wired to a cabinet. They never move.
- Moving a device by hand, and choosing an order of field processors for each device.
- Taking devices from a field processor that runs but whose driver does not.

## Assumptions

- **A1** `shared SIGN...` in `fp-agent.conf` names the devices that other field processors may drive as well. Each one that may take a device has its
  `device` line and `driver` too, and names it as shared. `most-devices N` is the limit, 64 if it is absent.
- **A2** A field processor with shared devices asks every 5 s, and every second until it has an answer: what it holds and under which terms,
  what it could hold because the driver for it runs, how many other devices it has, and its limit.
- **A3** The right lasts 75 s from when the question was asked. The node in control gives a device to another after 90 s, which leaves 15 s for
  clocks that run at different speeds and for a sign that is being asked at that moment.
- **A4** A node that has just taken control renews what a field processor says it holds, at once. It gives a device to somebody new only 90 s after
  it took control, because a right that the last controller gave may still count, or when the holder says to it that it let go.
- **A5** PROVISIONAL: a device goes home after its field processor has been there for 5 minutes, and only if no plan and no operator
  has anything on it.
- **A6** Among those with room the device goes to the one that is least full for its limit. A tie goes to the first by name. Devices at home elsewhere
  count for their home too.
- **A7** PROVISIONAL: 64. Measured on 27 December 2026 with `just capacity`: the agent and the RTA driver as processes, with simulated controllers on TCP,
  one speed sign each, that take 10 ms for each answer.

  | Controllers | Driver at rest | Agent at rest | All signs changed after |
  |---|---|---|---|
  | 16 | 0.4 % of a processor, 5 MB | 0.6 %, 4 MB | 0.6 s |
  | 32 | 1.0 %, 5 MB | 0.6 %, 5 MB | 1.2 s |
  | 64 | 1.6 %, 7 MB | 0.6 %, 5 MB | 2.3 s |
  | 128 | 2.2 %, 9 MB | 0.6 %, 5 MB | 4.8 s |
  | 250 | 4.2 %, 14 MB | 0.8 %, 5 MB | 9.2 s, and 21 of 1,250 commands expired |

  So time is the limit, not the processor or the memory: the agent asks one sign after the other, about 36 ms each. A plan has 5 s for all
  signs (ADR 0016), which 128 just meet. 64 leaves half of that for controllers that are slower. This was a PC. An ARM64 field processor is slower, but
  almost all of the time is spent waiting. **Not measured on a real field processor or controller.**
- **A8** The unit of a driver allows 160 tasks, because it has a thread for each controller, and no longer 64.
- **A9** The state of a field processor (`DeviceState`) gets the term, which is a new field in an existing message.
- **A10** An operator is told when devices have moved, in either direction, and when there is no room for some.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-05, INV-06 | Hold for a device over all field processors, because a term is a number in its sequence |
| INV-15 | A restart changes no display. A shared device is driven again once there is a right |
| INV-16 | Unchanged, and over before a right runs out |
| INV-21 | Who holds a device is known from the field processors only |
| INV-33 | A new holder that is not told what the device should show has it blank |

## Acceptance criteria

- [x] **AC1** With a field processor off for good, its shared signs show what their plan wants on others within 100 s, never blank or change in
  between, and take commands. Its wired signs stay. Nobody gets more than their limit (simulation).
- [x] **AC2** INV-05, INV-06: over thousands of random runs with field processors, sites, links and clocks failing, no two ever have the right to one device at the same
  time, no old command is applied, and at the end every shared device has a holder.
- [x] **AC3** When it is back, the devices go home after 5 minutes, but none that a plan is on.
- [x] **AC4** INV-16: with both sites lost, shared signs go blank as others do, and are driven again when a site is back.
- [x] **AC5** INV-15: a restart of the agent changes no display of a shared sign. A change of control moves none.
- [x] **AC6** With too little room, those that fit move and an operator is told of the others.
- [x] **AC7** A driver has no connection to a controller that its field processor has no right to.
- [x] **AC8** On a real bus with real programs: one agent is killed, and its shared sign takes a command through the other.
- [x] **AC9** The page "Field processors" shows for each how full it is, which devices it has from others, and whether the others have
  room for its own.

## Test plan

| Criterion | Test |
|---|---|
| AC1, AC3 to AC6 | `crates/sim/tests/sharing.rs` |
| AC2 | the same, and `caudalis-sim run`, class `sharing`, with a check over the whole history |
| AC7 | `crates/plugin-sdk/tests/attend.rs`, `crates/fp-agent/tests/holding.rs` |
| AC8 | `crates/integration/tests/sharing.rs` |
| AC9 | `who_drives_the_shared_signs_is_shown` in `crates/api/tests/api.rs`, and tried in a browser |

## Handoff

- **Done:** everything above. 4,000 random runs with shared signs show no violation.
- **Shown to fail without the new rules:** without the refusal in `on_command`, 298 of 300 random runs fail, and one scenario. If a right never
  runs out, 14 of 300 and three scenarios fail.
- **Next:** the owner's word before merging. Then the figures of A7 on a real field processor.
- **Approved by the owner on 27 December 2026, for this branch:** the check in `on_command` that refuses a command for a shared device without
  a right to it, and the two new optional fields in `DeviceState`. Merging needs their word again.
- **Failing or blocked:** nothing. ADR 0022 is Proposed.
- **Never tried on a real field processor or sign.** Whether one can reach a sign of another over the network of the owner is not known.
