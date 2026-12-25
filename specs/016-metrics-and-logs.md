# Spec 016: Metrics, logs and trace fields

- Branch: `m16/observability`
- Status: Done
- ADRs relied on: 0002, 0003, 0010, 0011

## Goal

Somebody who looks after the system sees from outside how each program is, before an operator
notices, and can follow one command from the person who gave it to the sign that shows it.

Each program answers `GET /metrics` at its health address in the text format of Prometheus. Every
line of a log says which program wrote it, and every line about a command names it in the same
way.

## Out of scope

- The server that collects metrics and logs, its alarms and its dashboards. No document names one.
- Metrics for each sign. The operator API and the history have the state of every sign.
- Metrics of a driver. It has no health address (spec 009), and the agent says how it is.
- Spans. One command has few steps, and its number ties them together (A4).

## Assumptions

- A1. The format is the text format of Prometheus, version 0.0.4, which most collectors read. It is
  written by a few lines of ours, because `fp-agent` may not have another dependency.
- A2. Nothing has a label with the name of a sign, a plan or a field processor, except the agent for
  itself. 5,000 field processors with their signs would be too much for a collector. Labels are only
  what the configuration or the program itself makes few: node, site, server, kind, result.
- A3. The page is made once a second by the loop that also says that it lives. If that loop hangs the
  page is old, but `caudalis_healthy` and `caudalis_ready` are worked out when somebody asks.
- A4. A command is named by `device`, `epoch` and `sequence` in every line about it, in every
  program. Together they are unique for ever (ADR 0003). Lines about a plan or incident have
  `plan` or `incident` as well.
- A5. Three lines of level `info` tell of a command that went well: who asked for it, that the agent
  carried it out, and that the node knows. An operator's line names the operator. Probes, one each
  second, are only logged at `debug`.
- A6. Every line starts with `program=`, the name that the program has in its certificate, for example
  `node-a1`. So lines of many machines can be put together and sorted by `at_ms`.
- A7. A certificate that expires stops the program from talking. When it does is a metric, and in its
  last **14 days** (provisional) the log warns once a day. A certificate that has been replaced on
  the disk is read again within a minute.
- A8. The time that a command takes is measured by the node which sent it, on its own clock, from
  the moment of issue to the first answer that settles it. A command counts once, by that answer. If
  the tenure ends before one comes, it counts as unconfirmed.
- A9. The metrics say nothing that is secret, but the address is open to whoever reaches it. By
  default it is on the machine itself. A collector on another machine needs `health` in the
  configuration set to an address of the maintenance network, and a firewall.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-01 to INV-07 | Not changed. The lines and counters only watch the acceptance of commands. |
| INV-14, INV-19 | Alarms are counted by kind, so that somebody who watches from outside sees them. |
| INV-26 | `caudalis_command_seconds` and `caudalis_in_control` show an interruption as it happens. |
| INV-30 | The shadow counts of the gate are metrics. |

## Acceptance criteria

- [x] AC1: Every page is valid: names, one type for each, escaped labels, no line twice. A page can be
  read while the loop hangs, and says so.
- [x] AC2 (INV-26): A node says whether it is in control, its epoch and how long that lasts, how many
  commands were sent, confirmed, refused and not confirmed, and how long they took.
- [x] AC3 (INV-14, INV-19, INV-30): A node counts alarms by kind, and says how many field processors
  and signs it hears, how far the other nodes have its events, how the comparison in shadow
  stands, and how the history goes.
- [x] AC4: An agent says which sites it reaches, what became of commands, how many signs are faulty or
  under local maintenance, which drivers run, and what waits for a site.
- [x] AC5: When a certificate expires is a metric of every node and agent that has one, and a warning
  in the log before.
- [x] AC6: In the lab the way of one command can be read from the logs of the node and the agent by its
  device, epoch and sequence, with the operator who gave it.
- [x] AC7: Metrics do not depend on how many signs or field processors there are, apart from their
  values.
- [x] AC8 (INV-01): A node says which members of the lease store answer it. The lease manager asks only
  until one does, so nobody noticed that a spare was used up.

## Plan

1. `host`: the page, the name of the program in each line, and the expiry of certificates (AC1, AC5).
2. `core`, `node`, `noded`, `api`: the counters and the page of a node, and its lines (AC2, AC3, AC6).
3. `fp-agent`, `probe`: theirs (AC4).
4. The lab, `deploy/README.md` with a table of metrics, the review queue (AC6, AC7).

## Handoff

- **Merged** as pull request 17, 2026-12-24, 4838ad7.
- **Done:** all steps, and what the review by a fresh agent found, mostly metrics that counted wrongly.
- **Next:** Watch a real installation, and set the limits for alerts by what it shows.
- AC8 came later, as part of milestone 18.
- **Failing:** nothing.
- **Blocked:** nothing.
- Not done: the pages were not checked with `promtool`, only by our own test of the format.
