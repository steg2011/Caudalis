# ADR 0022: A device on the network can go to another field processor when its own fails

- Status: Proposed
- Date: 2026-12-27
- Extends: ADR 0005 (the field processor is the source of truth), ADR 0003 (epochs), ADR 0004 (which field processor a device is on),
  ADR 0010 (drivers)

## Context

The owner asked on 27 December 2026 that sign controllers which are on the network, and not wired to a cabinet, go to another field
processor when theirs is off, as Nx Witness does with cameras when a server fails. Only such devices may move, and none of the
others may get more than it can carry.

Until now each device was on one field processor for good, and only that one could ever drive it. That is what kept two from driving one
sign. If two did, the sign would show one thing and then another, and neither would know.

## Decision

- **Shared devices.** The configuration of a field processor names those of its devices that others may drive (`shared`). Every other field
  processor that may take one has it in its configuration too. All other devices stay where they are, whatever happens. Nothing is shared
  unless it is configured.
- **A right that runs out.** A field processor drives a shared device only while it has the right to. It asks the node in control every 5 s.
  The right lasts 75 s from the moment it asked. The node in control gives it to another only when 90 s have passed since it was last
  given, or when the holder has said that it let go. A node that has just taken control does not know what the last one gave, so it
  waits 90 s before it gives anything to a new holder. Who has a device goes on with it meanwhile.
- **75 s is longer than the claim hold** (60 s, ADR 0016). So a field processor that is cut off has blanked its signs (INV-16) before it lets go
  of them, and there is never one with an old limit that nobody looks after.
- **Terms.** Each time a device goes to another holder, that gets a term: the epoch and the next number in the command sequence of the device.
  Nobody sends a command with that number. So the order of commands holds across the move (INV-05, INV-06): what was sent before is refused.
- **What it is to show** goes with the right: what the last holder reported, without the plans and overrides that have ended since, and without
  anything set at the cabinet. The sign does not go blank in between if it was not blank already.
- **Where to.** Home, if its own field processor is there. Otherwise to the one that is least full, measured against its own limit,
  and only if there is room. What belongs to a field processor counts against its limit also while it is away. The limit is 64 devices
  unless configured otherwise (spec 042 has the measurements). If there is no room anywhere the device stays without a holder, and
  operators are told.
- **Back home** when its own field processor has been there for 5 minutes and nothing is on the device: no plan and no operator. The holder lets go first,
  so this takes seconds.
- **A device in the hands of somebody at the cabinet does not move.**
- **The field processors remember** who holds what, in the state on their disk and in what they ask. Sites keep nothing of it. Each gateway learns
  who may speak for a device from the answers that pass through it.
- **A driver leaves controllers alone** that its field processor has no right to. It is told by a new message, `Attend`. A controller often takes
  one connection only.

## Consequences

- Signs on the network come back about 90 s after their field processor fails, and show meanwhile what they showed. That is slower than a
  failover of cameras, which may be recorded twice without harm.
- If no node is in control for 75 s, shared signs keep their frames but nobody corrects them until one is. Wired signs are as before. The
  same holds if both sites are unreachable. The time-out in the controller of the sign is what is left then.
- A sign that is dark when its field processor gives up may light up later with an old frame, with nobody there to blank it.
- The agent now refuses commands for a device that it has no right to, before it looks at anything else. The rules of acceptance (ADR 0003) are
  as they were.
- Each field processor needs the settings, and the passwords, of the signs that it may take over.
- After a start of the whole platform nobody drives shared signs for 90 s. After a change of control only a failover takes longer: the 90 s begin
  again.
- Nobody can set a sign from a cabinet that has no right to it. That includes its own cabinet while no site can be reached.
- A field processor in the wrong hands could claim any device that is shared. Before, it could only speak for its own.
- To end sharing of a device, take it out of `shared` in the other field processors first, and at its own last.
- Whether a field processor can reach a sign of another one over the network is not known until it takes it. A sign that it cannot
  reach is reported as failed, and stays there.
- Put the new release, and the new rights on the bus, on every node before the first `shared` line, or those signs stay without a holder.

## Alternatives rejected

- **Another field processor takes over as soon as it does not hear the first.** Two that cannot hear each other would drive the same sign.
- **A new controller that gives devices away as soon as all field processors have asked it.** One of them may be cut off from this site only, and
  still have a right that the last controller gave.
- **A shorter time.** The right has to outlast the claim hold. Whoever wants it faster has to give up signs sooner when the sites are lost.
- **An address that moves between two field processors (VRRP).** It moves all or nothing, doubles the machines, and does not
  work over a routed network.
- **Sites drive network signs themselves.** Then a lost link to a site darkens signs, which ADR 0004 and ADR 0005 are there to prevent.
- **Assign devices in the road model.** A new version of the road has to go through both sites, in steps, and takes a person.
- **Keep the assignment in the event log.** It would be a second truth about the road beside the field processors (INV-21).
