# ADR 0013: A sign whose display is unknown shows blank

- Status: Accepted
- Date: 2026-12-25
- Supersedes: the "default display" behaviour in ADR 0005, and assumption 003 A16.

## Context

The audit of the invariants found that INV-13 holds only in part. A sign that a plan skipped
because it was dark shows its default when it comes back, for example 100 between 80 and 60,
until an operator answers the alarm. ADR 0005 also returns every sign to its default display
when the claim hold expires with both sites unreachable. In both cases the platform shows a
value it has no reason to believe is right. The owner's decision is that blank is safer than
a default.

## Decision

A sign shows blank whenever the platform does not know what it should display. Three cases:

1. **A sign returns into an active plan.** A sign that a plan skipped because it was dark or
   unreachable, and that comes back while the plan is still active, shows blank. It stays
   blank until the operator confirms a recomputed plan or the plan ends. The existing alarm
   is still raised.
2. **The claim hold expires.** With both sites unreachable, when the hold time ends the
   field processor clears its claims and blanks each sign. It does not show the default.
3. **A field processor starts with no saved state.** Its signs show blank until a site
   gives them a value.

Blank is a frame the field processor commands on purpose, for speed, lane-use and message
signs alike. It passes through the controller's permissive-frame check like any other frame.

A sign in a known state is unchanged: when a site is connected and nothing claims the sign,
it shows its configured default as before.

## Invariant changes this decision requires

`docs/invariants.md` is to be changed in the same pull request as the code and its tests:

- **INV-13:** the speed step is checked between consecutive signs that are lit. A blank sign
  is not counted as a speed.
- **INV-16:** when the claim hold ends, the field processor clears operator and plan claims
  and blanks each device.
- **New invariant:** a sign shows blank in each of the three cases above, and never shows
  its default in them.

## Consequences

- A corridor can have a blank sign inside a speed taper. The operator sees an alarm and a
  recomputed plan, as now.
- What a blank variable speed sign means to a driver is set by the road authority. Often
  the posted static limit applies. Confirm this with the first customer, because it decides
  whether a blank sign inside a taper is acceptable there.
- After a long outage of both sites every sign is blank, not at its default. Operators need
  to know that this is the designed behaviour.

## Alternatives rejected

- **Show the default.** The previous behaviour. It can put 100 between 80 and 60.
- **Hold the last value until a site returns.** A plan nobody can cancel could stay on the
  road long after the incident has cleared (see ADR 0005).
