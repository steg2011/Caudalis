# Spec 014: Status, handover and upgrades from the command line

- Branch: `m14/admin-cli`
- Status: Done
- ADRs relied on: 0001, 0002, 0009, 0011

## Goal

An administrator sees with one command how the installation is, moves control on purpose with
another, and is led through an upgrade one site at a time by a third. The gate of ADR 0011 is asked
every time that control goes to something newer, and there is no way around it in this program.

## Out of scope

- Installing anything on a machine. Packages, images and the operating system are put there by
  whatever the customer uses. This program says where and when.
- Firmware of field processors in rings, and its two images (ADR 0011). No milestone has them.
- An alarm when an upgrade is left half done.

## Assumptions

- A1. `caudalis upgrade` changes nothing. It works out from what the nodes say which step comes
  next, and what keeps it from being taken. So it can be run by anybody, at any time, from any
  machine, and there is no state of an upgrade that could be wrong or lost.
- A2. The one step that this program takes is `caudalis handover SITE`, for an upgrade, for a new
  version of the road, for the monthly swap and for the way back. It works out itself which of them
  it is. Control goes to something newer if a node there has a higher release, or a road that was
  staged there later, whatever its number is. Then the gate is asked. Otherwise it is not, because
  the way back must never be shut (ADR 0011, step 4). A road that has been taken back is newer too,
  if a node still runs it: it must not come back.
- A3. Releases are compared as numbers between dots. The node's own release is that of the build.
  Only a lab may give another name, with the setting `release`, to play an upgrade.
- A4. The gate asks every node of the site, since any of them may take control. Each must answer, be
  ready, run the same release and road as the others there, and have what spec 006, A11 asks.
  **Provisional:** 360 steps, which are an hour. `shadow-steps` in `cli.conf` changes that, but not
  to zero.
- A5. A round in which neither node has measured anything counts as one that agreed. No detector can
  be connected yet (spec 007), so without this no installation with a detector station on its road
  could ever be upgraded. The limits must be the same in such a round. A node that measures nothing
  while the other does is still kept out, and its quiet rounds until then count no more. The
  gate then says in how many rounds nothing was measured, for a person to judge.
- A6. The way back asks only for one node that is ready there. The monthly swap also wants an answer
  from every node there: a silent one could take control with a release that nobody knows. After each
  handover the program checks that the node in control runs what it did when the gate was asked.
- A7. **Superseded by spec 021 (ADR 0015): the node asks the gate itself.** The gate is in this program and not in the node. The operator API still hands over for a
  supervisor who calls it directly. A node that refused could refuse the way back because of a
  mistake in the new release, which is when it is needed most.
- A8. A step of the upgrade that is waiting is no failure. A gate that is shut is one for
  `handover`, whose exit code says so.
- A9. The soak period starts when a node of the new release has taken control and none of the old
  one has since. The audit log knows that (spec 012). If an epoch is missing in it, the period starts
  after that one, which may be too late but never too early. Without a history the program says that
  it does not know. **7 days** by default (ADR 0011), and `soak-days` in `cli.conf` changes it. Nothing
  enforces it.
- A10. `status` says what a person should look at: a node that does not answer or is not ready,
  nobody or two in control, a road that waits, a history that is not written, a mismatch in shadow,
  more than two releases at once. It succeeds even then, since looking was what was asked.
- A11. `caudalis config stage` refuses a new road while two releases run, because the old site would
  then have something newer and the way back would be shut.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-26 | A handover that fails leaves control where it was. |
| INV-28 | The time that a handover took is measured and told. |
| INV-29 | More than two releases at once are reported. |
| INV-30 | The gate is what the shadow comparison is for. |

## Acceptance criteria

- [x] AC1: `status` shows every node, also those that do not answer, and names every problem of A10.
  Test: `cli a_status_names_every_node_and_every_problem`.
- [x] AC2 (INV-28): `handover` moves control, waits until a node there has it and says how long that
  took. If it fails it says why and where control is.
  Test: `integration inv_28_30_an_upgrade_goes_from_one_site_to_the_other`, `cli
  inv_28_control_goes_and_people_hear_of_it`, `inv_28_a_handover_that_is_called_off_is_told`.
- [x] AC3 (ADR 0011, INV-30): control does not go to a newer release or a newer road unless every
  node there has passed the gate. The reasons are told for each node.
  Test: `cli inv_30_nothing_newer_goes_through_a_gate_that_is_shut`,
  `inv_30_a_newer_road_needs_the_gate_as_well`.
- [x] AC4 (ADR 0011): the way back is open at once, also after a mismatch.
  Test: `cli the_way_back_is_open`, `inv_30_a_road_is_newer_if_it_was_assigned_later`,
  `a_way_back_that_is_shut_is_told`.
- [x] AC5: a round without any measurement is evidence, and a node that alone measures nothing is
  not let in.
  Test: `core quiet_steps_count_only_if_the_whole_road_is_quiet`.
- [x] AC6: `upgrade` names the right next step in every state between two releases, and says since
  when the soak period runs.
  Test: `cli each_step_follows_from_what_the_nodes_say`, `what_should_not_be_is_told`,
  `the_soak_period_starts_with_the_last_change_of_release`.
- [x] AC7 (INV-28): in the lab an upgrade is played from the first node to the last, with the way
  back in between, and no sign changes.
  Test: `integration inv_28_30_an_upgrade_goes_from_one_site_to_the_other`.

## Plan

1. `core`, `api`: rounds without measurements (AC5).
2. `cli`: status, the gate and handover (AC1 to AC4).
3. `cli`, `db`: upgrade and the soak period (AC6).
4. The lab, the README and the review queue (AC7).

## Handoff

- **Merged** as pull request 15, 2026-12-24, ebd22d9.
- **Done:** all steps, and what the review by a fresh agent found.
- **Next:** Decide `shadow-steps` (A4).
- **Failing:** nothing.
- **Blocked:** nothing.
