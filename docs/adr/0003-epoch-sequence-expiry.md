# ADR 0003: Epoch fencing, per-device sequence numbers and command expiry

- Status: Accepted
- Date: 2026-12-24

## Context

A lease alone does not stop a stale node from transmitting: a paused or partitioned
process may not know it has lost authority. Commands also travel over two paths and can
arrive duplicated, reordered or late. A stale "set 60" must never overwrite a newer
"set 80".

## Decision

- Every lease takeover increments an epoch number.
- The active site is the only sequencer. It stamps every command with the epoch, a
  per-device sequence number and an expiry time. Commands are valid for 10 seconds by
  default; the value is a setting.
- A lease holder that cannot renew stops commanding before another node may acquire the
  lease (self-fencing).
- The field processor rejects a command if its epoch is lower than the highest seen, if
  its sequence number is at or below the last applied for that device, or if it has expired.
- A duplicate is acknowledged as "already applied", which also gives the sending site a
  measure of path health.
- Commands are sent through both sites' gateways. Authority is separate from path.

## Consequences

- The field processor is the final fence. Safety does not depend on clocks agreeing
  between sites.
- The field processor needs one integer of state per device, with no ID cache to expire.
- Sequence numbers are per device and ordered together with the epoch.
- Expiry needs field processor clocks to be roughly correct. The tolerance is a config value.

## Alternatives rejected

- **Unique command IDs with a de-duplication cache.** Handles duplicates but not stale
  commands: if one copy is lost and a newer command is applied, the late copy of the older
  command is not a duplicate and would be applied.
- **Lease only, no fencing at the edge.** Unsafe under process pauses and partitions.
