# Spec 008: Operator API over HTTP and WebSocket

- Branch: `m8/operator-api`
- Status: Done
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
- A12. A node that has not answered for a second counts as not ready, so that nobody acts on
  what it last said.
- A13. A browser cannot send a bearer token when it opens a WebSocket. How a console in a
  browser signs in belongs to the open questions of identity and of the UI.
- A14. Everybody who connects is let in at once. A connection that has not shown a valid token is
  closed after 5 s, or earlier if 256 newer ones have come. Those with a token have 512 places of
  their own. Who takes nothing of an answer for 10 s is given up.
- A15. A request that has waited for the core for 2 s is not carried out any more. The sender is
  about to give up, and may do something else instead.
- A16. An override must be something that the sign can show at all: a speed from 1 to 200 km/h, a
  lane state, or a text of up to 500 characters. Anything finer is up to the driver. If the sign
  refuses, there is an alarm, and the event log goes on saying what was asked for.
- A17. A client should send an `incident_id` with a report. If it does not, a report that is
  repeated because its answer was lost makes a second incident.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-18 | What was proposed is what is sent |
| INV-20 | Conflicts must be accepted explicitly |
| INV-24 | No operator session at a node that has not caught up |
| INV-29 | The new field in the event log |
| INV-32 | Only a confirmation by an operator sends commands |

## Acceptance criteria

- [x] AC1: without a valid token every request answers 401, and a role that does not suffice 403.
  The check covers every route there is.
  Test: `api nobody_gets_in_without_a_token_or_beyond_a_role`
- [x] AC2 (INV-24): a node that is not ready answers 503 to all but its status, and closes the
  connections of watchers.
  Test: `api inv_24_a_node_that_is_not_ready_serves_nobody`,
  `api inv_24_a_node_that_hangs_serves_nobody`
- [x] AC3 (INV-32, INV-18): reporting an incident sends nothing. Confirming the proposal sends
  exactly the values that were shown.
  Test: `api inv_18_32_only_what_was_confirmed_reaches_the_road`
- [x] AC4 (INV-20): a proposal with conflicts is confirmed only if the request accepts them, and
  the refusal lists them.
  Test: `api inv_20_conflicts_have_to_be_accepted`
- [x] AC5: a node not in control answers 409 with the site that has control, and changes nothing.
  Test: `api a_node_not_in_control_changes_nothing`
- [x] AC6: a watcher that applies every update to its first snapshot has what a new watcher
  gets, whatever happened meanwhile. One that is too slow gets a new snapshot. Property test.
  Test: `api a_watcher_has_what_a_new_one_gets`, `core nothing_that_changes_is_missed`,
  `api a_slow_watcher_catches_up`
- [x] AC7: a proposal ID of an earlier start of the node is not found.
  Test: `api a_proposal_of_an_earlier_start_is_not_found`
- [x] AC8: the events that an operator causes carry the name, at every node.
  Test: `api events_name_the_operator`. The events themselves are the same at every node (spec 004).
- [x] AC9: malformed, oversized and unknown input answers 4xx and has no effect.
  Test: `api input_that_makes_no_sense_has_no_effect`
- [x] AC11 (INV-14): the operator hears of an override that a sign refuses.
  Test: `sim inv_14_a_refused_override_is_an_alarm`, `api inv_14_a_refused_override_is_an_alarm`
- [x] AC12: strangers cannot keep operators out, and what a node could not do in time it does not
  do later. Test: `api strangers_do_not_keep_operators_out`,
  `api a_request_that_waited_too_long_is_not_carried_out`, `api visitors::tests`
- [x] AC10 (INV-26): on real links, a client that follows the 409 answers and the status goes on
  commanding within 5 s after the node in control has lost power (`just integration`).
  Test: `integration inv_26_an_operator_goes_on_when_the_active_node_is_lost`

## Plan

1. `proto`: the API messages, the operator in `Event`. `core`: who acts, changed devices.
2. `api`: the copy, updates and watchers (AC6).
3. `api`: HTTP routes and roles (AC1 to AC5, AC7 to AC9).
4. `integration`: the lab with the API (AC10).

## Handoff

- **Merged** into `main` with pull request 9, as fc77be2.
- **Done:** all plan steps.
- **Reviewed** by a fresh agent, which found: strangers could lock operators out, and a request
  could be carried out after its sender had given up (A14, A15); values that no sign can show were
  taken (A16); tests that did not notice wrong roles, a slow watcher or a watcher of a node that
  hangs; large frames were kept; the view was encoded for each reader. All fixed. Left for the
  profiling after M17: each tick looks at every command and override of the tenure.
- **Next:** decide A5, how operators prove who they are.
- **Failing:** nothing.
- **Blocked:** nothing.
