# Spec 007: Plugin SDK and a sample driver process

- Branch: `m7/plugin-sdk`
- Status: Done
- ADRs relied on: 0002, 0003, 0004, 0005, 0009, 0010

## Goal

Drivers and integrations are processes of their own that talk over the bus, so that a faulty
one takes nothing else down (ADR 0010). This adds the contract, a Rust SDK for it, the field
processor's side of a driver, the lease for integrations that may run only once, a conformance
check for plugins in any language, and one sample driver.

## Out of scope

- Real sign protocols. The sample drives an invented sign that is a file.
- Bus credentials per plugin (M10), Quadlet files, the plugin manager and the lab flag (M9).
- Signing. Who may sign is an open question.
- Detectors behind a driver process. The port for them exists in `crates/fp-agent`; the
  contract gets a message when the first detector driver is written.

## Assumptions

Drivers:

- A1. A device driver runs in the cabinet beside the field processor agent, because the field
  processor runs the southbound drivers (`docs/architecture.md`). It reaches the agent over a
  small NATS server in the cabinet that listens on the loopback address only. So the
  protocol is one from end to end (ADR 0004), and credentials can limit a driver.
- A2. The configuration of the agent says which driver has which devices. A driver cannot
  claim a device. Subjects: `driver.<driver>.<device>.show` to the driver,
  `driver.<driver>.<device>.shown` back, and `driver.<driver>.status`.
- A3. The agent waits up to 300 ms for a driver to show a value, and takes no other command
  meanwhile. That keeps what spec 001 and 003 prove: an acknowledgement says what the
  controller did. A driver that misses an answer is not asked again until its next status, so
  one that hangs costs the cabinet 300 ms and not that much per sign. The agent has a thread
  of its own, so the sessions with the sites do not wait with it. A cabinet with many signs
  behind a slow driver takes the sum of their times for a plan, which must stay below the
  plan's timeout.
- A4. No answer is reported as a refusal, with the reason. The sign may show the new value all
  the same. So the driver also says twice a second what each sign shows, and the agent has any
  sign corrected that shows something else than it should. Until then the sign counts as
  faulty.
- A5. A driver touches no sign when it starts, and showing again what a sign shows already
  must not blank it. The agent does not ask for a value that the driver reports as shown. So
  restarting either process changes nothing on the road (INV-15). A sign with a fault of its
  display is the exception: its driver makes it blank (spec 043, A4). If the driver comes later
  than the agent, the agent holds on to what it had saved, a command included whose outcome it
  does not know. Whoever repeats that command is told that it is not settled.
- A6. A driver that has said nothing for 2 s is gone, and its devices are faulty. At its start
  the agent waits up to 3 s for its drivers before it shows the saved outputs.

- A13. A sign that shows the wrong thing is corrected, one at a time. If that fails, the pause
  before the next try grows from 1 s to 30 s. The agent asks one refusing controller a second.
  Otherwise dead signs would keep a slow driver busy, and healthy ones would get no answer.

- A14. What became of a command goes to disk within a tick of the agent, about a tenth of a
  second. If the power fails before that, and the controller refuses the command after the
  restart, the command is dropped although it was acknowledged. Its repetition is then answered
  with the refusal, and an alarm names the sign.
- A15. A command for what a sign shows already is passed on to the sign if that is not healthy,
  so nothing is acknowledged for a sign that has failed.

Integrations at a site:

- A7. An integration runs on every node and talks only to the bus server of that node. It has
  no access to etcd. It asks the node to carry out operations on the lease named after it,
  and the node passes them on. The node chooses the scope, the node name and the site, and
  limits the TTL to 10 s, so a plugin can reach no lease but its own. The
  lease IDs are mapped to a range that no node uses, by a hash that nobody can aim, because to
  etcd an ID is all it takes to keep a lease alive. A plugin can take and release its lease
  ten times at once and then once a second. Each time stays in etcd's history, so etcd needs
  automatic compaction in any installation (M9).
- A8. The SDK contains the same lease manager as the core, so the same fence. `active` and
  `standby` are callbacks. Before anything that only one may do, the plugin asks the guard
  that it got with `active`, because a process may be frozen at any point (ADR 0003).
- A9. The lease of an integration is independent of the control lease. It may be active at the
  other site.

General:

- A10. The SDK is `crates/plugin-sdk`. Plugins are under `plugins/`, in the same workspace for
  now. The contract is `caudalis/plugin/v1/plugin.proto`, and plugins in other languages need
  only that and the subjects.
- A11. `caudalis-conformance` checks a running driver against the contract. It shows values on
  the driver's signs, so it is for a test bench.
- A12. The sample driver takes its settings from the environment.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-01, INV-02, INV-04 | One active instance of an integration, through the same lease manager |
| INV-14 | A refusal by a controller behind a driver process |
| INV-15 | Restarts of the agent or the driver change no display |
| INV-10 | A sign that shows something else is corrected |

