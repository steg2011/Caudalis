# Runbooks

What to do when something is wrong. They say what the programs do, and a test compares them with the
code: names of alarms, metrics, commands, files and tests. It does not check what they advise. How to install, change the road or upgrade is in
[deploy/README.md](../../deploy/README.md).

Each procedure ends with the test that plays it, or a part of it. "Nobody has tried this" means that it follows from
the code or from the documentation of the product, and should be tried on a quiet day before it is
needed. **Nothing has been tried on real machines with systemd yet**, only in Docker and in the
simulator.

## First

1. Look at the road, not at the programs. Signs keep what they show when programs, nodes or a whole
   site stop. No rush is needed for that.
2. `caudalis status` on the administrator's machine. It names every node, says which is in control,
   and lists what is wrong. If it does not work, ask a node itself:

   ```sh
   curl --cacert ca.pem --header "Authorization: Bearer $TOKEN" https://a1.example.net:8080/v1/status
   ```

3. Look for it here:

| What you see | Go to |
| --- | --- |
| An alarm in the operators' console | [Alarms](alarms.md), by its kind |
| A node gives no answer, or is not ready | [A node](nodes.md#a-node-is-gone) |
| A whole site gives no answer | [A site](nodes.md#a-site-is-gone) |
| Both sites give no answer | [Both sites](nobody-in-control.md#both-sites-are-gone) |
| "no node says that it is in control" | [Nobody is in control](nobody-in-control.md) |
| Commands take long, or are often not confirmed | [Slow or lost commands](signs.md#commands-are-slow-or-not-confirmed) |
| One sign is dark, wrong or does not obey | [A sign](signs.md#a-sign-does-not-obey) |
| All signs of a cabinet are silent | [A cabinet](signs.md#a-cabinet-is-silent) |
| `handover` refuses | [Handover](handover.md#it-is-refused) |
| A node runs the wrong version of the road | [The road](road.md) |
| The history is not written | [History](databases.md#the-history-is-not-written) |
| A certificate expires, or a key has been stolen | [Certificates](certificates.md) |

## Rules that hold everywhere

- Never delete the `state` of a field processor, the `events.log` of a node or the data of etcd to
  "start clean", unless a runbook says so. They are what keeps old commands off the road.
- Change one site at a time, and first the one that is **not** in control.
- Stopping `caudalis-node` on the node in control moves control within 5 seconds, to the other node
  of the same site if that is ready. `caudalis handover` moves it to the other site within 1 second.
  Take the second if you have the choice.
- Never stop the nodes of both sites at once. When a cabinet hears no node, its signs drop what algorithms
  have set after 20 seconds, and plans and overrides after 60.
- Before you repair something, save what it says: `journalctl --unit caudalis-node --since -1h`.
  [How to follow one command through all logs](../../deploy/README.md#logs).
