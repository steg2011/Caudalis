# ADR 0002: Two independent sites, lease-based active and hot standby, with a witness

- Status: Accepted
- Date: 2026-12-24

## Context

Most road agencies run a primary and a backup control centre. Two sites cannot form a
quorum on their own. A standby that takes over whenever it "cannot see the master"
produces two masters when the inter-site link is cut. The system must also resist
common-mode failure: a bad release or config that hits everything at once.

## Decision

- Two fully independent sites. Each has two nodes, and every node runs the full stack.
- Sites share no infrastructure: no common DNS, NTP, registry or CA issuing path.
- Control authority is a lease held in a five-member etcd cluster spread 2+2+1 across
  site A, site B and a witness at a third location. etcd was confirmed as the lease store
  on 24 December 2026.
- All four nodes compete for the lease and prefer a local peer. A dead node and a dead
  site are handled by the same mechanism.
- Lease TTL is about 2 seconds.
- The lease is site-level at first and keyed by scope in the code, so it can become
  per-corridor without a redesign.
- The standby is hot. It receives all telemetry directly from the field processors and
  runs the control algorithms in shadow, computing but not transmitting.
- The active site is swapped on a schedule so the takeover path is exercised routinely.

## Consequences

- Takeover takes 2 to 3 seconds. A planned handover takes under a second.
- Loss of the witness alone, or of the inter-site link alone, changes nothing.
- A site that has lost both the other site and the witness cannot hold the lease. A
  break-glass procedure for that double failure is an open question.
- There is one failover path to build and test, not one for nodes and another for sites.
- The witness is a small box that runs only a consensus member.

## Alternatives rejected

- **One cluster stretched across both sites and the witness.** Simpler application, but
  one control plane, one upgrade and one config: shared fate.
- **Master and backup with visibility-based takeover.** Split-brain on a link failure.
- **Lockstep replication in the style of VMware FT.** It replicates the software fault
  that caused the crash, and control cycles of tens of seconds do not need it.
- **Both sites transmitting independently computed commands, first arrival wins.** Sites
  see detector data with different timing, so adjacent gantries can end up applying
  different sites' answers. Unsafe.
