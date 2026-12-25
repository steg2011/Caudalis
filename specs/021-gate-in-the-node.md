# Spec 021: The gate in the node, and the audited override

- Branch: `core/gate-in-the-node`
- Status: In progress
- ADRs relied on: 0015, 0011, 0002

## Goal

A handover to a newer release or road goes through the gate of ADR 0011 whoever asks for it, because
the node in control asks the gate itself. An administrator may override a mismatch for one handover by
giving a reason, and that is the only way past it. The audit log says who did it, when, why, between
which releases, and in which corridors the results differed.

## Out of scope

- A takeover after a failure. The gate cannot be asked when nobody is in control, and waiting for it
  would break INV-26. Stopping every node of a site is such a failure.
- Who is an administrator. Roles come with spec 026. Until then it is a supervisor, who is the only
  one who may hand over at all.
- How many steps are enough. That stays provisional (ADR 0016).

## Assumptions

- A1. The rule is one function in `crates/core/src/gate.rs`. The node in control decides by it, and
  `caudalis` uses the same one to say beforehand what the node will say.
- A2. To decide, the node in control must know what the others run and have found. Each node says so in
  the `Status` that it sends anyway, five times a second (`Status.standing`, new and optional). It is in
  that message and not in one of its own so that it can never be of another moment than `ready`.
- A3. A node that sends no `standing` is of the release before, so going there is the way back, and the
  gate is not asked (ADR 0011, step 4). The way back is never shut by what anybody has compared.
- A4. An override covers what follows from different results: the mismatch, limits that differ now, and
  steps that did not agree. It does not cover the rest: every node there must be ready, answer, run the
  same release and road, have repeated enough steps, and not lack measurements that the node in control
  has. None of these has anything to do with an algorithm that was changed on purpose.
- A5. An override is part of one request and is kept nowhere. If the handover is called off, or refused
  for another reason, the next one needs a new reason. A reason that was not needed is not recorded as
  an override.
- A6. How many steps are needed is now a setting of the node, `shadow-steps` in `node.conf`, with the
  same provisional default of 360. The node tells it in its status, and `caudalis` goes by that. The
  setting in `cli.conf` counts only if the node in control is of the release before, which has no gate.
- A7. `caudalis` refuses to send a reason to a node of the release before. That node would hand over
  without looking at it and without writing it down.
- A8. For a swap between equal sites the node asks what it asked before: that one node there is ready.
  `caudalis` still wants every node there to answer (spec 014, A6).
- A9. A refused request with a reason is in the audit log too, with the reason and why it was refused.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-26 | Not touched: a takeover after a failure does not ask the gate. |
| INV-28 | The gate is asked before the handover begins, from what is known already. It adds no waiting. |
| INV-29 | A node of the release before sends no `standing` and ignores it. See A3. |
| INV-30 | The comparison that the gate rests on. The rule is the same as before. |

## Acceptance criteria

- [ ] AC1 (INV-30): the node in control refuses a handover to a newer release or road until every node
  there has passed, and says why. Tests: `inv_30_*` in `crates/core/tests/gate.rs`, and
  `inv_30_a_node_refuses_what_the_gate_refuses` in `crates/sim/tests/configuration.rs`.
- [ ] AC2: with a reason, a mismatch alone does not keep control where it is. Anything else still does.
  The next handover without a reason is refused again. Tests: `an_override_*` in
  `crates/core/tests/gate.rs`.
- [ ] AC3 (INV-29): the way back, to a node of the release before, is never shut. Test:
  `inv_29_the_way_back_is_open` in `crates/core/tests/gate.rs`, and the mixed-release seeds.
- [ ] AC4: the audit log has who, when, the reason, both releases and the corridors. Tests:
  `an_override_leaves_a_trace` in `crates/api/tests/api.rs`, and the recorder's test.
- [ ] AC5: `caudalis handover SITE --override REASON` does it, and refuses where A7 says so. Tests in
  `crates/cli/src/handover.rs`.
- [ ] AC6 (INV-28, INV-30): in the lab, with real programs, a release that acts differently is refused by
  the API, and goes live with a reason that is then in the history. Test: in
  `crates/integration/tests/compose.rs`.

## Plan

1. Contract, and what each node tells of itself.
2. The rule in the core, and the node that enforces it.
3. API, audit log, `caudalis`.
4. Lab, runbooks, ADR 0011 and spec 014 pointers, handover and review queue.

## Handoff

- **Done:** code, tests and documents are written. The tests of the gate in `core`, of the handover in the simulator, and
  of the API, the CLI and `noded` passed before the branch was last merged with `fp-agent/timers`.
- **Next:** run clippy with all features, `just check`, `just sim`, `just integration` and `just lab-test`, none of which
  has been run in full here. Regenerate `docs/coverage.md`. Correct the text of AC6: the override with real servers is
  tried by `inv_28_30_a_release_that_differs_needs_an_override` in `crates/integration/tests/scenarios.rs`, because the
  lab in Docker cannot run a release that acts differently. There,
  `inv_28_30_an_upgrade_goes_from_one_site_to_the_other` asserts that the API refuses while steps are missing. Then tick
  the criteria that hold.
- **Failing:** nothing known. The two integration tests above are new or changed and have never been run.
- **Blocked:** nothing.
