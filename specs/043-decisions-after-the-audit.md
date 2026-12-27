# Spec 043: What the owner decided after the audit

- Branch: `claude/ecstatic-lovelace-b07qbv`
- Status: Done
- ADRs relied on: 0002, 0003, 0004, 0010, 0011, 0015, 0017, 0019, 0021

## Goal

The audit of spec 042 left three defects in code that needs a sign-off, and a list of questions. The owner answered
them on 2026-12-27. This spec carries the answers out: each defect has a test that failed and its repair, and each
decision is written down where it changes what the code does.

## Out of scope

- The polkit rule of the manager. It stays as ADR 0021 has it: start, stop and restart of all five units.
- The open questions of `docs/architecture.md`.
- Anything that can only be tried on a real machine, a real sign or a real network.
- `docs/invariants.md`. No invariant changed.

## Assumptions

A1 to A3 are in code that needs a sign-off, and have it: the owner said yes to each on 2026-12-27. The rest are his
decisions, or what was taken from them so that the work could go on. Those marked **to confirm** are a reading of an
answer that could be read in another way.

- A1. A command is answered for its own value. When another claim is the strongest and the controller refuses the
  value of that one, the command in hand is not rejected and its claim stays (INV-12, INV-14). It is answered as
  outranked, as any command is whose value is not the one that the sign is asked for.
- A2. A node that finds its own name on a lease that it did not know it had, and that is not ready, gives it back at
  once (INV-24, INV-26). One that is ready takes it up at once, as before. It gives it back to its own site, so a node
  of the other site waits `reserved_delay` after that, as after any release.
- A3. `pending_output = 6` in `DeviceState` is right. The frozen copy of the previous release, which reserved 6, was
  wrong and was corrected once. The test of compatibility reads `reserved` numbers now, and fails when a new schema
  gives one of them to a field or a value.
- A4. A sign with a fault that affects its display is not reported as showing what it was asked for (INV-12,
  INV-14), and it is made blank. The owner, on 2026-12-27: a faulty sign changes to what is intended if it is able,
  or it is blank; blank is the safe state of every sign, and whoever is in doubt goes blank. "Able" is read as: the
  sign reports no fault that may keep a driver on the road from reading it (039 A8, 040 A10). Both sign drivers make
  a sign with such a fault blank as soon as they see the fault, without being asked, and refuse every value for it
  but blank, with the fault as the reason. Once it is blank they send nothing more that changes it. The agent asks a
  sign that is not healthy even for the value it shows already (007 A15), and goes on asking for what the sign should
  show, so the sign has it again once the fault has gone. The operator sees the refusal, and the sign as blank and
  not healthy. This is the one case in which a driver changes a display by itself (007 A5). A sign that somebody at
  the cabinet has taken over, or that is disabled at its controller, is not touched.
- A5. The shadow gate counts each corridor by itself: the corridor that has least to show decides, for the rounds
  compared and for those that agreed (INV-30). A corridor that agrees does not stand in for another.
- A6. More than one `gantry` line for the same place of a corridor is one gantry: the same drivers read all its signs
  at once, whether they are speed signs or signs over the lanes, so they are one step of a taper and have one limit
  (INV-13; 036 A6 said so of speed signs that stand alone, and only with a rule for groups). A lane or a message sign
  named twice at one place is refused. An administrator is told of each such place when a version of the road is
  added, and can look at it before the version is used. The owner's answer was "depends on if lums or vss allow an
  admin to audit", read as: do not refuse such a road, treat the place as one, and give the administrator the list.
  He confirmed that reading on 2026-12-27.
- A7. A request to show a value goes ahead of the preparation of the NTCIP driver, which is done one exchange at a
  time. One answer that is missing or cut off by the deadline does not make a sign silent: only `TRIES` questions in a
  row without an answer do, and until then the driver keeps what it knows of the sign.
- A8. After a lost session the RTA driver takes it that the controller has forgotten every frame. It waits before it
  logs in again, 1 s at first and twice as long each time up to 30 s (007 A13). A sign that refused its faces is
  offered them again after 30 s. The revision that the driver gives a frame tells one picture from another.
- A9. What a plugin asks of the lease store and may not have is logged once in ten seconds, with the number that was
  left out.
- A10. ADRs 0019 and 0021 are Accepted.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-12, INV-14 | A command is not rejected for the value of another claim. A sign with a fault is not answered as showing a value. |
| INV-13 | Signs at one place are one step of a taper, whichever line names them. |
| INV-24, INV-26 | A node that is not ready does not sit on a lease that it holds without knowing. |
| INV-30 | A release has to agree in every corridor by itself before the gate opens. |
| INV-01, INV-02, INV-04 | Unchanged. The property test of the lease polls with nodes that are ready at some times and not at others. |

