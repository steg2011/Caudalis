# ADR 0015: The shadow gate can be overridden with an audited reason

- Status: Accepted
- Date: 2026-12-25
- Supersedes: "A shadow mismatch blocks the release with no override" in ADR 0011.

## Context

ADR 0011 blocks a release whenever the upgraded standby's shadow output differs from the
active site's. A release that changes a control algorithm on purpose always differs, so it
could never be released. Spec 014 also records that the gate is enforced by the admin
program and not by the node, so a caller of the API goes around it.

## Decision

- An administrator may override a shadow mismatch for one handover by recording a reason.
- The override is written to the audit log with who, when, the reason, the two releases
  and the corridors that differed.
- An override covers one handover only. The next release is gated again.
- Without an override, a mismatch still blocks the release.

## Consequences

- An audited override only means something if the gate cannot be bypassed unaudited. The
  gate therefore has to be enforced by the node, with the override as the only way past
  it. This follows from the decision; it was not asked as a separate question.
- The release notes of a release that changes an algorithm should say which differences
  are expected, so the administrator can compare them with what the gate reports.

## Alternatives rejected

- **Two-person override.** A second administrator must approve. Safer, and slower for a
  small team.
- **No override ever.** A changed algorithm would ship under a new name and run in shadow
  beside the old one. Cleanest, and the most work.
