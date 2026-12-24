# Spec 009: Programs, units, health and a lab in Docker

- Branch: `m9/deployment`
- Status: Done
- ADRs relied on: 0002, 0009, 0010

## Goal

A site node and a field processor agent are programs that somebody can install: configured by
a file, supervised by systemd, observed through health endpoints. One command brings up two
sites, a witness and two field processors in Docker, for development and demonstrations.

## Out of scope

- The virtual appliance: operating system image, A/B root, its updates.
- TLS and bus credentials (M10), Postgres (M11, M12), metrics (M16), the ARM build (M15).
- Signing plugins. Who may sign is an open question.

## Assumptions

- A1. Two programs: `caudalis-node`, with the core, the gateway and the operator API, and
  `caudalis-fp-agent`. The first is in a crate of its own, `crates/noded`, because the API
  builds on `crates/node`.
- A2. The configuration is a text file of lines: a key and words, with `#` for comments and
  double quotes around a word with spaces. `CAUDALIS_CONFIG` or the first argument names it. No
  crate for a file format is allowed in the field processor agent, and one format for both
  programs is simpler. An unknown or repeated key is an error, and the program does not start.
- A3. The road model and the wiring of field processors are in a second file with the same
  format, until M11 moves them to Postgres.
- A4. `GET /healthz` tells whether the program's loop turns, `GET /readyz` whether it can do its
  work: a node, whether it serves operators; an agent, whether it is connected to a site and
  can save its state, without which it refuses every command. They
  are on an address of their own, by default on the loopback interface, need no token and tell
  nothing else. `caudalis-node health` asks them, for containers that have no other tool.
- A5. systemd's watchdog restarts a program whose loop has not turned for 10 s. The lease and
  the field processors' own rules cover that time. Nothing else restarts a program for being
  unwell: one that is not ready is doing what it can.
- A6. etcd and NATS run as containers through Quadlet at each node, on the host's network and
  with fixed versions. Our own programs run directly under systemd (ADR 0009).
- A7. A lab node must never hold the lease of a production network (ADR 0010), and two nodes
  whose configurations name different networks must not hold two leases for the same signs. So
  the lease store carries a mark, such as `production ring-road`. Who takes the first lease
  writes it, and every lease is taken under the condition that it is the same. A node with
  another kind or network gets no answers and raises an alarm. A lab node does not mark a store
  that has leases without a mark. Changing either word for an installation takes a new lease
  store, or a person who changes the mark by hand.
- A8. One lease store is for one installation.
- A9. Images are accepted only with a signature, by `deploy/containers/policy.json`. The key
  there is a placeholder. The policy for labs accepts everything.
- A10. Docker Compose is for the lab only (ADR 0009). A machine of the lab can be turned off, and
  a node can be cut off from the other nodes while it still reaches the cabinets.
- A11. Logs go to the standard output as one line for each event, `key=value`. The level comes
  from `CAUDALIS_LOG`. M16 has the rest.
- A12. Times in the configuration have limits, because outside them the program would break an
  invariant without a word: a claim hold shorter than 10 s clears every plan at a restart, before
  a site can be reached.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-01 | A lab node cannot get the lease of a production network |
| INV-15 | A restart of the agent's program changes nothing on the road |
| INV-24 | Readiness of a node |
| INV-26 | The lab shows a takeover |

## Acceptance criteria

- [x] AC1: the example configurations are read. Every mistake in a file is reported with its
  line, and the program does not start. Property test: no file makes the reader panic.
  Test: `noded config::tests`, `noded road::tests`, `fp-agent config::tests`, `host settings::tests`.
- [x] AC2 (INV-24): `/healthz` and `/readyz` tell the truth: a loop that hangs is not healthy,
  a node that catches up is healthy and not ready.
  Test: `host the_endpoints_tell_the_truth`, `slow_people_do_not_hold_up_others`, `noded
  a_node_that_is_alone_lives_and_is_not_ready`, and the health checks of the lab.
- [x] AC3: the watchdog is fed only while the loop turns.
  Test: `host the_watchdog_is_fed_while_the_loop_turns`, and `tests/program.rs` of both programs.
- [x] AC4 (INV-01): a node of another installation than the lease store never gets the lease, and
  raises an alarm (`just integration`).
  Test: `integration inv_01_a_lab_node_never_holds_the_lease_of_a_production_network`.
- [x] AC5: `systemd-analyze verify` accepts every unit, and Podman's generator every Quadlet
  file. Every program and file that a unit names exists here.
  Test: `scripts/test-units.sh`, a part of `just check`. It says so if systemd or Podman is not there.
- [x] AC6 (INV-26, INV-15): in the lab, an operator's command reaches a sign, goes on doing so
  after the node in control is killed, and a restarted agent changes nothing
  (`just lab-test`).
  Test: `integration inv_15_26_the_lab_plays_outages`.

## Plan

1. `host`: configuration files, health endpoints, watchdog, log lines (AC1 to AC3).
2. `noded` and the agent's program.
3. `etcd`, `node`: the lab mark (AC4).
4. `deploy`: units, Quadlet, policies, the lab and its test (AC5, AC6).

## Handoff

- **Merged** into `main` with pull request 10, as c2d13f2.
- **Done:** all of the plan.
- **Reviewed** by a fresh agent. Fixed: two spellings of a network's name gave two nodes control
  under one epoch; the mark was read once and then believed; an agent that could not save said
  that it was ready; settings that break an invariant were accepted; Podman was not told where
  to find signatures; misspelt units passed the check; a slow client held up the health
  endpoint; nothing tested the programs with a watchdog.
- The lab prints how long a takeover takes and allows 10 s, as it shares its machine. The limit
  of INV-26 is asserted in the scenarios of `just integration`.
- **Next:** install the units on a real machine.
- **Failing:** nothing.
- **Blocked:** nothing.
- Units and Quadlet files are checked by `systemd-analyze` and Podman's generator. Nobody has
  installed them on a machine yet.
- A driver cannot deliver what detectors measure yet: the contract of spec 007 has no message for
  it, so the agent's program reports no detectors, and the algorithms of a real installation
  would see none.