## Acceptance criteria

- [x] AC1 (INV-12, INV-14): a command is not blamed for the value of another claim. Tests:
  `inv_12_14_a_command_is_not_blamed_for_the_value_of_another_claim` in `crates/fp-agent/tests/slots.rs` and in the
  simulation, `crates/sim/tests/one_command.rs`.
- [x] AC2 (INV-24, INV-26): a lease that its holder may not have goes back at once. Tests:
  `inv_24_26_a_lease_that_its_holder_may_not_have_goes_back_at_once` in `crates/lease/tests/exclusion.rs` and in the
  simulation, `crates/sim/tests/lease.rs`; `a_node_that_was_told_it_holds_the_lease_waits_its_turn_afterwards`;
  `inv_01_02_04_one_authority_at_a_time` with nodes that are not always ready.
- [x] AC3: a schema that uses a reserved number is found. Test: `crates/proto/tests/compatible.rs`, which failed on
  `caudalis.field.v1.DeviceState = 6..6` before the frozen copy was corrected.
- [x] AC4 (INV-12, INV-14): a faulty sign takes nothing new but blank, and is asked even for what it shows. Tests:
  `inv_12_a_sign_that_is_not_healthy_is_asked_for_what_it_shows`, and
  `inv_14_a_faulty_sign_is_blank_and_takes_nothing_else` in both drivers. `a_faulty_sign_in_local_control_is_left_alone`
  (NTCIP).
- [x] AC5 (INV-30): a corridor that agrees does not stand in for another. Test:
  `inv_30_a_corridor_that_agrees_does_not_stand_in_for_another`.
- [x] AC6 (INV-13): gantry lines at one place are one gantry, and the administrator is told. Test:
  `inv_13_gantry_lines_at_one_place_are_one_gantry`, and two rows of `mistakes_are_refused`. In the lab,
  `inv_15_18_the_road_changes_one_site_after_the_other` reads the list for the freeway. The road files of the
  repository have such places, all pairs of speed signs that `group-within` put together before, so no plan changed.
- [x] AC7: the NTCIP driver. Tests: `preparation_holds_up_a_value_for_one_exchange_only`,
  `one_missed_answer_is_not_a_silent_sign`, `a_sign_that_is_gone_is_silent_after_two_questions`.
- [x] AC8: the RTA driver. Tests: `after_a_lost_session_the_frames_count_as_forgotten`,
  `a_driver_waits_before_it_logs_in_again`, `a_sign_that_refused_its_faces_is_offered_them_again`,
  `different_pictures_have_different_revisions`.
- [x] AC9: a plugin cannot fill the log. Test: `a_plugin_cannot_fill_the_log_with_refusals`.

## Plan

1. For each answer: the test that fails, then the repair. One commit for each crate.
2. `just check`, `just ui`, `just sim`, `just integration` and `just lab-test`.
3. The specs that the answers change (006, 036, 039, 040), the review queue and the handover.

## Handoff

- **Done:** all criteria.
- **Looked into, and no defect:** a plan that ends in a zone more than one step below the zone before it held the signs
  of a later plan upstream low as far as the corridor begins (042, Handoff). It happens only on a road whose usual limit
  drops by more than the largest step between two signs, and such a road is refused when it is read (`too_steep`). The
  test that showed it had built its road by hand. Nothing was changed.
- **Confirmed by the owner on 2026-12-27:** A6. A4 was changed by his answer: a faulty sign is made blank, not left as it
  is.
- **To confirm:** a sign that is well and refuses a value keeps what it showed, as before (007 A4, INV-14): the controller
  says what it shows, so nobody is in doubt. Making it blank instead would change how the agent takes a refusal, which
  needs a sign-off.
- **To confirm, smaller:**
  - RTA: code FF, "an earlier fault is still there", counts as a fault of the display, with 01, 08, 0F, 10 and 11. From a
    lost session until the next status the driver reports no value for a sign.
  - NTCIP: the number of questions without an answer is kept from one call to the next, so two short calls can end a
    sign that one long call would have ended. The longest wait for a value is a poll and one step of the preparation.
  - Lease: when the store names the node as holder with epoch 0, the node cannot give the lease back and reads again
    every `read_every`, as before.
- **Not changed:** the polkit rule, by the owner's answer.
- **Failing:** nothing that a change caused. `inv_07_the_program_manages_a_real_machine` cannot run where `docker build`
  has no network, as in the session that did this.
- **Blocked:** nothing.
