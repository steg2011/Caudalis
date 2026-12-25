# ADR 0016: Confirmed defaults and product choices of 25 December 2026

- Status: Accepted
- Date: 2026-12-25

## Context

The first unattended build left a list of provisional defaults and open questions in
`docs/handover.md` and `docs/review-queue.md`. The owner decided the ones below. Each stays
a setting where it was one before; this ADR fixes the default.

## Decision

| Subject | Decision | Before |
|---|---|---|
| Claim hold with both sites unreachable | 60 seconds | 60 seconds, unconfirmed |
| Algorithm hold with both sites unreachable | 60 seconds | 20 seconds, provisional |
| Plan acknowledgement timeout | 5 seconds | 3 seconds, provisional |
| Availability figure | Planned work counts as interruption. A faulty canary sign does not. | Both counted |
| Configuration database | Postgres with one writable primary, a standby at the other site and automatic failover, managed by Patroni using the existing etcd | Nothing built |
| Plugin signing | A production node runs a plugin signed by the vendor key or by a customer key enrolled at that installation. Lab nodes may run unsigned plugins. | Nothing signed |
| Operator identity | Local accounts with sessions now, for testing. Active Directory over LDAP for production. | Names, roles and token hashes in config |
| Operator UI | TypeScript, React and MapLibre. The next run starts it. | Open |
| Detector measurements | Add a measurement message to the plugin contract: speed, volume and occupancy per lane per cycle. The change is additive. | No message, so no detector can be connected |

## Consequences

- Local accounts stay after Active Directory is added, because break-glass (ADR 0014) must
  work when the directory is unreachable.
- With a 60-second claim hold, a short outage of both sites blanks every sign under
  ADR 0013. A field processor that keeps restarting can stretch the hold to about 205
  seconds (spec 015, A1). That behaviour is known and was not changed here.
- Patroni brings a failover of 10 to 30 seconds on default settings. This is acceptable
  because the database is outside the control path (ADR 0008).
- The measurement message changes the public plugin contract. It must be added without
  renumbering or reusing a field.

## Still provisional

Not decided here, and still settings with unconfirmed defaults:

- Steps in shadow before a newer release may drive: 360, an hour.
- Telemetry buffered for an unreachable site: 60 minutes, 8 MiB.
- History of measurements kept: 90 days.
- Warning before a certificate expires: 14 days.
- A probe counts as in time within 900 ms.
- Alert limits, queue-protection thresholds, and the priorities, speeds and texts of plans.
  These need a traffic engineer and the road authority's tables.
