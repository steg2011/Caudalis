# Spec 042: An independent audit

- Branch: `claude/ecstatic-lovelace-b07qbv`
- Status: Done
- ADRs relied on: 0002, 0003, 0004, 0007, 0013, 0015, 0018, 0021

## Goal

Nothing new. The whole repository was read once more by somebody who had not written it and had not seen the
work before: every crate, the plugins, the interface, `deploy/` and the workflow of CI. What that found and what a
failing test could prove was put right. What it found in code that needs a sign-off, or that waits for a decision,
is listed in the Handoff and in `docs/review-queue.md`, and was left as it was.

## Out of scope

- `crates/lease`, the acceptance of commands in `crates/fp-agent`, existing messages in `crates/proto`, the ADRs and
  `docs/invariants.md`. What was found there is reported, not changed (CLAUDE.md, "Needs human sign-off").
- The open questions of `docs/architecture.md`.
- Anything that can only be tried on a real machine, a real sign or a real network.

## Assumptions

- A1. A node counts another node as one that can still send it events for as long as it has heard of it within
  `join_timeout`, the time after which it gives up waiting anyway. One that has been silent for longer cannot hold
  a node back from control (INV-24, INV-26).
- A2. A site keeps the 1,000 newest proposals that nobody has confirmed. An older one is forgotten, and confirming
  it is refused as a proposal that is not known, which an operator sees when it has grown stale as well.
- A3. A gantry that carries a message sign and no speed sign shows no limit, so it hides none (INV-13), is no step of
  a taper, and is not where a driver from a ramp first sees a limit.
- A4. A feature that is marked as switched off but serves a device of the configuration is switched on when the
  manager starts, as one with no mark is (041 A5 the other way round).
- A5. A production node needs `history` and `audit-log` in its configuration (ADR 0015). A node of a test or of the
  lab may go without.
- A6. No network of a node may have a name that begins with `plugin-`: the lease of a plugin is kept under such a
  name, and a plugin must not be able to ask for the control lease.
- A7. An answer 504 to `caudalis handover` means that the node did not hear in time, not that it refused. The
  program says so and goes on waiting for the control to move.
- A8. The keys under `/etc/caudalis/tls/field` and `/etc/caudalis/tls/agent` are for the agent alone. The manager
  cannot read them, though it runs as the same user.
- A9. In the interface, a sign that a plan lets go is shown going back to what the algorithm wants, then to its
  fallback, then to its usual value, in the order of the slots (INV-10).

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-10 | The RTA driver's wait for an answer ends at its time though the line never falls silent. The interface predicts what a sign goes back to by the order of the slots. |
| INV-13 | A message sign alone is no speed sign: it hides no limit, and a drop past a ramp is looked for at the next speed sign. |
| INV-24, INV-26 | A site takes control without events that only a lost site had. |
| INV-28 | A handover whose answer came late is not reported as refused. |

## Acceptance criteria

- [x] AC1 (INV-24, INV-26): a node that is behind does not wait for events that only a node it no longer hears had.
  Tests: `inv_24_26_a_node_does_not_wait_for_what_only_a_lost_node_had`,
  `inv_24_26_a_site_goes_on_without_what_only_the_lost_site_had` (simulation).
- [x] AC2: proposals that nobody confirms are bounded, and an order made after a restart of the machine cannot have
  the ID of one made before. Test: `proposals_that_nobody_confirms_are_forgotten`.
- [x] AC3 (INV-13): a gantry with a message sign alone hides no limit and does not stand for a speed sign past a
  ramp. Tests: `inv_13_a_message_sign_alone_hides_no_limit`, `inv_13_a_drop_from_a_ramp_is_seen_past_a_message_sign`.
  A corridor with no lanes is refused when the road is read.
- [x] AC4: the manager switches on a feature that was off and now serves a device, and reads the load of a machine
  that has run for months. Tests: `a_feature_that_was_off_is_on_once_it_serves_a_device`, `reads_what_the_kernel_says`.
- [x] AC5: the conformance check finds a driver that refuses a request because another one is in progress. Test:
  the row `RefusesWhenBusy` of `crates/plugin-sdk/tests/driver.rs`.
- [x] AC6 (INV-10): the RTA driver's wait ends at its time on a line that never falls silent, and an answer of the
  wrong length is not taken for one. Test: `inv_10_a_line_that_never_falls_silent_does_not_hold_the_driver`.
- [x] AC7: a production node without an audit log does not start, and no network is named like the lease of a
  plugin. Tests: `a_production_node_has_an_audit_log`, and a row of the configuration errors in `crates/noded`.
- [x] AC8 (INV-28): `caudalis handover` goes on after an answer 504. Test:
  `inv_28_control_goes_and_people_hear_of_it`.
- [x] AC9 (INV-10): the interface shows what a sign goes back to by the order of the slots. Test: "a sign that a
  plan lets go shows what the algorithm wants, and its usual value only then" in `ui/src/signs.test.ts`.

## Plan

1. Read every area independently, and check each finding against the code before believing it.
2. For each finding outside the sign-off zones: a test that fails, then the repair. One commit for each crate.
3. Run `just check`, `just ui`, `just integration` and `just lab-test`.
4. Write down what was left.

## Handoff

- **Done:** all criteria, in ten commits. Found in order and not changed: no way for a fenced or standby node to send
  a command, the order of the acceptance checks in the cabinet, writing before driving, the rights and TLS of the API,
  the parsers of both sign protocols, and how the interface handles tokens and text from outside.
- **Also repaired, without a criterion:** `caudalis-bus-users.service` ran once more if the users changed while it
  ran; `just lab-play` passes its arguments on as they were given; the cache of the interface's job in CI could be
  saved empty; the directories of the agent's keys are closed to the manager.
- **Needed a sign-off or a decision, and has it:** the owner answered on 2026-12-27, and
  `specs/043-decisions-after-the-audit.md` carries the answers out. That is the command blamed for the value of
  another claim (`crates/fp-agent`), the lease held without knowing (`crates/lease`), the reserved numbers
  (`crates/proto`), the shadow gate's count over corridors, a sign with a fault that was answered as showing, the
  timing of both sign drivers, two gantries at one position, and the warnings of a plugin. The polkit rule stays as it
  is. The plan that held signs low as far as the corridor begins was no defect: it needs a road that is refused when it
  is read.
- **Failing:** nothing that a change caused. `inv_07_the_program_manages_a_real_machine` cannot run where `docker build`
  has no network, as in the session that did this.
- **Blocked:** nothing.
