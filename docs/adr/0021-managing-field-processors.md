# ADR 0021: Field processors are managed from the operator interface, by a program of their own

- Status: Proposed
- Date: 2026-12-27
- Extends: ADR 0010 (plugins as processes, a plugin manager), ADR 0009 (systemd and Podman run everything)

## Context

The owner asked on 27 December 2026 to see each field processor in the interface (device type, processor, memory, address, what
runs on it), to restart its services or the whole machine, and to switch features on only where they are needed, so that the
load stays low. Until now nothing could be asked of a field processor but to show something on a sign. ADR 0010 already calls
for a plugin manager in the product.

## Decision

- A program of its own, `caudalis-fp-manager`, runs on each field processor. It tells both sites how the machine and its services
  are, and carries out orders. The agent that drives the signs is not changed for it, and does not depend on it.
- It has a bus identity of its own, which may tell and answer, and hear orders. It cannot speak for a sign, and the agent cannot
  give an order.
- An order names one of three things: restart a service, restart the machine, switch a feature on or off. A service or feature is one
  that the configuration of that field processor lists. There is no way to run anything else, or to send a program or a setting.
- An order comes from an administrator, through the node in control, and expires like a command. It is in the audit log.
- systemd carries it out. The manager has no rights of its own but to start, stop and restart the units listed, and to restart
  the machine, given by a polkit rule.
- What is switched on is kept on the field processor, not at a site (as ADR 0005 has it for the signs). A feature that serves
  a device cannot be switched off. One that has never been decided on is on if it serves a device, and off if not.

## Consequences

- A manager that fails takes no sign with it, and one that is lost with its storage leaves every feature on: more load, and no dark sign.
- A new feature reaches a field processor as a unit and a line in its configuration, with a release (ADR 0011). The interface does not
  install software.
- During a restart of the agent or the machine the signs hold what they show (INV-15), and nobody can change them.

## Alternatives rejected

- **The agent does it.** It is the last fence for every sign, so it stays small, and it cannot restart itself when it hangs.
- **SSH from the site.** It can do anything, and leaves no record of what was meant.
- **An orchestrator such as Kubernetes.** ADR 0009 rejects it.
- **The sites hold the desired state and enforce it.** Two sites would have to agree about a machine that is on its own for hours.
