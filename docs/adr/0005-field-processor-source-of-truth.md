# ADR 0005: The field processor is the source of truth for device state

- Status: Accepted
- Date: 2026-12-24

## Context

Two sites each hold a view of what the road is displaying. If those views are replicated
between sites, a stale view can overwrite a correct one, and database drift can become a
safety problem.

## Decision

- The field processor holds the authoritative record of device state and active claims,
  persisted to disk.
- It reports to both sites all the time and sends a full snapshot on every connect.
- Each site builds its live state only from field processor reports. Live state is never
  copied between sites.
- A site returning from an outage rebuilds its list of active plans by asking the field
  processors.
- The field processor is autonomous. When both sites are unreachable:
  - the algorithm slot moves to a defined local fallback after its timeout;
  - operator and plan claims are held for a configurable time, then cleared, and each
    device returns to its default display.
- A field processor restart never changes what a device displays.
- The first hardware target is an ARM64 Linux box.

## Consequences

- Database drift between sites can make a screen or a report wrong. It cannot change what
  is displayed on the road.
- The standby needs no database failover to take over, because its live state is already
  current.
- The field processor carries more logic and state than a simple protocol converter, and
  its command-handling code needs the same review rigour as the lease.
- A long outage of both sites will clear an incident plan while the incident may still be
  there. The hold time must be chosen with that in mind. Its default is an open question.

## Alternatives rejected

- **Central database as the source of truth, replicated between sites.** Makes replication
  lag and drift safety-relevant.
- **Stateless field processors.** A restart or a comms loss would blank or freeze devices
  with no defined behaviour.
- **Hold operator and plan claims until a site returns.** Considered and not chosen. It
  keeps an incident plan up for the whole outage, but a plan nobody can cancel could stay
  on the road long after the incident has cleared.
