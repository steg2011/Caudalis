# Caudalis architecture overview

Status: decisions reviewed and confirmed on 24 December 2026.

Decisions are recorded in `docs/adr/`. Testable rules are in `docs/invariants.md`.
Where this file and an ADR disagree, the ADR wins.

## Purpose

A traffic management platform for managed motorways and field ITS devices. It gives
operators central monitoring and control of signs, ramp signals and detectors through
roadside field processors. Resilience takes priority over features.

## First delivery target

Variable speed signs, lane-use signs and variable message signs, with operator-confirmed
incident response plans.

Lane-use signs bring lane closures, merge arrows and permissive frames into the first
slices. Message signs bring text, which cannot be merged the way speeds can. The sign
simulator must model all three from slice 1.

## Availability target

- 99.999% for the monitor-and-control path, measured by a synthetic probe.
- Any single failure interrupts control for 1 to 5 seconds at most.
- An interruption longer than 60 seconds is a design failure. This includes planned upgrades.

Out of scope for the target:

- Field communications and the devices themselves.
- Config editing and reporting, which may pause for 10 to 30 seconds during a database failover.

See ADR 0001.

## Layers

Each layer keeps working when everything above it is gone.

| Layer | Runs at | Survives the loss of |
|---|---|---|
| Sign controller | Roadside | Everything above. Holds its frame and enforces permissive frames. |
| Field processor | Roadside cabinet | Both sites. Holds active claims on disk, runs local fallback, buffers telemetry. |
| Site A or site B | Data centre | The other site, or the witness, but not both at once. |
| Witness | Third location | Not applicable. It only arbitrates; losing it alone changes nothing. |

```mermaid
flowchart TB
  W[Witness: quorum vote only]
  A[Site A: two nodes, full stack]
  B[Site B: two nodes, full stack]
  FP[Field processor: dual session, epoch check]
  D[Sign controllers, ramp signals, detectors]
  W --- A
  W --- B
  A <--> B
  A <--> FP
  B <--> FP
  FP --> D
```

## Sites and control authority

- Two independent sites. Each has two nodes, and every node runs the full stack.
- Sites share nothing: no common DNS, NTP, registry or CA issuing path.
- Control authority is a lease held in a five-member etcd cluster spread 2+2+1 across
  site A, site B and the witness.
- All four nodes compete for the lease and prefer a local peer, so a node failure and a
  site failure use the same mechanism.
- The lease is site-level to begin with. It is keyed by scope in the code so it can become
  per-corridor later.
- Lease TTL is about 2 seconds. A holder that cannot renew stops commanding before another
  node may acquire the lease.
- Every takeover increments an epoch number.
- The standby is hot. It receives all telemetry straight from the field processors and runs
  the control algorithms in shadow. Its outputs are compared with the active site's.
- The active site is swapped monthly so the takeover path stays exercised.

See ADR 0002 and ADR 0003.

## Command path

1. The operator console submits a request to the active site.
2. The active site is the only sequencer. It stamps each command with an epoch, a
   per-device sequence number, an expiry, a source class and, where relevant, a plan ID.
   Commands are valid for 10 seconds by default.
3. The command goes out through both sites' field gateways.
4. The field processor acts on the first valid copy and acknowledges the second as a duplicate.

Authority is separate from path. If the active site has lost its route to a cabinet, the
command still arrives through the other site.

## Field processor

- An ARM64 Linux box is the first hardware target.
- Dials in to both sites over NATS with TLS 1.3, mutual authentication and a per-device certificate.
- Publishes every telemetry message to both sites, de-duplicated by device ID and sequence number.
- Rejects any command with a lower epoch, a sequence number at or below the last applied,
  or a passed expiry.
- Keeps a priority slot per source class for each output: local maintenance, operator,
  response plan, algorithm, local fallback. The highest occupied slot drives the device.
- Holds each active plan as a separate claim. Speeds and lane states take the most
  restrictive claim: closed, an arrow, the lowest speed, open (ADR 0018). Message sign text takes the claim from the highest-priority plan.
- Is the source of truth for device state and active claims. It sends a full snapshot on
  every connect.
