# ADR 0001: Availability target and its scope

- Status: Accepted
- Date: 2026-12-24

## Context

Road networks operate around the clock, so resilience is the most important property of
the platform. The first target discussed was 99.9999%, which allows 31.5 seconds of
downtime a year and forces an active/active operator path. That added clock discipline,
last-writer-wins ordering and a great deal of testing for a benefit the business does not
need.

## Decision

- The target is 99.999% for the monitor-and-control path: an operator at a working console
  can command any reachable device.
- An interruption of 1 to 5 seconds is acceptable. An interruption over 60 seconds is not.
- The target includes planned work: application, OS and config updates.
- Availability is measured, not argued: a synthetic no-op command is sent to a canary
  field processor through each site every second, and the result is published.

## Consequences

- A lease takeover of 2 to 3 seconds is within tolerance for every function, including
  operator commands. This is what makes ADR 0002 sufficient.
- The budget is about 5 minutes 15 seconds a year, or roughly 100 three-second switchovers.
- Anything with a slower failover must stay out of the control path. The relational
  database is the main example (ADR 0008).
- Field communications and device availability are excluded from the claim. The road stays
  safe through field processor fallback, not through central availability.

## Alternatives rejected

- **99.9999% with an active/active operator path.** Operator commands dual-sent from the
  console, ordered by last-writer-wins at the field processor. Rejected as unnecessary
  complexity for this target. It remains a possible later step.
- **99.9999% with both sites deciding from one ordered log.** No takeover at all, but the
  highest engineering cost. ADR 0012 keeps the door open by requiring pure-function
  control algorithms.
