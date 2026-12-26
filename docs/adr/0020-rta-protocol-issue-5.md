# ADR 0020: The driver for the RTA protocol follows issue 5.0

- Status: Accepted
- Date: 2026-12-26
- Supersedes: in ADR 0017, "TSI-SP-003 version 3.1 as the base, with TCS 060"

## Context

ADR 0017 took TSI-SP-003 3.1 with the extensions of VicRoads (TCS 060) as a working assumption, to be confirmed. What
Transport for NSW publishes is issue 5.0 of 28 June 2017. TCS 060 cannot be downloaded by a program, and it extends issue 2.1.

## Decision

The owner decided on 26 December 2026:

- `plugins/rta-sign` is written from TSI-SP-003 issue 5.0.
- A variable message sign, a lane use sign and a variable speed sign are simulated behind that protocol.

TCS 060 is left out until somebody has the document.

## Consequences

- According to its record of amendments, issue 5.0 adds messages and error codes to 3.1. The driver uses only messages that
  3.1 has as well, by their names in the clauses that 5.0 did not add. Whether a controller of issue 3.1 understands it has
  to be tried on one.
- Which protocol the signs of South Australia speak has not been confirmed.
- The other rules of ADR 0017 stay: no text of the specification in this repository, and no driver is called working until
  it has driven a real controller.

## Alternatives rejected

- **Wait for issue 3.1.** It was not found among what Transport for NSW publishes now.
- **Use the messages that are new in 5.0,** such as frames for a whole gantry at once. The driver contract asks for one sign
  at a time, and an older controller would refuse them.