- With both sites unreachable, holds operator and plan claims for a configurable time,
  then clears them and blanks each device. Blank is what a sign shows whenever nobody knows better
  (ADR 0013).
- Reports controller rejections, such as a blocked permissive frame, against the plan ID.
- Runs the southbound drivers for each device protocol.

See ADR 0004, ADR 0005 and ADR 0006.

## Response plans

1. **Compute.** A pure function of the event, the road model version, the plans already
   active and device availability.
2. **Confirm.** The operator sees the explicit per-sign result. On confirmation it gets one plan ID.
3. **Send.** Sites transmit the explicit values to all signs at once. Nothing is
   recomputed after confirmation.

A plan that is not fully acknowledged within the plan timeout raises an alarm naming the
signs that have not confirmed.

An automatically detected incident produces a proposal only. Nothing reaches the road
until an operator confirms it.

See ADR 0007.

## Data and replication

| Data | Method |
|---|---|
| Live device state | Not replicated between sites. Each site builds it from field processor reports. |
| Operator events | Event log written by the active site and replicated asynchronously to the standby. Each site's working database is a projection of the log. |
| Configuration | One writable primary, replicated one way. Staged like code, with a last-known-good version. |
| History and audit | Append-only at each site, merged by event ID. Detector and event history is stored in TimescaleDB. |

A periodic job compares projection hashes per corridor, repairs any difference and raises
an alarm. Drift should be zero in steady state.

See ADR 0008.

## Deployment

- Core services are static Rust binaries supervised by systemd.
- Plugins are OCI images run as systemd units through Podman Quadlet.
- The product ships as a vendor-supplied virtual appliance: two VMs per site plus a small
  witness VM, with an image-based OS and an A/B root.
- No Kubernetes in the first version. A Helm chart becomes a supported second option when
  a customer requires it, and services are written so that this is a packaging change.

On vSphere: use anti-affinity rules for a site's two VMs, do not take snapshot-based
backups of the nodes, and do not rely on vSphere HA for availability.

See ADR 0009.

## Plugins

- Each driver or integration is its own process and talks to the core only over the bus.
- Bus credentials limit a plugin to its own device subjects.
- A plugin SDK wraps the lease, so single-active integrations get "active" and "standby"
  callbacks without reimplementing failover.
- Production nodes run signed plugins only. A node flagged as a lab may run unsigned ones.

See ADR 0010.

## Upgrades

1. Upgrade the standby site.
2. Run it in shadow and compare outputs automatically. A mismatch blocks the release.
3. Hand over the lease. A planned handover takes under a second.
4. Keep the old site on the old version for a soak period. The customer sets its length;
   the default is 7 days. Rollback is handing the lease back.
5. Upgrade the old site.

Field processor firmware moves through one unit, then one corridor, then the fleet. Each
ring advances automatically if its health checks pass.

This requires every release to interoperate with the previous one, in the field protocol,
the event log and between sites.

See ADR 0011.

## Known common-mode risks

- **Poison events.** Both sites consume the same event stream. Validate at the edge and
  dead-letter after a few failed attempts.
- **Bad config.** Stage config changes and keep a last-known-good version.
- **Time bombs.** Certificates, licences and full disks. Monitor them and stagger expiry
  dates between sites.
- **Reconnect storms.** Use jittered reconnects and backpressure.
- **Untested failover.** Covered by the monthly swap.

## Open questions

The questions that stood here on 24 December 2026 were decided on 25 December 2026. Where
this file and those ADRs disagree, the ADRs win.

- A sign whose display is unknown shows blank, not its default: ADR 0013.
- Break-glass, forcing one site active: ADR 0014.
- Overriding the shadow gate with an audited reason: ADR 0015.
- Claim hold, algorithm hold and plan timeout defaults, plugin signing, operator identity,
  the operator UI stack, the configuration database and detector measurements: ADR 0016.

Still open:

- The defaults listed as still provisional in ADR 0016.
- Traffic values: alert limits, queue-protection thresholds, and the priorities, speeds and
  texts of plans. These need a traffic engineer and the road authority's tables.
- What a blank variable speed sign means to a driver at the first customer (ADR 0013).
