# ADR 0024: A device on the network can be on any field processor that reaches it

- Status: Proposed
- Date: 2026-12-28
- Extends: ADR 0022 (shared devices). What is said there about rights, terms and times stays as it is.

## Context

With ADR 0022 a device on the network goes to another field processor when its own fails. The owner tried it on 28 December 2026 and
asked for more: every sign on the network has to find a place, not only those with a neighbour that has room. It should be as with virtual
machines on a cluster: a device prefers a host, but may run on any that can reach it, and an administrator can move it to any of them.
Signs on a serial line stay with the cabinet that they are wired to. The owner takes about one sign in ten to be serial.

## Decision

- **Any field processor.** Where a device may go is decided by what is configured (`shared`) and what a field processor says that it could drive. There
  is no list of neighbours. The one that is least full takes it, as before.
- **A preferred field processor.** Each shared device prefers one: the one that an administrator chose, or else the one that the installation gives it. All that
  ADR 0022 says of "home" is about the preferred one: it gets the device if it is there, the device goes back to it, and it keeps room for it.
- **An administrator can move devices** to any field processor that is there, could drive them and has room. This sets the preferred one, and the device moves at
  once, also with a plan on it: what it shows goes along, and nothing goes blank.
- **The choice is in the operator event log**, as a new kind of entry. So it outlives a change of control, and it is known who made it. The log says what
  is wanted. Who has a device is still known from the field processors only (INV-21).
- **Reach is found out by trying.** A field processor says of each sign that it drives whether the controller answers. If it has not answered for
  30 s, and another field processor could take the device, that one tries. After three without an answer it is the sign that is taken to be at fault, not the
  way to it. Then it goes to the preferred one and stays there until it answers. A device does not go back by itself to one that could not reach it, until that one has
  started again or an administrator moves the device.
- **Signs on one controller move together**, whether after a failure, back again or by order. Many controllers take one connection only, so two field
  processors would cut each other off. The driver says which signs share a controller. If any of them has a plan on it, all stay. Only if no field processor has room for all of
  them are they split.
- **Field processors tell what signs they have**: protocol, address, size, connection and whether the controller answers. That is a message of its own, apart from the
  report, because it hardly ever changes. Nothing is decided from it but the above.

## Consequences

- Every field processor needs the settings and the passwords of every sign on the network that it may take. One that is stolen gives them all away. An
  installation that does not want that lists fewer `shared` signs, and has fewer places to go.
- The sum of all limits has to exceed the number of devices by the largest field processor. The page of field processors shows whether there is room.
- A sign that is switched off is tried from up to three field processors, once. That takes about two minutes, in which it cannot be driven anyway.
- New bus subjects: `field.<fp>.signs`, `node.<node>.signs` and `driver.<driver>.signs`. The permissions of the bus have to be written again on every node and
  cabinet before the new release is used. Without them only the details are missing, and devices are not tried elsewhere.
- A node of the release before keeps the new entry in the log and passes it on, but does not act on it. If it takes control, devices go to where the installation
  has them, unless something is on them.

## Alternatives rejected

- **Balancing the load all the time**, as a cluster does with virtual machines. Each move is a moment without control, and signs load a field processor evenly.
- **Asking each sign from every field processor whether it can be reached.** Many controllers take one connection only, so the question could cut off
  the one that drives it.
- **The choice in the road model.** A new version of the road goes through both sites in steps. That is for the road, not for moving a sign in seconds.
- **The choice only in memory.** It would be forgotten with each change of control, and the signs would go back.
