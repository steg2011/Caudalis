# ADR 0010: Out-of-process plugins with bus-scoped credentials and a lease SDK

- Status: Accepted
- Date: 2026-12-24

## Context

Device drivers and integrations (OPC UA, MQTT, PLC protocols, third-party systems) will
grow to dozens, and some will be written by third parties with their own languages and
dependencies. A faulty plugin must not be able to take down or interfere with the core.
Many integrations must be single-active: an OPC UA session, a fixed MQTT client ID, a
single-master PLC link.

## Decision

- Each plugin is its own process. It talks to the core only over the bus, using a
  published protobuf contract.
- Plugins ship as OCI images run through Podman (ADR 0009).
- Production nodes run signed images only. A node flagged as a lab may run unsigned images.
- Each plugin gets bus credentials limited to its own device subjects, plus cgroup limits
  and restart backoff.
- A plugin SDK wraps the lease and exposes "you are active" and "you are standby"
  callbacks, so plugin authors do not implement failover.
- A plugin manager in the product turns the desired plugin set and versions for a site
  into unit files. Plugin changes are staged standby-first.
- A conformance test suite checks any plugin against the contract.

## Consequences

- A plugin crash is isolated, and plugin versions move independently of the core.
- Third parties can write plugins in any language.
- The bus is the security boundary, so subject design and credential scoping are
  safety-relevant.
- The contract becomes a public interface and must stay backward compatible.
- The lab flag is security-relevant. It must be visible in the admin console, changing it
  must be an audited action, and a lab node must never hold the lease for a production
  network.
- Who may sign plugins for production, the vendor only or the vendor and the customer, is
  an open question.

## Alternatives rejected

- **In-process plugins as dynamic libraries.** A crash takes the core with it, and Rust
  has no stable ABI.
- **WebAssembly components.** Good isolation, but device I/O support is still limited and
  third-party vendors are unfamiliar with it. Worth revisiting later.
- **A plugin per container on a Kubernetes cluster.** See ADR 0009.
