# Architecture decision records

One file per decision. Each records the context, the decision, its consequences and the
alternatives that were rejected.

All 12 were reviewed and accepted on 24 December 2026. Changing one needs a new ADR that
supersedes it.

| ADR | Decision | Status |
|---|---|---|
| 0001 | Availability target and its scope | Accepted |
| 0002 | Two independent sites, lease-based active and hot standby, with a witness | Accepted |
| 0003 | Epoch fencing, per-device sequence numbers and command expiry | Accepted |
| 0004 | Field processors dial in to both sites over NATS with protobuf | Accepted |
| 0005 | The field processor is the source of truth for device state | Accepted |
| 0006 | Priority slots and claims at the field processor | Accepted |
| 0007 | Response plans are computed once, confirmed, then sent as explicit values | Accepted |
| 0008 | Data classes and how each is replicated | Accepted |
| 0009 | Process-based deployment as a virtual appliance, without Kubernetes | Accepted |
| 0010 | Out-of-process plugins with bus-scoped credentials and a lease SDK | Accepted |
| 0011 | Standby-first upgrades with shadow comparison and lease handover | Accepted |
| 0012 | Rust, with control algorithms as pure functions | Accepted |
