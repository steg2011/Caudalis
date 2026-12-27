# Alarms

Operators see alarms in their console. Each node shows only its own, and forgets them when it stops, so
those of a node in the background are seen only by whoever asks that node. A node that is not ready lets
no console in: look in its journal. `caudalis history events FROM UNTIL` lists old ones. The metric
`caudalis_alarms_total` counts them by kind. The headings below are the kinds.

## not_acknowledged

**What it means.** The signs that it names have not confirmed a plan, or that it was cleared, within
5 seconds (`plan-timeout`). After a change of control it can also mean that they do not show what the
event log says.

**By itself.** The rest of the plan stands. A command is sent once, so a sign that did not get it stays
without its part.

**Do.** Look at the signs that are named, by camera if you can. The plan is only complete with all of
them. Ask for a new proposal, which is worked out around signs that are silent or dark. If it was the
clearing of a plan that was not confirmed, the sign still shows its part: clear the same plan again. Then see
[A sign does not obey](signs.md#a-sign-does-not-obey).

## rejected

**What it means.** The controller of a sign refused its part of a plan, and the reason is in the
alarm. An arrow that conflicts with something in the cabinet, for example.

**By itself.** The sign shows what it showed before and takes no part in the plan. If it refused later,
because something else ended that had hidden the plan on it, the field processor asks it again
every second.

**Do.** Do not count on this sign. Ask for a new proposal if the plan makes no sense without it. If the
reason is not about traffic, somebody has to look at the controller.

## sign_lost

**What it means.** A sign had confirmed a plan and does not follow it any more: it is dark, silent, in
the hands of somebody at the cabinet, or its field processor has lost its memory.

**By itself.** Nothing. The plan is never worked out again behind the operator's back (ADR 0007).

**Do.** Ask for a new proposal and confirm it. It is worked out around that sign.

## skipped_sign_returned

**What it means.** A sign works again that a plan was worked out around. The plan does not say what it
should show.

**By itself.** The sign is blank, and stays so until a plan that uses it is confirmed or this plan is cleared
(ADR 0013).

**Do.** Ask for a new proposal and confirm it.

## event_set_aside

**What it means.** This node could not work in an entry of the event log, three times. It goes on
without it, so what it knows of a plan or an incident may be incomplete.

**By itself.** The entry stays in the log and goes to the other nodes. Every node of the same release
will set it aside too.

**Do.** This is a fault in the program. Keep the journal and the entry, which `caudalis history events`
lists by its number, and report it. Compare open plans and incidents with the road. If only the newer
of two releases does this, go back: [Handover](handover.md#back-after-an-upgrade).

## drift

**What it means.** Two nodes made different pictures of a corridor from the same events.

**By itself.** The node that is not in control takes the picture of the other one.

**Do.** This is a fault in the program or in a memory chip. Report it with the journals of both nodes. If
it is always the same node, take it out and test its memory.

## shadow_mismatch

**What it means.** From the same measurements, this node worked out other speed limits than the node in
control. That is expected only while two releases or two versions of the road run.

**By itself.** The gate stays shut: a handover to that release or road is refused.

**Do.** Go no further with the upgrade. [Handover](handover.md#it-is-refused) has the rest, also for a
release that [is meant to act differently](handover.md#a-change-that-is-meant). If both run
the same release and road, report it like [drift](#drift).

## bus_lost

**What it means.** Nothing reaches this node, not even what it sends itself. Its NATS server has failed.

**By itself.** If it was in control it gives that up, and another node takes over. systemd starts the
server again.

**Do.** See [The bus of a node](nodes.md#the-bus-of-a-node-has-failed).

## wrong_installation

**What it means.** The lease store belongs to another installation: a lab and not production, or a
network of another name.

**By itself.** This node never takes control.

**Do.** Compare `network`, `installation` and `etcd` in its `node.conf` with those of the other nodes. Never
change what the lease store says: whoever does that can put two nodes in control of the same signs.

## road_refused

**What it means.** This node does not run the version of the road that it was assigned. The alarm says
why.

**By itself.** It goes on with the last version that worked.

**Do.** See [A version is refused](road.md#a-version-is-refused). Two texts are about something else.
"the database knows only an older assignment than this node" comes after a restore of the database:
[The database is gone](databases.md#the-database-with-the-versions-of-the-road-is-gone). "nobody knows which site is in control" comes when etcd does not
answer: [Nobody is in control](nobody-in-control.md).

## log_disk_failed

**What it means.** This node cannot save events. If it stops now, those that no other node has are
lost.

**By itself.** The node in control goes on, because the road matters more. A node that cannot save does
not take control.

**Do.** See [The disk of a node](nodes.md#the-disk-of-a-node-fails). Do not restart it before another node
has the events.

## override_refused

**What it means.** The controller of a sign refused what an operator asked for.

**By itself.** The sign shows what it showed before.

**Do.** Tell the operator, who may think that it worked. See
[A sign does not obey](signs.md#a-sign-does-not-obey).

## override_differs

**What it means.** The event log said that an operator had set a sign, and the sign holds something else,
or the other way round. It happens after the loss of a site or of the memory of a field processor.

**By itself.** The log now says what the sign holds. The sign is not changed.

**Do.** Ask the operator what the sign should show, and set or release it.

## handover_failed

**What it means.** Control did not go to the other site as somebody had asked.

**By itself.** It stays where it is. If the lease was lost meanwhile, any node may have taken it.

**Do.** `caudalis status`, and then [Handover](handover.md#it-is-called-off).

## epoch_refused

**What it means.** A cabinet refuses what this node commands, because it has seen a higher epoch. The lease
store has lost its data, and no node knows how high the epoch was. Or this one cabinet does not tell the truth.

**By itself.** The node keeps control, but its commands to such cabinets do nothing. The signs keep what they
show until their plans are given up. It is told once in a tenure, with the first device that refused.

**Do.** Compare `caudalis_epoch` at the cabinets with the epoch that `caudalis status` names. If it is higher at
many, [set the epoch](nobody-in-control.md#check-the-epoch). If at one alone, treat that cabinet as if it had
been broken into.

## warnings_overridden

**What it means.** An operator confirmed a plan although the road does not have all the signs that it calls for. The
alarm says who, why, and what is missing.

**By itself.** The plan is in force as it was proposed. Nothing makes up for the missing signs.

**Do.** Read what is missing. Where traffic meets a large drop of the limit, or a lane is closed without a sign, somebody
on the road has to warn it.

## plan_replaced

**What it means.** An operator changed a plan that was in force. Every sign has confirmed the changed plan, and the plan
before has been taken off the road. This is no fault.

**By itself.** Signs that only the plan before used go back to what they show without it.

**Do.** Nothing.

## change_incomplete

**What it means.** An operator changed a plan that was in force, and some sign did not confirm the changed plan in time, or this
node lost control before all had.

**By itself.** Both plans stay in force. Each sign shows the stricter of the two, so a limit that was to be raised is still
low, and a lane that was to be opened is still closed.

**Do.** The alarm names the plan before. Look at the signs that did not confirm
([not_acknowledged](#not_acknowledged)). Then end the plan before by hand, or change the plan again.

## field_ordered

**What it means.** An administrator had a field processor restart a service or the whole machine, or switch a feature on or off
(spec 041). The detail says who, which one and what. This is no fault.

**By itself.** The signs keep what they show. While the agent or the machine starts, nobody can change them, and the field processor is
shown as not heard after 12 s. It comes back by itself: the agent within seconds, a machine within a minute or two.

**Do.** Nothing, if you know why. The page "Field processors" says under "Last orders" what came of it. If a machine is not back after five
minutes, somebody has to go there: [signs.md](signs.md).

## devices_moved

**What it means.** Signs that are on the network, and not wired to a cabinet, are driven by another field processor now (ADR 0022). The
detail says by which. Mostly their own field processor is off or cannot be reached. The alarm comes again when they are back.

**By itself.** The signs show what they showed before, and take commands again. They go home when their own field processor has been there for
five minutes and no plan or operator has anything on them.

**Do.** Find out what is wrong with the field processor that they belong to: the page "Field processors" shows it. Its wired signs do not
move, so look at those first: [signs.md](signs.md).

## no_holder

**What it means.** The field processor of these signs is gone, and no other can take them: the others are full, are off, or do not have the
signs in their configuration. A sign with somebody at its cabinet does not move either.

**By itself.** The signs keep what they show, as far as their controllers do. Nobody can change them. As soon as a field processor has room,
or their own is back, they are driven again.

**Do.** Bring a field processor back: [signs.md](signs.md). If this happens although only one is off, the others have too little
room: the page "Field processors" says how full each is. Warn drivers in another way as long as the signs are wrong.
