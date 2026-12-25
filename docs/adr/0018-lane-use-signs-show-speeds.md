# ADR 0018: A lane-use sign shows a speed, an arrow or a cross

- Status: Accepted
- Date: 2026-12-26
- Extends: ADR 0006, the rule for speeds and lane states

## Context

The first delivery took a lane-use sign for a sign with arrows and a cross only, and a speed for the business of
other signs. That is wrong. A lane use management sign is a variable speed sign over one lane. It can show a speed, a red
cross or a merge arrow, and usually shows the speed limit.

ADR 0006 says that the lowest speed wins and that a closed lane beats an open one. It does not say what wins if one plan wants
a speed on a sign and another one wants to close its lane, because no sign could show both.

## Decision

- A lane-use sign takes a speed as well as a lane state. When nobody wants anything else it shows the normal limit of its place.
- Of several claims in the response plan slot of one sign, the most restrictive applies, in this order:
  1. closed,
  2. a merge arrow. Between two that differ, the priority of the plans decides, as before,
  3. the lowest speed,
  4. open.
- A response plan closes a lane and lowers the limit on the same signs. Spec 033 has the rules.

## Consequences

- A plan that slows traffic down can never open a lane that another plan has closed.
- An arrow hides a speed. The lanes beside it show that speed, and traffic has to leave the lane with the arrow.
- A field processor of an earlier release refuses a speed for a lane-use sign. The plan is then shown as partly applied, and
  the signs keep what they showed. So field processors are upgraded before the first plan of this release.
- INV-11 states the order. INV-13 holds for each lane.

## Alternatives rejected

- **A message of its own for a speed over a lane.** `OutputValue` has a speed already, and a sign shows one thing at a time.
- **The lowest speed beats an arrow.** Traffic would learn of the closed lane only at the cross.
- **Highest priority wins for all of them.** A more important plan with a speed could then open a lane that is blocked.
