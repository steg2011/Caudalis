# Signs and cabinets

## A sign does not obey

What a sign shows is decided in its cabinet, by the highest of these that is set: local maintenance,
an operator, plans, an algorithm, the default.

1. Somebody at the cabinet may have taken it over. Operators see that as local maintenance, and
   `caudalis_signs{state="maintenance"}` counts it. It can only be given back there.
2. `caudalis history sign speed1 "2026-05-01 07:00" now` tells what it showed and who wanted that. If the
   command is there, see how the cabinet answered: [follow the command](../../deploy/README.md#logs).
3. A command that was refused says why in the line `command not applied` of the agent, at the level
   `debug`, and in the alarm. "epoch … is below …" at every sign means that the lease store has
   forgotten the epoch: [The lease store has lost its data](nobody-in-control.md#the-lease-store-has-lost-its-data).
4. "expired" at one cabinet alone means that its clock is wrong. Commands are good for a few seconds only.
   Put its time service right. `expiry-tolerance` helps with up to 5 seconds until then.
5. The sign is faulty: its driver does not answer, or its controller says so. See
   [A driver has stopped](#a-driver-has-stopped).

Tried by: `inv_10_the_highest_occupied_slot_drives_the_sign`, `inv_07_expiry_boundary`

## Commands are slow or not confirmed

A command takes well below a second. Whoever sent it knows after a few seconds at most whether it was
carried out: `caudalis_commands_total` counts `applied`, `refused` and `unconfirmed`. "Unconfirmed"
means that nobody knows. The sign shows the truth, and the next report tells it, every 5 seconds.

1. Only one cabinet? Look at its connection: `caudalis_site_connected` there.
2. All of them? Then it is the node in control. If `caudalis_loop_gap_seconds` counts rounds longer
   than 0.5 s, the machine is too slow, and `caudalis_bus_connected` tells whether it reaches the other servers.
   `caudalis handover` to the other site if that one is well.
3. Only a sign that is new on the road? A node that has not taken the version yet does not know the way to it.
   `caudalis status` tells which version each node runs. See [The road](road.md#a-version-is-refused).

Tried by: `inv_19_the_metrics_tell_what_happens`

## A cabinet is silent

**By itself.** Its signs keep what they show. When it hears neither site, the last speed of an algorithm
goes after 20 seconds (`algorithm-timeout`) and gives way to the fallback, and plans and overrides go
after 60 seconds (`claim-hold`). Then **every sign is blank**, which is on purpose: nobody knows what it should
show (ADR 0013). Local maintenance stays.
Measurements wait for an hour (`buffer`) and come later.

**Do.**

1. Do both sites miss it? Then it is the cabinet or its line, or its certificate has expired.
2. At the cabinet: `sudo caudalis-fp-agent signs /etc/caudalis/fp-agent.conf` shows every sign and why it
   shows that. This needs no network.
3. `systemctl status caudalis-fp-agent caudalis-cabinet-nats`, and
   `journalctl --unit caudalis-fp-agent --lines 50`.
4. To set signs by hand meanwhile, see [deploy/README.md](../../deploy/README.md#at-a-cabinet). Give
   each one back afterwards, or the centre will never move it again.

**It worked if** the agent logs `connected` for both sites. Within seconds the signs show their defaults again,
except those of plans that are still in force: they stay blank until the plan is cleared or a new one uses them.
Plans that were given up do not come back.
Operators get [sign_lost](alarms.md#sign_lost) or [not_acknowledged](alarms.md#not_acknowledged), and
ask for new proposals.

Tried by: `inv_16_both_sites_unreachable`, `a_site_that_was_away_hears_what_was_measured`, `inv_10_15_somebody_at_the_cabinet_takes_a_sign_over`

## A driver has stopped

**By itself.** The sign keeps its frame if its controller does. The agent reports the signs of this driver
as faulty, refuses commands for them, and tells the driver what they should show as soon as it is
back. New plans are worked out around them.

**Do.** `caudalis_driver_up` names it. `systemctl status` and `journalctl` for its unit, for example
`caudalis-driver-sample`. A driver that may not use the bus needs a new `users.conf`:
[deploy/README.md](../../deploy/README.md#certificates).

Tried by: `inv_14_15_33_a_driver_in_a_process_of_its_own`, `inv_10_15_a_driver_that_starts_late`

## The agent cannot save

**By itself.** `caudalis_unsaved` is 1 and `caudalis_ready` is 0. The agent refuses every command, because
it could forget after a restart what it had done. Signs keep what they show.

**Do.** Do not restart it: what it knows and the disk does not would be lost. If the disk is full, make
room, and the agent saves within seconds. If it is broken, note what `signs` says, and then
[replace the field processor](#replace-a-field-processor).

Tried by: `refuses_to_act_when_it_cannot_save`, `inv_16_expiry_is_saved_as_soon_as_the_disk_works`

## The agent does not start: its state is damaged

The journal says "`/var/lib/caudalis-fp-agent/state` is damaged" or, more rarely, "saved state is corrupt".

**By itself.** systemd tries it again every second. The signs keep what their controllers hold. Nothing
from the centre reaches them.

**Do.** It does not go on by itself because it cannot know what it has forgotten.

1. **Tell everybody who works at this cabinet.** What they have set there with `maintain` is in the file too,
   and is lost with it.
2. Keep the file: `sudo mv /var/lib/caudalis-fp-agent/state /var/lib/caudalis-fp-agent/state.corrupt`.
3. The agent starts within a second, with nothing. **Every sign now goes blank**, lanes that a crew
   had closed as well, and shows its default as soon as the site in control sees that nothing is missing. That
   site knows nothing of what a crew has set. So do it when the defaults are safe, or take the signs that matter
   over with `maintain` right after it.
4. Operators get `sign_lost` for plans and `override_differs` for overrides of these signs. They ask for
   new proposals and set the overrides again. Algorithms set their signs by themselves.

What is lost with the file besides: the highest epoch that this cabinet has seen. A command from an
earlier holder would be taken if it were still on its way, but commands expire within seconds.

Tried by: `inv_13_19_an_alarm_when_a_cabinet_has_dropped_its_part_of_a_plan`. Nobody has tried the
damaged file itself.

## Replace a field processor

1. If the old one still runs, note what `signs` says, and copy `/var/lib/caudalis-fp-agent/state` after
   stopping the agent. With that file on the new machine, nothing on the road changes. There it must belong
   to the user `caudalis`.
2. The new one gets the same `fp-agent.conf`, driver settings and certificates. **The old one must never
   be connected again:** two agents with one name would both be right.
3. Write `users.conf` for the bus of the cabinet, which does not start without it:
   [deploy/README.md](../../deploy/README.md#certificates).
4. Start `caudalis-cabinet-nats`, the drivers, and then `caudalis-fp-agent`. Without the old file, go on as in
   [the section above](#the-agent-does-not-start-its-state-is-damaged) from step 3.

Tried by: nobody has tried this. That an agent goes on from its file is tried by
`inv_15_restart_changes_no_display_and_keeps_the_fence`.
