# ADR 0007: Response plans are computed once, confirmed, then sent as explicit values

- Status: Accepted
- Date: 2026-12-24

## Context

An incident at one location implies a set of related sign values upstream: for an incident
at marker 10, sign 9 shows 40, sign 8 shows 60, sign 7 shows 80. This is a relational
calculation over the road model. If each site performed it independently at send time,
any difference in road model or live state between sites would put inconsistent values on
adjacent signs.

## Decision

- **Compute.** The plan is a pure function of the event (location, lanes, type), the road
  model version, the plans already active and device availability.
- **Confirm.** The operator sees the explicit per-sign result. On confirmation the plan
  gets one plan ID and is stamped with the road model version.
- **Send.** Sites transmit the explicit values to all signs at once. Nothing is recomputed
  after confirmation.
- A plan that is not fully acknowledged within the plan timeout raises an alarm naming
  the signs that have not confirmed.
- A sign that is dark or unreachable is handled at compute time: the proposal shifts the
  taper around it. If a sign fails after confirmation, the system alarms and offers a
  recomputed plan for the operator to confirm. It does not adjust silently.
- A proposal is checked against active plans for conflicts that claims cannot resolve,
  such as opposing merge arrows.
- An automatically detected incident produces a proposal only. Nothing reaches the road
  until an operator confirms it.

## Consequences

- What the operator approved is exactly what reaches the road, and is what the audit log records.
- A road model mismatch between sites can only produce a different proposal, never an
  inconsistent corridor.
- Each site computes from its in-memory road model, so the database stays out of the
  control path.
- Activation is as fast as one dispatch.
- Because signs change at once and not in order, a partial delivery can briefly leave a
  speed drop larger than the maximum step between two signs on different controllers.
  Controller permissive frames only guard signs on the same controller. The plan timeout
  alarm is what bounds this, so its default needs choosing with care. It is an open question.
- The maximum speed step is configured per corridor and defaults to 20 km/h. It is
  guaranteed once a plan is fully acknowledged, not during activation.
- Every plan depends on an operator being present. Incident detection shortens the time
  to a proposal, not the time to a sign change.

## Alternatives rejected

- **Send the incident and let each site expand it.** Sites could diverge.
- **Expand the plan at the field processor.** A taper spans several field processors, and
  none of them has the whole road model.
- **Activate upstream first, each step gated on the previous acknowledgement.** Considered
  and not chosen. It keeps the speed step rule true at every moment, at the cost of a few
  acknowledgement round trips before the last sign changes.
- **Apply protective speeds automatically on detection.** Not chosen; every change to the
  road is operator-confirmed.
