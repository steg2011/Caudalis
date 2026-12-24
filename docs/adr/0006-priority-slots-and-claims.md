# ADR 0006: Priority slots and claims at the field processor

- Status: Accepted
- Date: 2026-12-24

## Context

Several sources can want different things from the same sign: a technician at the
cabinet, an operator override, one or more response plans, a control algorithm and the
local fallback. An algorithm command arriving after an operator override must not
overwrite it. Two overlapping incidents must combine safely, and lifting one must not
disturb the other. Message signs carry text, which cannot be combined the way speeds can.

## Decision

- For each device output the field processor keeps one slot per source class, in priority
  order: local maintenance, operator, response plan, algorithm, local fallback. The
  highest occupied slot drives the device. This follows the BACnet priority array model.
- The local maintenance slot is set at the cabinet and outranks every central source.
- Releasing a slot reverts the output to the next occupied slot.
- Within the response plan slot, each active plan is a separate claim identified by plan ID.
  - **Speeds and lane states:** the most restrictive claim applies. The lowest speed wins,
    and a closed lane beats an open one.
  - **Message sign text:** the claim from the highest-priority plan applies. Each plan
    type has a priority. A tie goes to the nearer incident.
- Removing a plan removes its claims and nothing else.
- Sign controllers keep their own interlock (permissive frames). A rejected frame is
  reported against the plan ID.

## Consequences

- Combining speed and lane claims is independent of arrival order, so overlapping plans
  need no central merge step.
- If each plan's own taper never drops more than the maximum step between consecutive
  signs, the combination of any number of plans does not either.
- A stale algorithm slot during a lease takeover never affects a manual override.
- The centre must show clearly when a device is under local maintenance, because no
  central command will take effect on it.
- Plan types need a defined priority table, and each text claim must carry its plan
  priority and its distance from the incident.
- Merge arrows do not follow the most-restrictive rule. Two plans can ask for arrows
  pointing into each other. This is caught at compute time (ADR 0007), with the controller
  interlock as the backstop.

## Alternatives rejected

- **Last command wins per device.** An algorithm cycle would overwrite an operator override.
- **Merging overlapping plans centrally before sending.** Needs a consistent view at the
  centre and recomputation whenever any plan changes.
- **Four slots with no local maintenance slot.** Local work would depend on the centre
  being reachable.
- **For message text: nearest incident wins, newest plan wins, or alternating both
  messages.** Plan priority was chosen as the primary rule.
