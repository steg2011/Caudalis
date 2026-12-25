# ADR 0014: Break-glass: an administrator can force one site active

- Status: Accepted
- Date: 2026-12-25

## Context

ADR 0002 leaves one case unresolved. A site that has lost both the other site and the
witness cannot reach quorum, so it cannot hold the lease. Nobody is in control, and under
ADR 0013 the signs go blank when their hold timers end. Until now nothing existed for this
case.

## Decision

An administrator can force the surviving site to take control without the lease store.

- It is an explicit action at that site, through the admin CLI, by a local break-glass
  account. It requires a reason.
- It is written to the audit log with who, when, why and the epoch taken.
- The forced tenure takes an epoch higher than every epoch the site knows of, so field
  processors accept it under the existing highest-epoch rule.
- When the lease store is reachable again, the forced site hands control back into the
  normal lease. No later tenure may get an epoch at or below the forced one.
- A forced site gives up control at once when it learns of a higher epoch.

## Invariants this decision requires

To be added to `docs/invariants.md` with the code and its tests:

- A forced tenure's epoch is higher than every epoch issued before it, and no later tenure
  is given an epoch at or below it.
- A forced site stops commanding when it learns of a higher epoch.
- Every forced takeover and its end are in the audit log.

## Consequences

- This is the one way to get two authorities. The system cannot tell a dead site from a
  partitioned one. If both sites are forced, field processors follow the higher epoch, but
  two control rooms each believe they are in control.
- The runbook must therefore require confirmation by voice that the other site is down
  before forcing, and must say that only one site is ever forced.
- Break-glass depends on local accounts that work with no directory service (ADR 0016).
- The lease manager and the command path change. Those changes need simulation tests for
  forcing during a partition, forcing both sites, and recovery of the store.

## Alternatives rejected

- **No override.** Signs stay blank until quorum returns, however long that takes.
- **Automatic takeover after a timeout.** A partitioned site cannot know the other site is
  dead, so this is split-brain by design.
