# Nobody is in control

**By itself.** Signs keep what they show. Field processors still hear the sites, so nothing runs out, and
what operators and algorithms have set stays. But nobody can change anything from the centre. Every
node keeps trying, and one takes over within seconds once the reason is gone.

People at the cabinets can still set signs: [deploy/README.md](../../deploy/README.md#at-a-cabinet).
Decide first whether that is needed.

## Find the reason

1. `caudalis status`. If a node is ready but not in control, the lease store has no quorum, or belongs to
   somebody else ([wrong_installation](alarms.md#wrong_installation)). If no node is ready, start with
   [the nodes](nodes.md#a-node-is-gone).
2. At any member of the lease store, with `--cacert`, `--cert` and `--key` from `/tls`:

   ```sh
   podman exec caudalis-etcd etcdctl endpoint status --cluster --write-out table
   ```

3. Three members answer and one of them is the leader? Then look at the nodes: their certificate for etcd
   (`etcd-tls`) or their clocks.
4. Fewer than three? Bring members back until there are three. **That is always the first choice**, and
   needs nothing but the machines with their disks. Go on only if that cannot be done.

Tried by: `without_a_quorum_nobody_is_in_control`

## Three members are lost for good

One that is left has everything, but may not decide alone. This makes it do so. Whoever does this while
some of the others still run elsewhere makes two lease stores, and **two nodes in control**. So two
people do it, and first make sure that the lost machines are off.

Leave `caudalis-node` running everywhere. Without any node the signs begin to fall back to their
defaults after 20 seconds.

1. Stop `caudalis-etcd` on all members that are left. Copy `/var/lib/caudalis-etcd` of each.
2. On one of them add `ETCD_FORCE_NEW_CLUSTER=true` to `etcd.env`, and
   `ETCD_LISTEN_CLIENT_URLS=https://127.0.0.1:2379` in place of the line that is there, so that no node
   finds it yet. Start `caudalis-etcd`.
3. [Check the epoch](#check-the-epoch). The last change may have been only on the members that are lost.
4. Put both lines back as they were, and restart it. A node takes control, on a store without a spare.
5. Add the other members one after the other, each with an empty directory:
   [Replace a node](nodes.md#replace-a-node), from `member add` on.

Tried by: nobody has tried this.

## The lease store has lost its data

All five members are gone, or came back from a copy that is older than the last change of control. Then
the epoch starts too low. Field processors refuse every command with "epoch … is below …", and they
are right: they cannot tell the new holder from an old one.

Leave `caudalis-node` running everywhere, as above.

1. Set `ETCD_LISTEN_CLIENT_URLS=https://127.0.0.1:2379` in `etcd.env` of every member and restart them, so
   that no node finds them. If there is nothing left, start five new members with this line,
   `ETCD_INITIAL_CLUSTER_STATE=new` and empty directories.
2. [Check the epoch](#check-the-epoch), and set it.
3. Put the line back as it was, and restart one member after the other.

### Check the epoch

The highest epoch that was ever given out is the highest of these:

- `caudalis_epoch` at the field processors;
- the numbers in "event EPOCH.NUMBER" of `caudalis history events`;
- `epoch=` in the lines `lease acquired` in the journals of all nodes.

What the lease store thinks is in one key. `ring-road` is the `network` in `node.conf`:

```sh
etcdctl get caudalis/lease/ring-road/last --print-value-only | od -An -tu1
```

If the store has just been made there is nothing, and it has to be set. To be safe, set it 100 above the
highest that you have found, while **no** node reaches the lease store. The next holder takes the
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

With `podman exec` it needs `--interactive` before the name of the container. An epoch that is too high
does no harm. One that is too low does.

**It worked if** `caudalis status` says "in control in epoch 1235", and a command is carried out.

Tried by: `inv_04_the_epoch_goes_on_after_a_total_loss`
