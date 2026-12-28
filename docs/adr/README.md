# Architecture decision records

One file per decision. Each records the context, the decision, its consequences and the
alternatives that were rejected.

0001 to 0012 were reviewed and accepted on 24 December 2026, 0013 to 0016 on
25 December 2026, 0018 and 0020 on 26 December 2026. Changing one needs a new ADR that supersedes it. Where a later ADR
supersedes part of an earlier one, the later one wins.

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
| 0013 | A sign whose display is unknown shows blank. Supersedes part of 0005 | Accepted |
| 0014 | Break-glass: an administrator can force one site active | Accepted |
| 0015 | The shadow gate can be overridden with an audited reason. Supersedes part of 0011 | Accepted |
| 0016 | Confirmed defaults and product choices of 25 December 2026 | Accepted |
| 0017 | Sign drivers for the RTA protocol and NTCIP, and the South Eastern Freeway as reference corridor | Accepted |
| 0018 | A lane-use sign shows a speed, an arrow or a cross. Extends 0006 | Accepted |
| 0019 | The motorways of Adelaide beside the South Eastern Freeway. Extends 0017 | Proposed |
| 0020 | The driver for the RTA protocol follows issue 5.0. Supersedes part of 0017 | Accepted |
| 0021 | Field processors are managed from the operator interface, by a program of their own. Extends 0009 and 0010 | Proposed |
| 0022 | A device on the network can go to another field processor when its own fails. Extends 0003, 0004, 0005 and 0010 | Proposed |
| 0023 | Cameras and road loops tell operators, and change no sign. Extends 0010, 0016 and 0017 | Proposed |
| 0024 | A device on the network can be on any field processor that reaches it, and an administrator can move it. Extends 0022 | Proposed |
