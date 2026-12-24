# ADR 0008: Data classes and how each is replicated

- Status: Accepted
- Date: 2026-12-24

## Context

The two sites must not drift apart. A single mechanism, such as a periodic sync that
keeps the newest value, fits some data and damages other data: deleted records come back,
a fast clock always wins, and per-row merging breaks rules that span rows.

## Decision

Data is split into four classes, each with its own method.

| Class | Method |
|---|---|
| Live device state | Not replicated between sites. Built at each site from field processor reports (ADR 0005). |
| Operator events: incidents, plans, overrides | An append-only event log written by the active site and replicated asynchronously to the standby. On takeover the standby reconciles the last moments from the field processors. Each site's working database is a projection built from the log. |
| Configuration: road model, device registry, users, plan rules | One writable primary with one-way replication and automated failover. Each site runs from a versioned in-memory copy. |
| History and audit | Append-only at each site, merged by event ID. Detector and event history is stored in TimescaleDB. |

- Deletions are stored as tombstones.
- A periodic job compares projection hashes per corridor. It fetches only the ranges that
  differ, repairs them and raises an alarm.
- A returning node catches up fully before it competes for the lease or accepts operator sessions.
- Config changes are staged like code: loaded at the standby first, validated, then
  activated, with a last-known-good version kept for automatic revert.
- A consumer dead-letters an event it cannot process after a fixed number of attempts.

## Consequences

- The relational database is outside the control path. Its failover, 10 to 30 seconds on
  default settings, pauses config editing and reporting only.
- The two working databases are never replicated to each other directly, so a schema
  migration is a per-site matter and a projection can be rebuilt from the log.
- Drift should be zero in steady state. A non-zero result is a bug to find, not routine.
- The event log is the main carrier of common-mode risk between sites, which is why edge
  validation and dead-lettering are required.

## Alternatives rejected

- **Periodic newest-wins sync of the whole database.** Deletes reappear, it depends on
  wall-clock agreement, and it breaks multi-row integrity. Kept only as the reconciliation
  backstop for operator events.
- **Multi-master database replication.** Conflict handling is per row and hard to operate.
- **Synchronous replication of one database in the control path.** Its failover time
  exceeds the limit in ADR 0001.
