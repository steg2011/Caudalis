# Nodes and sites

## A node is gone

**By itself.** If it was in control, the other node of its site takes over within 5 seconds, or the
other site if that one is gone too. Signs keep what they show. Without this node the lease store has
four members of five, and needs three.

**Do.**

1. `caudalis status`. Is another node in control, and is the other site ready? Then there is no hurry.
2. On the machine: `systemctl status caudalis-node caudalis-nats caudalis-etcd`. systemd starts each of
   them again every second and never gives up, so a program that stops at once has a reason:
   `journalctl --unit caudalis-node --lines 50`.
3. The reason is most often a line in `node.conf`, a certificate, or a road that it cannot read.
4. "not ready" is something else: the program runs and is catching up, which takes seconds, or 10
   seconds if it hears no other node. Longer than a minute means that its disk or its bus is too slow:
   `caudalis_log_behind_seconds` and `caudalis_loop_gap_seconds` tell.

**It worked if** `caudalis status` says "ready to take over" for it.

Tried by: `inv_26_active_node_loss`, `inv_15_26_the_lab_plays_outages`, `inv_24_a_returning_node_catches_up_first`

## A site is gone

**By itself.** The other site takes over within 5 seconds. The three members of the lease store that are
left, of which one is the witness, are just enough. **If now one more machine is lost, or the witness,
nobody is in control any more.**

**Do.**

1. `caudalis status` at the site that is left. Is it in control?
2. Do nothing at the three machines that are left. No upgrade, no restart, no new road.
3. Is it only cut off? If the two sites cannot reach each other but both reach the witness, control stays
   where it was, and `caudalis status` may find nobody in control only because it cannot ask there. If a
   site is cut off from the other **and** from the witness, it gives up by itself, and the other one takes
   over. Mend the network. Nothing else has to be done.
4. When the site comes back, its nodes catch up and stay in the background. Control does not go back by
   itself. Events that only the lost site knew come back with it. Look for alarms of the kinds
   [not_acknowledged](alarms.md#not_acknowledged) and [override_differs](alarms.md#override_differs).

**It worked if** both nodes there are "ready to take over".

Tried by: `inv_26_active_site_loss`, `inv_26_active_site_isolated`, `inv_22_the_log_follows_the_road_after_a_site_is_lost`

## One member of the lease store is gone

The witness, or `caudalis-etcd` on a machine whose node goes on.

**By itself.** Four members are enough, so control goes on, and **operators see nothing: no alarm tells that a
spare is used up**. `caudalis_lease_store_answers` is 0 for this member at every node that cannot reach it. If it is 0
at one node only, that node is cut off from it. If nobody collects the metrics, check all five each day with
`endpoint status` as in [Nobody is in control](nobody-in-control.md#find-the-reason).

**Do.** Bring it back with its disk, or [replace it](#replace-a-node). Until then, stop no other machine.

**It worked if** `caudalis_lease_store_answers` is 1 for it at every node.

Tried by: `inv_27_losses_that_change_nothing`, `inv_19_the_metrics_tell_what_happens`

## The bus of a node has failed

**By itself.** The node notices within 2.5 seconds, raises `bus_lost`, and gives up control. Cabinets go
to the other bus of the site.

**Do.** `journalctl --unit caudalis-nats`. If it stops at once, `users.conf` or a certificate is wrong. Write
the first one again as in [deploy/README.md](../../deploy/README.md#certificates).

**It worked if** `caudalis_bus_connected` is 1 for this server at every node.

Tried by: `inv_26_active_node_bus_loss`

## The disk of a node fails

**By itself.** The node in control goes on, raises `log_disk_failed`, and tries again. The members of
etcd on a slow or broken disk lose their part in the quorum.

**Do.**

1. Is it full? `df /var/lib/caudalis-node`. Make room, and it goes on by itself.
2. If it is broken and the node is in control, move control to the other site first: `caudalis handover
   b`. That succeeds only if the nodes there have every event.
3. Then take the machine out and go on with [Replace a node](#replace-a-node).

Tried by: `a_full_disk_does_not_stop_the_operator`, `inv_24_a_node_that_cannot_save_does_not_take_over`, in
the simulator. Nobody has tried it with a broken disk.

## The event log is damaged

**By itself.** At its start the node cuts the log off at the damage, keeps the whole old file beside it
as `events.damaged-at-…`, and says so in the journal. Then it asks the other nodes for what is missing,
and takes no control before it has that.

**Do.** Nothing, if other nodes were running. Test the disk. Delete the old file once nobody wants to
look at it.

**Without any other node** the events after the damage are gone. Plans come back into the log from the
signs, without their history, and incidents do not. Operators have to enter those again.

Tried by: `inv_15_16_24_what_is_on_disk_survives`, `adr_0008_claims_whose_events_were_lost_are_recorded`

## Replace a node

The new machine takes the name, the addresses and the certificates of the old one. The old one must
never be turned on again in the same network.

1. The other nodes run, and control is at the other site.
2. Remove the old member of the lease store and add the new one, from a member that works:

   ```sh
   etcdctl member list
   etcdctl member remove 8e9e05c52164694d
   etcdctl member add a1 --peer-urls=https://a1.example.net:2380
   ```

   `podman exec caudalis-etcd etcdctl` needs `--cacert`, `--cert` and `--key` with the files in `/tls`.
   Do this for one member at a time, and only while all the others are well.
3. On the new machine set `ETCD_INITIAL_CLUSTER_STATE=existing` in `etcd.env`, with an empty
   `/var/lib/caudalis-etcd`, and start `caudalis-etcd`. This works while the other four run. If fewer do, take
   the list that `member add` prints. **The witness is done here**, as it has no bus and no node.
4. Write `users.conf` for the bus, which does not start without it, and enable `caudalis-bus-users.path`:
   [deploy/README.md](../../deploy/README.md#certificates).
5. Start `caudalis-nats` and `caudalis-node`. It gets the event log from the others and the road from the
   database, or from its `road.conf`.

**It worked if** `etcdctl endpoint status --cluster` lists five members, and `caudalis status` has the node
as "ready to take over" with the same road as the other one of its site.

Tried by: nobody has tried this. That a node without an event log gets it from the others is tried by
`inv_24_a_returning_node_is_ready_only_when_it_has_everything`.
