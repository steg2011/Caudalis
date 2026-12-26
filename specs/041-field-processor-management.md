# Spec 041: Managing field processors

- Branch: fp/management
- Status: Done, not reviewed by a person
- ADRs relied on: 0021 (Proposed), 0003 (expiry), 0005, 0009, 0010, 0011

## Goal

On the page "Field processors" an administrator opens one and sees what it is, how busy it is, which services and features it
runs, and what its addresses are; restarts a service or the machine; and switches features on or off.

The owner asked for this on 27 December 2026.

## Out of scope

- Devices that go to another field processor when theirs fails: spec 042.
- Installing or updating software from the interface (ADR 0011, ADR 0021).
- Changing the configuration file of a field processor from the interface.

## Assumptions

- **A1** `caudalis-fp-manager` is a program apart from the agent, with its own configuration file, certificate and bus user
  `manager-ID`. It connects to both sites, to one server of each at a time, and goes on to the next if it cannot connect.
- **A2** It tells each site of the machine every 5 s, and at once when an order has been carried out: model, operating system, processor
  architecture, number of processors, load since the last time, memory in all and available, storage, temperature if the machine has
  a sensor, how long it has been up, and its network addresses. A value that cannot be read is absent, never zero.
- **A3** For each service that its configuration lists it tells: whether it is on, whether it runs, since when, how often systemd had to
  restart it, its memory and its share of a processor, and the devices that it serves. Which devices a driver serves is read from the
  configuration of the agent.
- **A4** Services are of two kinds. One without which the cabinet does not work (`service`) is always on. A `feature` can be switched.
- **A5** A feature is off while a file in the state directory of the manager says so, and its unit does not start then
  (`ConditionPathExists=!`). At its first start the manager switches off a feature that serves no device.
- **A6** An order has an ID and an expiry, 10 s as for a command (INV-07). The manager carries out each ID once. It refuses what its
  configuration does not list, and to switch off a feature that serves a device. It answers every order. To restart the machine it answers
  first.
- **A7** Every node of both sites passes an order on through its own server, so it arrives if any way is open. Both sites hear the
  answer.
- **A8** `POST /v1/cabinets/{field}/orders` needs the role of an administrator and a node in control. If the machine has not been
  heard for 12 s the order is refused, because nobody can carry it out.
- **A9** `GET /v1/machines` gives what each machine told last, how long ago, and the last orders with what came of them. None is
  kept over a restart of the node: the audit log is what lasts.
- **A10** A site never concludes anything about a sign from what a manager says (INV-21).
- **A11** The simulator runs the same decisions as the program (A5, A6) on a simulated machine. Its figures are worked out from the number
  of signs, and the page says that they are simulated.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-07 | The same expiry for orders. No command changes |
| INV-15 | A restart from the interface, of the agent or the machine, changes no display |
| INV-21 | Unchanged: the state of signs comes from the agent's reports only |

## Acceptance criteria

- [x] **AC1** INV-15: a restart of the agent and of the machine, ordered through the API in the middle of a plan, changes no display, and
  the signs take commands again afterwards (simulation).
- [x] **AC2** An order that is late, doubled, unknown, or would switch off what serves a device does nothing, and is answered.
- [x] **AC3** Only an administrator can order, and only through the node in control. The audit log has who, what and where.
- [x] **AC4** On a real Linux with systemd, as a user without rights: the program reads the machine, restarts a listed unit,
  switches a feature off and on, and may not touch another unit.
- [x] **AC5** It connects over a real bus with its own identity, and cannot send a report for a sign with it.
- [x] **AC6** The page shows all of A2 and A3 for one field processor, asks before a restart, and says what came of it.

## Test plan

| Criterion | Test |
|---|---|
| AC1 | `caudalis-sim`, `managing::inv_15_a_restart_from_the_interface_changes_no_sign` |
| AC2 | `caudalis-fp-manager`, unit tests of `manager` |
| AC3 | `caudalis-api`, `tests/api.rs` |
| AC4 | `caudalis-fp-manager`, `tests/systemd.rs`, in a container with systemd |
| AC5 | `caudalis-integration` |
| AC6 | By hand in the browser |

## Handoff

- **Done:** all criteria. AC4 runs in a container with systemd 257 and polkit of Debian 13, with the unit, the polkit rule and the user of `deploy/`.
  AC6 on 2026-12-27 in Chrome: a feature switched on, a field processor restarted and seen to come back.
- **Not tried:** a real field processor, so no model, temperature or load of one has been read. The lab has no manager, because its containers have no systemd.
- **Accept or change:** ADR 0021 is Proposed.
- **Failing or blocked:** nothing.
