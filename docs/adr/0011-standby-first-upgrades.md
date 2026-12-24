# ADR 0011: Standby-first upgrades with shadow comparison and lease handover

- Status: Accepted
- Date: 2026-12-24

## Context

The availability target includes planned work (ADR 0001). The most likely cause of an
outage longer than a minute is not hardware but a bad release or bad config reaching both
sites at once.

## Decision

Every change to the application, the OS or the config follows the same path:

1. Upgrade the standby site while the active site carries the load.
2. Run the standby in shadow and compare its outputs with the active site's
   automatically. A mismatch blocks the release.
3. Hand over the lease. A planned handover is a release and acquire.
4. Keep the old site on the old version for a soak period. The customer sets its length;
   the default is 7 days. Rollback is handing the lease back.
5. Upgrade the old site.

A shadow mismatch in step 2 blocks the release with no override. Outside upgrades, the
active site is swapped monthly to keep the takeover path exercised.

Supporting rules:

- Every release interoperates with the previous one: in the field protocol, in the event
  log and between sites.
- Database migrations are expand then contract, in separate releases.
- Field processors have dual firmware images with automatic rollback on a failed health
  check. Rollout is staged: one unit, then one corridor, then the fleet. Each ring advances
  automatically if its health checks pass.
- Restarting a field processor never changes what its devices display.

## Consequences

- A monthly release costs under a minute of the annual budget.
- Rollback takes seconds and does not depend on reinstalling anything.
- The team must maintain compatibility with the previous release at all times, and test it
  against the previous release's binaries.
- While one site is being upgraded there is no cross-site redundancy, so the upgrade
  window should be kept short.

## Alternatives rejected

- **Rolling upgrade across one shared cluster.** A bad release reaches every node, with no
  untouched site to fall back to.
- **Upgrade both sites in a maintenance window.** Exceeds the interruption limit.
