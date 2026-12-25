# Spec 019: Blank when unknown

- Branch: `fp-agent/blank-when-unknown`
- Status: Done
- ADRs relied on: 0013, 0005, 0006, 0007, 0011

## Goal

A sign shows blank, and never its default, whenever the platform does not know what it should show
(ADR 0013). There are three cases: a sign that an active plan skipped comes back; the claim hold
runs out with both sites out of reach; a field processor starts with nothing saved.

## Out of scope

- The lengths of the timers (spec 020).
- Signs in the hands of somebody at the cabinet: what they set stays.
- What a real controller does by itself when it loses the field processor.

## Assumptions

- A1. "The platform does not know" is a mark on each device, `Slots.unknown`, which the field
  processor saves and reports. With the mark, a device with no claim shows blank. Any claim shows
  as before, because a claim is something that is known.
- A2. Only the site in control takes the mark away, with the new command action `SHOW_DEFAULT`. It
  passes the same acceptance as every command (epoch, sequence, expiry). A connection alone does
  not take it away, because a standby site may be the one that is connected. The site sends it once
  it has compared its log with the road, so that a plan the device lost is not missed.
- A3. A sign that a plan skipped gets a claim of that plan whose value is blank. Such a claim is
  the weakest in the plan slot: any plan that knows the sign wins. It counts for neither the
  signs nor the state of a plan, so no alarm and no proposal changes because of it.
- A4. A field processor keeps a blank claim even if the controller cannot show it now. A dark sign
  has it before it lights up, so it never shows its default in between.
- A5. Only the platform sets blank. Operators, technicians and configuration cannot.
- A6. A sign that lost its claim of an active plan in an outage gets a blank claim for that plan
  too, until the operator confirms a new proposal or clears the plan. This is case 1 again: the
  plan no longer knows what it shows.
- A7. If no sign holds a plan after an outage, the plan is deleted from the log with its alarm,
  as before (spec 004), and the signs then get `SHOW_DEFAULT`.
- A8. A device that a new configuration adds to a running field processor has nothing saved, so it
  starts blank as well.
- A9. State saved by the previous release has no mark, so it counts as known. A field processor
  that connects to a site of the previous release drops its marks and shows defaults, as that
  release did, because nobody would ever send `SHOW_DEFAULT` (INV-29).
- A10. A proposal allows for the plans that skipped a sign it uses: its limit there is at most one
  step above the first limit of such a plan further on, along ramps too (spec 031). Without this, a plan for another incident
  would put 80 on a sign that was blank before 40 (INV-13). No other proposal changes.
- A11. The other way round stays open. If a plan holds a sign that a later plan skipped, the sign
  goes on showing the earlier plan's value when it comes back, and the operator gets the alarm. It
  can be more than one step above the later plan's next limit. Blank would win only if it also
  took away a closed lane or a text of the earlier plan, which is worse. For people to decide.
- A13. A sign that is blank for a plan in force does not show its normal limit. If the limit of a new proposal would be back
  to normal at such a sign, the proposal gives it that limit, so that it is lit. Elsewhere a plan does not hold a sign at
  its normal limit, because a plan hides what an algorithm wants (INV-10).
- A14. Like A11: if a sign goes dark that no plan uses, but at whose lower normal limit a plan ended its taper, nothing takes
  its place. The next proposal allows for it.
- A12. A sign that has left the road can only be released (spec 011, A8), so it gets no blank claim
  and no `SHOW_DEFAULT` while a plan still names it. It keeps what it shows until that plan ends.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-10 | Slot order is unchanged. Blank is below every slot, or the weakest claim in the plan slot. |
| INV-13 | Steps are checked between consecutive lit signs. Blank is not a speed. |
| INV-14 | A dark sign's refusal of a blank claim is no news and raises no alarm. |
| INV-16 | When the hold ends, operator and plan claims are cleared and each device goes blank. |
| INV-19 | A plan's blank claims do not count as signs of the plan. |
| INV-29 | Both mixes of releases work: see A9. |
| INV-32 | A confirmed plan may add blank claims later. Nothing else of it is sent unconfirmed. |
| INV-33 | New: blank in each of the three cases, never the default. |

## Acceptance criteria

- [x] AC1 (INV-16, INV-33): at the end of the claim hold each device goes blank, whatever claims it
  had, and stays blank over a restart. Test: `inv_16_33_*` in `crates/fp-agent/tests/slots.rs`.
- [x] AC2 (INV-33): a device with nothing saved starts blank, and shows its default only after
  `SHOW_DEFAULT`. Test: `inv_33_*` in `crates/fp-agent/tests/slots.rs`.
- [x] AC3 (INV-33): a dark sign takes a blank claim and lights up blank. Test: `inv_33_*` in
  `crates/fp-agent/tests/slots.rs`.
- [x] AC4 (INV-33, INV-32): the site in control sends blank claims to skipped signs, releases them
  when the plan ends, and settles the marks. Test: `inv_33_*` in `crates/core/tests/plans.rs`.
- [x] AC5 (INV-33): in the simulator, for each of the three cases, no device shows its default.
  Test: `inv_33_*` in `crates/sim/tests/plans.rs`, and the display checker over all seeds.
- [x] AC6 (INV-13): the checker compares consecutive lit signs, and no longer excuses signs that
  came back, but for the case of A11. A proposal allows for signs that others skipped (A10).
  Tests: `inv_13_*` in `crates/sim/tests/checkers.rs`, and `inv_13_33_*` in
  `crates/control/tests/plan.rs`.
- [x] AC7 (INV-29): a site and a field processor of the previous release work with this one.
  Test: the mixed-release seeds, and `inv_29_33_*` in `crates/fp-agent/tests/slots.rs`.
- [x] AC8: every driver must show blank. Test: the conformance check of `crates/plugin-sdk`.

## Plan

1. This spec.
2. Contract, slots and field processor, with their tests.
3. The keeper in the core, with its tests.
4. The simulator: model, checkers, scenarios.
5. `docs/invariants.md`, coverage, handover and review queue.

## Handoff

- **Done:** all plan steps. `just check`, 5,000 seeds and `just integration` pass.
- **Next:** pull request 33 has to be green, and is then merged.
- **Failing:** at 20c2211 `inv_15_26_the_lab_plays_outages` failed twice in CI at "the cabinet has heard it". The test
  wanted a line of `cabinet signs` to end after the override, but a sign whose mark is not taken away yet has
  more to say there. The test has been changed, and only CI can tell whether that was all.
- **Blocked:** nothing.
- **For people to decide:** what a blank speed sign means to a driver (ADR 0013 asks for the first
  customer to confirm it), and whether a speed sign should go blank if the latest plan skipped it
  but an earlier one did not (A11).
- **Known limits:**
  - A sign that a cabinet could not reach the centre for may show its default for the round trip
    between its return and the blank claim, if it kept no claim and its hold had not run out: the
    cabinet cannot know that a plan has skipped it.
  - The hold runs only while no site is connected. If gateways answer but nobody holds the lease,
    signs keep what they show.
  - A sign of an earlier plan that a later plan skipped can break the step of INV-13 (A11).
  - A node that takes over before it has heard that a plan was cleared may hold signs blank for that
    plan until it hears of it. That takes seconds, and only blank is ever sent.
  - A node of the release before cannot read blank, and takes a blank claim for a sign that follows
    the plan. If it takes over during an upgrade, it does not repeat the alarm for a sign that lost
    its part, and it keeps a plan that no sign follows any more until somebody clears it.
  - With a field processor or a node of the release before, INV-33 holds only as far as A9 says.
