# ADR 0009: Process-based deployment as a virtual appliance, without Kubernetes

- Status: Accepted
- Date: 2026-12-24

## Context

Availability comes from the lease (ADR 0002), not from a cluster scheduler. Customers
typically run vSphere or similar and are used to operating a few Windows servers for the
incumbent product. Their administrators are not Kubernetes operators. The number of
drivers and integrations will grow to dozens.

## Decision

- Every node runs the full stack, so there are no placement decisions to make.
- Core services are static Rust binaries supervised by systemd, with restart policies,
  watchdogs, cgroup limits and sandboxing.
- Plugins are signed OCI images run as systemd units through Podman Quadlet.
- The product ships as a vendor-supplied virtual appliance: two VMs per site plus a small
  witness VM, with an image-based OS and an A/B root for rollback. The vendor owns the OS
  image and its update path.
- Kubernetes is not used in the first version. A Helm chart becomes a supported second
  option when a customer requires it.
- An admin console covers status, updates and lease handover.
- Services are written to be portable: config from environment or files, health and
  readiness endpoints, logs to stdout, no assumptions about hostnames.

Installation guidance for vSphere:

- Anti-affinity rules so a site's two VMs never share a host, and preferably not a datastore.
- No snapshot-based backups of the nodes. Snapshot removal can stun a VM for several
  seconds, which looks like a dead node to a 2-second lease. Back up data at application level.
- vSphere HA is a way to get a second node back, not the availability mechanism.

## Consequences

- No scheduler, cluster network or cluster storage layer to own at every customer.
- Less shared software that could fail the same way at both sites.
- A Linux-literate administrator can diagnose a node with standard tools.
- Host patching follows the same standby-first procedure as the application (ADR 0011).
- If one site ever needs more than three or four nodes, placement becomes a real decision
  and this ADR should be revisited.

## Alternatives rejected

- **Kubernetes (including k3s).** Easy to install, costly to own: upgrades, certificates,
  networking and storage at every customer, for features the lease design already provides.
- **Docker Compose in production.** One daemon under everything and no health-gated
  rollback on update. Fine for development and demos.
- **One cluster stretched across sites.** See ADR 0002.
- **Running on the customer's own hardened OS build.** A second install path and support
  matrix, and the OS update path would no longer follow the standby-first procedure.
