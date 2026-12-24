# Spec 015: Field processor hardening

- Branch: `m15/field-hardening`
- Status: Done
- ADRs relied on: 0004, 0005, 0006

## Goal

A field processor works on its own for as long as it has to: it keeps what operators wanted over
any restart, gives it up at the right time when nobody can be reached, lets a technician at the
cabinet take a sign over, and does not lose what it has seen meanwhile. Its program is built for
the machine that it runs on.

## Out of scope

- Detectors behind a driver process, and real sign protocols.
- Two firmware images and staged rollout (ADR 0011). They belong to an appliance image.
- A panel in the cabinet. There is a command for a technician who is logged in.

## What is there already

The claims on disk, a restart without a change on the road, fallback and hold time, and the slot for
local maintenance came with specs 001 and 003. This spec closes the gaps that are left.

## Assumptions

- A1. The time without any site counts on over a restart. Otherwise a program that stops again and
  again would hold a plan for ever that nobody can take back. How long it has been is saved with
  the state, at least twenty times within the hold time and at most every 5 s. After a restart the
  agent has 10 s to find a site in any case, so a restart alone changes nothing (INV-15). Only one
  that has run for 10 s longer than the hold time already, all runs together, gives up at once: it
  would never have the 10 s. What passed since the last save is lost at each restart, and the time
  in which the program does not run counts for 1 s. So one that stops every few seconds holds a
  claim for longer than the hold time: up to 205 s instead of 60 s, measured with a second
  between the runs.
- A2. Time without power does not count. The clock of a cabinet cannot be trusted after that, and
  a site that is there takes over within seconds.
- A3. A technician uses `caudalis-fp-agent signs FILE` and `caudalis-fp-agent maintain FILE SIGN
  VALUE` or `release`, as root on the field processor. They talk to the agent over a Unix socket
  that only its user and root can open. What somebody sets there outranks the centre until somebody
  releases it there, over restarts too (ADR 0006). There is no time limit.
- A4. The agent logs who it was, as far as `sudo` tells. The centre sees the slot in the state of
  the sign and in the history, but not the name.
- A5. What a field processor reports for history (measurements, and what signs show) waits in
  memory while a site cannot be reached, and then goes to that site. Each site gets everything by
  itself. **1 h** by default and at most 8 MiB, the oldest goes first. `buffer` in `fp-agent.conf`
  changes the time. A restart loses it. It is not on the disk, because that would wear a flash disk
  out for data that nobody controls anything with.
- A6. A connection that breaks may have lost the last messages. What went in the last 4 s goes
  again, also if it was made again before anybody missed it. A
  node takes each only once, by its number or round.
- A7. What waited goes out as few large messages, at most 64 KiB each second. After an outage a whole
  fleet does this at once, and commands want to get through as well. What is new waits behind it:
  about 2 s for an hour of ten detector stations, and up to about 2 minutes for a full buffer. The
  algorithm of a site that has just come back is blind for as long.
- A8. The program for the field processor is one static file for `aarch64-unknown-linux-musl`,
  built by `just arm`. It is tried out in an emulator where there is one. No real machine was there.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-10 | Local maintenance can now be set, and outranks every other slot. |
| INV-15 | A restart changes nothing, also in the middle of an outage. |
| INV-16 | The two timeouts hold over restarts. |
| INV-21 | What waited is for history. Live state still comes from reports only. |
| INV-29 | One new field in the saved state. A release before it ignores it. |

## Acceptance criteria

- [x] AC1 (INV-15, INV-16): In simulation, an agent that restarts again and again while no site can be
  reached gives up its claims in the end, within the bounds of A1. If a site is found in time nothing
  changes, and one outage does not count for the next.
  Test: `sim inv_15_16_restarts_do_not_stop_the_clock`, `fp-agent over_restarts`, and the random
  workload.
- [x] AC2 (INV-10, INV-15): Somebody at the cabinet sets a sign, and no command changes it, nor a
  restart, until it is released there. A value that the sign refuses changes nothing, and never
  counts against what the centre wants.
  Test: `fp-agent inv_10_15_somebody_at_the_cabinet_takes_a_sign_over`,
  `inv_10_the_centre_does_not_take_it_back`,
  `inv_10_12_what_the_sign_refuses_at_the_cabinet_changes_nothing`,
  `inv_12_14_a_command_is_not_blamed_for_what_the_cabinet_wants`.
- [x] AC3: Nobody but root and the agent's user can open the socket, and nothing sent to it stops the
  agent.
  Test: `fp-agent nothing_that_is_sent_stops_it`.
- [x] AC4 (INV-21): What was reported while a site could not be reached arrives there afterwards, once
  and in order. The other site has it already.
  Test: `integration a_site_that_was_away_hears_what_was_measured`,
  `a_connection_that_breaks_for_a_moment_loses_nothing`, `fp-agent outbox::tests`.
- [x] AC5: The buffer never grows beyond its limits.
  Test: `fp-agent outbox::tests::nothing_is_lost_and_nothing_grows`.
- [x] AC6: The program is built for ARM and starts there.
  Test: `just arm`, in an emulator. Nobody has tried it on the hardware.

## Plan

1. `fp-agent`, `proto`, `sim`: the time without a site over restarts (AC1).
2. `fp-agent`: the buffer (AC4, AC5).
3. `proto`, `fp-agent`: the commands at the cabinet (AC2, AC3).
4. `just arm`, the unit, the lab, the review queue (AC6).

## Handoff

- **Open** as pull request 16, on 15.
- **Done:** all steps, and what the review by a fresh agent found: a value that the controller refuses at the
  cabinet is rolled back, a command from the centre is not blamed for what the cabinet wants, and a short
  break of a connection loses nothing.
- **Next:** merge. Confirm A1 and A3.
- **Failing:** nothing.
- **Blocked:** the merge. GitHub Actions does not start because of the billing of the account.
