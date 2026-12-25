# Spec 020: The timers that the owner confirmed

- Branch: `fp-agent/timers`
- Status: Done
- ADRs relied on: 0016, 0013, 0005

## Goal

The three timers that ADR 0016 decides have its values by default, and are no longer called
provisional: claim hold 60 s, algorithm hold 60 s (it was 20 s), plan timeout 5 s (it was 3 s).
They stay settings.

## Out of scope

- Everything that ADR 0016 lists as still provisional.
- The time that a field processor which keeps restarting may add to a hold (spec 015, A1).

## Assumptions

- A1. With both holds at 60 s, an algorithm's value and the claims go at the same moment, and the
  sign goes blank (ADR 0013). The local fallback is then never seen. It works as before where
  `algorithm-timeout` is set shorter than `claim-hold`, so the setting `device … FALLBACK` stays.
- A2. A site that wants the earlier values sets them. An installation that never set them gets the
  new ones with the upgrade of each cabinet and node, one at a time. The timers of two machines
  need not agree, so the mix is harmless.
- A3. The constants are called `CLAIM_HOLD`, `ALGORITHM_HOLD` and `PLAN_TIMEOUT`. The setting keeps
  the name `algorithm-timeout`, because files on machines have it.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-16 | The default lengths of both holds. |
| INV-19 | The default time after which the operator hears that a plan is not acknowledged. |
| INV-33 | At the end of a joint hold a sign goes blank at once, not by way of its fallback. |

## Acceptance criteria

- [x] AC1 (INV-16, INV-19): without a setting, each program has the values of ADR 0016. Tests:
  `the_timers_are_those_of_adr_0016` in `crates/fp-agent/src/config.rs` and `crates/noded/src/config.rs`.
- [x] AC2 (INV-16, INV-33): with both holds equal, a sign never shows its fallback, not for a moment.
  Test: `inv_16_33_two_holds_that_end_together_blank_the_sign_at_once` in
  `crates/fp-agent/tests/slots.rs`.
- [x] AC3 (INV-16): in the simulator with the defaults, signs keep everything for 60 s without a
  site, and are blank after it. Test: `inv_16_33_everything_is_held_for_a_minute` in
  `crates/sim/tests/plans.rs`. With a shorter algorithm hold the fallback is seen:
  `inv_16_both_sites_unreachable`.
- [x] AC4 (INV-19): the alarm of a plan that is not acknowledged comes after 5 s. Test:
  `inv_19_the_alarm_names_every_sign_that_has_not_confirmed` in `crates/sim/tests/plans.rs`.

## Plan

1. The constants, the examples in `deploy/config`, and the tests.
2. Runbooks, handover and review queue.

## Handoff

- **Done:** all code, tests and documents. The tests `plans`, `checkers` and `coverage` of the simulator pass.
- **Next:** clippy with all features, `just check`, `just integration` and `just lab-test` have not been run on this
  branch. Then a pull request, once 33 is merged. The documents call it 34, which is a guess.
- **Failing:** nothing.
- **Blocked:** nothing.