## Acceptance criteria

- [x] AC1 (INV-10): after any sequence of commands, lost requests, lost answers, driver
  restarts and signs that change by themselves, once messages pass again every sign shows what
  the agent believes.
  Test: `fp-agent inv_10_every_sign_comes_to_show_what_the_agent_believes`.
- [x] AC2: a driver that does not answer costs one wait, not one for each sign.
  Test: `fp-agent a_driver_that_hangs_costs_one_wait`.
- [x] AC3 (INV-14): a value that the sample driver refuses is acknowledged as refused by the
  controller, with the reason, over a real bus and a real process.
  Test: `sample-sign inv_14_15_33_a_driver_in_a_process_of_its_own`.
- [x] AC4 (INV-15): killing and restarting the driver process, or the agent, changes no sign. A
  sign whose display was lost is corrected when the driver is back.
  Test: the same, `fp-agent inv_15_a_restarted_driver_is_told_only_what_is_not_so`.
- [x] AC5: a driver that is gone makes its devices faulty in the reports, and healthy again when
  it returns.
  Test: the same.
- [x] AC6 (INV-01, INV-02, INV-04): of four instances of an integration at most one is active at
  any time, across the loss of the node it runs on, with rising epochs, and a frozen instance
  finds its guard closed.
  Test: `plugin-sdk inv_01_02_04_one_integration_at_a_time`,
  `integration inv_01_04_one_integration_is_active`.
- [x] AC7: a node refuses lease operations of a plugin that are malformed, and lets it reach
  only its own scope.
  Test: `node what_makes_no_sense_is_not_asked`,
  `node inv_01_a_plugin_reaches_only_its_own_lease`.
- [x] AC8: the conformance check passes for the sample driver, and fails for a driver that
  breaks any one rule.
  Test: `plugin-sdk each_broken_rule_is_found`, `sample-sign the_sample_keeps_to_the_contract`.

- [x] AC9 (INV-15, INV-12): if the driver starts later than the agent, every sign comes to show
  what was saved, an acknowledged command is not lost, and what is right is not touched.
  Test: `fp-agent inv_10_12_15_signs_slots_and_answers_agree` (property test of the agent, the
  link and a driver together),
  `fp-agent inv_12_15_a_controller_that_starts_last_loses_no_command`,
  `fp-agent inv_12_15_a_command_waits_for_a_driver_that_starts_late`,
  `fp-agent inv_15_a_driver_that_comes_late_is_told_what_was_saved`,
  `sample-sign inv_10_15_a_driver_that_starts_late`.
- [x] AC10 (INV-10, INV-14): an acknowledgement is true whatever is on the bus at the moment: a
  status right behind an answer, a correction under way, a late answer of another driver.
  Test: `fp-agent inv_10_a_sign_that_answers_late_is_not_brought_back`,
  `fp-agent inv_12_a_failed_sign_acknowledges_nothing`,
  `fp-agent inv_10_a_status_behind_an_answer_undoes_nothing`,
  `fp-agent inv_10_a_correction_under_way_does_not_undo_a_command`,
  `sample-sign inv_14_an_answer_of_another_driver_does_not_count`,
  `sample-sign inv_10_the_agent_does_not_undo_its_own_command`.
- [x] AC11: signs that fail do not keep healthy signs of the same driver from an answer.
  Test: `fp-agent a_sign_that_cannot_be_corrected_is_left_alone_for_a_while`,
  `fp-agent refused_signs_are_asked_again_one_at_a_time`,
  `sample-sign signs_that_fail_do_not_keep_others_from_an_answer`.
- [x] AC12: a slow driver costs no session with a site, and no acknowledgement is lost.
  Test: `sample-sign a_slow_driver_costs_no_session`.
- [x] AC13 (INV-01): a plugin cannot fill the lease store.
  Test: `node a_plugin_cannot_fill_the_lease_store`,
  `integration inv_01_04_one_integration_is_active`.

## Plan

1. `proto`: the contract. `fp-agent`: the driver link without I/O (AC1, AC2).
2. `plugin-sdk`: drivers, conformance. `plugins/sample-sign`. (AC8)
3. `fp-agent`: the driver link over the bus.
4. `plugin-sdk`, `node`: the lease for integrations (AC7).
5. `integration`: the sample as a process, single-active over real nodes (AC3 to AC6).

## Handoff

- **Merged** into `main` with pull request 8, as 9512318.
- **Done:** all plan steps. `just check` and `just integration` pass.
- **Reviewed** by a fresh agent, and the fixes by another. What they found is fixed: AC9 to AC13
  are new, and two property tests carry every message apart.
- Later, the audit of milestone 18 found that late answers could count for the wrong command (pull request 25).
- **Next:** decide who may sign plugins. A message for what detectors measure is missing in the contract.
- **Failing:** nothing.
- **Blocked:** nothing.
