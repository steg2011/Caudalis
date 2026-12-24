# Spec 001: One command end to end

- Branch: `m1/one-command`
- Status: In progress
- ADRs relied on: 0003, 0004, 0005, 0012

## Goal

One operator command travels from the core, through a field gateway, to the field processor
agent, and is applied to a simulated speed sign, lane-use sign or message sign. The agent
rejects stale, duplicate and expired commands. The simulator that proves this is built
here: virtual clock, network, sign controllers, command generator, history, invariant
checkers and seed replay.

## Out of scope

The lease and the second site (spec 002). Slots, claims, plans, permissive frames and local
fallback (spec 003). Real NATS, TLS and southbound drivers.

## Assumptions

- A1. Services are state machines with no I/O of their own. Each call takes the current time
  as an argument and returns the messages to send. This meets the CLAUDE.md rules on
  injected clocks and replaceable network I/O: the simulator is one host, and a NATS host
  comes later.
- A2. `Timestamp` and the identifier types live in `crates/proto`, because every message
  uses them and the workspace layout has no shared crate.
- A3. The highest epoch seen is kept for the whole field processor, not per device. INV-09
  is stated per field processor, and one takeover applies to all of them.
- A4. A well-formed command with a higher epoch raises the highest epoch seen even if it is
  then rejected, for example as expired. INV-05 says "seen", not "applied".
- A5. Checks run in the order epoch, sequence, expiry. A late second copy of the command
  that is on display is therefore reported as already applied, not as expired.
- A6. The agent holds one sequence number per device (ADR 0003), so it can recognise only
  the last applied command as a duplicate. An older one is reported as a stale sequence.
  Either way it is not applied.
- A7. A command is valid while the agent's clock is before its expiry time. At exactly the
  expiry time it has expired. ADR 0003 asks for a clock tolerance setting; its default is 0.
- A8. Sequence numbers restart at 1 in each epoch. ADR 0003 orders them together with the epoch.
- A9. The core does not retry a command that nobody acknowledged. It reports it as
  unconfirmed once it has expired. The operator decides whether to send it again.
- A10. The agent saves its state before it drives a sign. If it cannot save, it refuses the
  command. A restart then shows the newer of the two values and never replays an old command.
- A11. If the controller refuses a value, the sequence number is still used up and the
  sign keeps what it was showing.
- A12. The simulator is a small event queue of our own, not `turmoil`. The services do no
  I/O, so there are no sockets for `turmoil` to intercept, and a single-threaded queue makes
  a run a plain function of its seed.
- A13. The epoch is a setting of the core until spec 002. The simulator changes it part way
  through a run, to put two epochs in flight.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-03 | Defines the command message. Gateway and agent both refuse one with a field missing. |
| INV-05 | Agent acceptance check. |
| INV-06 | Agent acceptance check and duplicate acknowledgement. |
| INV-07 | Agent acceptance check. |
| INV-09 | Follows from A3; checked over every simulated history. |
| INV-15 | Partly: accepted commands survive a restart. Claims follow in spec 003. |

## Acceptance criteria

- [ ] AC1 (INV-03): The gateway refuses a command missing its epoch, sequence, expiry or
  source class, and names the field. The agent refuses it too.
- [ ] AC2 (INV-05): No command with an epoch below the highest seen is ever applied.
- [ ] AC3 (INV-06): No command at or below the last applied sequence is applied, and a
  repeat of the last applied one is acknowledged as already applied.
- [ ] AC4 (INV-07): A command is applied 1 ms before its expiry and refused at it. The
  default validity is 10 seconds.
- [ ] AC5 (INV-09): Epochs applied at a field processor never decrease.
- [ ] AC6: In a run without faults, every command is applied, confirmed to the core and
  shown on a speed sign, a lane-use sign and a message sign.
- [ ] AC7 (INV-15): Restarting the agent changes no display, and a command seen before the
  restart is still refused after it.
- [ ] AC8: The same seed gives a byte-identical history, and `just sim-replay <seed>` prints it.
- [ ] AC9: Each checker reports a violation when given a history that contains one.
- [ ] AC10: A gateway drops an acknowledgement for a device that does not belong to the
  field processor that sent it.

## Plan

1. Messages, identifiers and the shape check in `proto`.
2. Agent acceptance, with property tests against a reference model.
3. Core sequencer and command tracking. Gateway routing.
4. Simulator: clock, network, signs, generator, history, checkers.
5. `just sim` and `just sim-replay`, and a fast suite in `just check`.

## Handoff

- **Done:** spec; plan steps 1 to 3 (`proto`, `fp-agent`, `core`, `gateway`).
- **Next:** plan step 4, the simulator.
- **Failing:** nothing.
- **Blocked:** nothing.
