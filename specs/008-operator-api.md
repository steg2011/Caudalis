# Spec 008: Operator API over HTTP and WebSocket

- Branch: `m8/operator-api`
- Status: In progress
- ADRs relied on: 0002, 0005, 0007, 0008

## Goal

A console, or a script, can see the road and act on it: report an incident, see the proposal
sign by sign, confirm it, clear a plan, set and release a sign, hand control over, and follow
every change and alarm live.

## Out of scope

- A user interface.
- Operator identity and sessions, which are an open question. What is here is provisional
  (A5).
- TLS (M10), configuration of the road (M11), history (M12).

## Assumptions

- A1. `crates/api`. Messages are defined in `caudalis/api/v1/api.proto` and travel as the JSON
  that protobuf defines for them. So no JSON is made by hand, and a client can be generated.
  JSON with a field that the server does not know is refused, because a typo in a command must
  not go unnoticed.
- A2. Every node serves the API. Only the node in control accepts anything that changes
  something. Any other answers 409 with the site that has control, and the client goes there.
  Requests are not passed on between nodes: the operator would not know who carried them out.
- A3. A node that is not ready serves its status and nothing else (INV-24). Its watchers are
  disconnected.
- A4. The API runs in the node's process but on a thread of its own, so that a slow request
  cannot hold up a lease renewal. Reads are served from a copy that is refreshed four times a
  second, and after every change made through this API. So any number of readers cost the core
  the same.
- A5. PROVISIONAL, an open question in `docs/architecture.md`: an operator is a name, a role
  and the SHA-256 of a random token in the configuration of the node. The token comes as a
  bearer token. Roles: `viewer` reads, `operator` also acts on the road, `supervisor` also hands
  control over. Without any operator in the configuration nobody gets in.
- A6. The name of the operator goes into the event that the action writes. That needs a new
  field in `Event`, which the previous release ignores.
- A7. It is plain HTTP until M10. The address it listens on is a setting with 127.0.0.1 as
  default.
- A8. The ID of a proposal has a random part that is new at each start of the node. Otherwise
  the ID of a proposal that a client still shows could come to mean another one.
- A9. A confirmation that is repeated because its answer was lost answers 404. The client sees
  the plan in the list of plans.
- A10. The last 1 000 alarms of this node are kept in memory. A durable record comes with M12.
- A11. Whether an override was carried out can be asked by the epoch and sequence that the
  answer has. The API does not wait for the sign.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-18 | What was proposed is what is sent |
| INV-20 | Conflicts must be accepted explicitly |
| INV-24 | No operator session at a node that has not caught up |
| INV-29 | The new field in the event log |
| INV-32 | Only a confirmation by an operator sends commands |

## Acceptance criteria

- [ ] AC1: without a valid token every request answers 401, and a role that does not suffice 403.
  The check covers every route there is.
- [ ] AC2 (INV-24): a node that is not ready answers 503 to all but its status, and closes the
  connections of watchers.
- [ ] AC3 (INV-32, INV-18): reporting an incident sends nothing. Confirming the proposal sends
  exactly the values that were shown.
- [ ] AC4 (INV-20): a proposal with conflicts is confirmed only if the request accepts them, and
  the refusal lists them.
- [ ] AC5: a node not in control answers 409 with the site that has control, and changes nothing.
- [ ] AC6: a watcher that applies every update to its first snapshot has what a new watcher
  gets, whatever happened meanwhile. One that is too slow gets a new snapshot. Property test.
- [ ] AC7: a proposal ID of an earlier start of the node is not found.
- [ ] AC8: the events that an operator causes carry the name, at every node.
- [ ] AC9: malformed, oversized and unknown input answers 4xx and has no effect.
- [ ] AC10 (INV-26): on real links, a client that follows the 409 answers and the status goes on
  commanding within 5 s after the node in control has lost power (`just integration`).

## Plan

1. `proto`: the API messages, the operator in `Event`. `core`: who acts, changed devices.
2. `api`: the copy, updates and watchers (AC6).
3. `api`: HTTP routes and roles (AC1 to AC5, AC7 to AC9).
4. `integration`: the lab with the API (AC10).

## Handoff

- **Done:** this spec.
- **Next:** plan step 1.
- **Failing:** nothing.
- **Blocked:** nothing.
