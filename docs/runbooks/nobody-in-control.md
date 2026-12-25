# Nobody is in control

First make sure that it is so. An administrator who is cut off from one site sees only the nodes of the
other, and control may be where they cannot look. Ask somebody at the other site, or ask the lease store
as below: "holder" is there if somebody is in control.

**By itself.** Signs keep what they show. As long as nodes run and field processors hear them, nothing
runs out, and what operators and algorithms have set stays. **If no node runs at all, go to
[Both sites are gone](#both-sites-are-gone).** But nobody can change anything from the centre. Every
node keeps trying, and one takes over within seconds once the reason is gone.

People at the cabinets can still set signs: [deploy/README.md](../../deploy/README.md#at-a-cabinet).
Decide first whether that is needed.

## Find the reason

1. `caudalis status`. If a node is ready but not in control, the lease store has no quorum, or belongs to
   somebody else ([wrong_installation](alarms.md#wrong_installation)). If no node is ready, start with
   [the nodes](nodes.md#a-node-is-gone).
2. At any member of the lease store that runs. Name all five, because without a quorum `--cluster`
   cannot find them:

   ```sh
   sudo podman exec caudalis-etcd etcdctl --cacert /tls/ca.pem --cert /tls/certificate.pem \
     --key /tls/key.pem --write-out table endpoint status --endpoints \
     https://a1.example.net:2379,https://a2.example.net:2379,https://b1.example.net:2379,https://b2.example.net:2379,https://w.example.net:2379
   ```

   With the same options, `get caudalis/lease/ring-road/holder` in place of `endpoint status …` tells
   whether somebody holds the lease. `ring-road` is the `network` in `node.conf`.

3. Three members answer and one of them is the leader? Then look at the nodes: their certificate for etcd
   (`etcd-tls`) or their clocks.
4. Fewer than three? Bring members back until there are three. **That is always the first choice**, and
   needs nothing but the machines with their disks. Go on only if that cannot be done.

Tried by: nobody has tried these steps. That nobody is in control without a quorum is tried in the
simulator by `without_a_quorum_nobody_is_in_control`.

## Both sites are gone

**By itself.** Cabinets hear nobody. After 20 seconds their signs drop what algorithms have set, and after
60 seconds (`claim-hold`) **everything else from the centre: plans, closed lanes and what operators have
set**. Then they are blank, which is on purpose: nobody knows what they should show (ADR 0013). Only what
somebody sets at the cabinet stays. When a node is in control again, signs that are part of no plan show their
defaults within 15 seconds.

**Do.**

1. Send people to the cabinets whose signs protect somebody, and let them hold those signs:
   [deploy/README.md](../../deploy/README.md#at-a-cabinet). They do not depend on the centre.
2. Bring back three members of the lease store, and any one node. The witness counts as a member. One
   node alone takes control about 10 seconds after its start, because it waits for others first.
3. Operators look at every plan and override. What the signs dropped has to be proposed and set again.
4. Bring the rest back. Then the people at the cabinets give the signs back with `release`.

Tried by: nobody has tried these steps. What signs do alone is tried by
`inv_16_loss_of_both_sites`.

## Three members are lost for good

One that is left has everything, but may not decide alone. This makes it do so. Whoever does this while
some of the others still run elsewhere makes two lease stores, and **two nodes in control**. So two
people do it, and first make sure that the lost machines are off.

Leave `caudalis-node` running everywhere. Without any node the signs drop what algorithms have set after
20 seconds, and plans and overrides after 60.

1. Compare the members that are left with `endpoint status` as above: take the one with the higher RAFT
   TERM, and if that is the same, with the higher RAFT INDEX. The other may lack the last change. Then stop
   `caudalis-etcd` on all of them, and copy `/var/lib/caudalis-etcd` of each.
2. On the one that you have chosen, add `ETCD_FORCE_NEW_CLUSTER=true` to `etcd.env`, and
   `ETCD_LISTEN_CLIENT_URLS=https://127.0.0.1:2379` in place of the line that is there, so that no node
   finds it yet. Start `caudalis-etcd`.
3. [Check the epoch](#check-the-epoch). The last change may have been only on the members that are lost.
4. Put both lines back as they were, and restart it. A node takes control, on a store without a spare.
5. Add the other members one after the other, the second survivor too. **With the second member the store
   needs both, so nobody is in control from `member add` until that member runs.** So prepare the machine
   first: certificates in place, `/var/lib/caudalis-etcd` empty, `caudalis-etcd` stopped. Then:
   - `etcdctl member add NAME --peer-urls=https://NAME.example.net:2380` at a member that works. It prints
     `ETCD_INITIAL_CLUSTER` and `ETCD_INITIAL_CLUSTER_STATE`.
   - Put exactly these two lines into `etcd.env` of the new member. **The list of all five does not work
     here:** a member is refused unless its list has as many members as the store has at that moment.
   - Start it, and wait until `endpoint status` shows it with the same RAFT INDEX as the others.
6. When all five run, put the full list back into every `etcd.env`.

Tried by: nobody has tried this.

## The lease store has lost its data

All five members are gone, or came back from a copy that is older than the last change of control. Then
the store has forgotten the epoch. A node that asks for the lease names the highest one that it knows, by
its event log and what it has held since its start, and gets one above that. So as a rule control goes
on by itself as soon as there is a store. **It does not** if no node with its event log is left, or if the
last holders wrote no event at all. Then field processors refuse every command with "epoch … is below …",
and [epoch_refused](alarms.md#epoch_refused) is raised. They are right: they cannot tell the new
holder from an old one. To be safe, set the epoch in any case.

Leave `caudalis-node` running everywhere, as above.

1. Set `ETCD_LISTEN_CLIENT_URLS=https://127.0.0.1:2379` in `etcd.env` of every member and restart them, so
   that no node finds them. They still find each other. If there is nothing left, start five new members with this line,
   `ETCD_INITIAL_CLUSTER_STATE=new` and empty directories.
2. [Check the epoch](#check-the-epoch), and set it.
3. Put the line back as it was, and restart one member after the other.

### Check the epoch

The highest epoch that was ever given out is the highest of these:

- `caudalis_epoch` at the field processors;
- the numbers in "event EPOCH.NUMBER" of `caudalis history events FROM UNTIL`;
- `epoch=` in the lines `lease acquired` in the journals of all nodes.

What the lease store thinks is in one key. `ring-road` is the `network` in `node.conf`:

```sh
etcdctl get caudalis/lease/ring-road/last --print-value-only | od -An -tu1
```

If the store has just been made there is nothing. If there is something, it begins with 8, and the epoch
is in the numbers after it, up to and with the first that is below 128: the first of them, less 128 if it
is more, then 128 times the next, less 128 in the same way, and so on. `8 210 9` is 82 + 128 × 9 = 1234.

There is no need to compare. **Set it 100 above the highest of the three above in any case**, while **no**
node reaches the lease store. The next holder takes the
number after it. The value is a protobuf message with the epoch as its first field:

```sh
epoch=1234
n=$epoch bytes='\010'
while [ "$n" -ge 128 ]; do
  bytes=$bytes$(printf '\\%03o' $((n % 128 + 128)))
  n=$((n / 128))
done
printf "$bytes$(printf '\\%03o' "$n")" | etcdctl put caudalis/lease/ring-road/last
```

An integration has an epoch of its own, in `caudalis/lease/plugin-NAME/last`. If what it talks to compares
epochs, set that in the same way.

With `podman exec` it needs `--interactive` before the name of the container. An epoch that is too high
does no harm. One that is too low does.

**It worked if** `caudalis status` says "in control in epoch 1235", and a command is carried out.

Tried by: `inv_04_the_epoch_goes_on_after_a_total_loss`, which sets the key in a new store by these two
commands. Nobody has tried the rest: the restarts, and a real cabinet afterwards.
