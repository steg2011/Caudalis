# Databases

Both are outside the control path. Nothing on the road depends on them, so they can wait until the
morning.

## The database with the versions of the road is gone

**By itself.** The nodes go on with the version that they have, also after a restart: each keeps a copy.
`caudalis config` does not work.

**Do.** Bring it back, or restore it from its backup. After a restore, read what
[deploy/README.md](../../deploy/README.md#versions-of-the-road) says about the numbers **before** anybody
stages a version: the nodes may know later ones than the database does.

Tried by: `versions_and_who_runs_them`. Nobody has tried a restore from a backup.

## The history is not written

**By itself.** `caudalis_history_well` is 0 and `caudalis status` has the last problem. The audit log waits in a
file of up to 16 MiB at the node, and operator events are in its event log. Both are written later, but
once that file is full, further lines of the audit log are lost.
What signs showed and what detectors measured waits in memory only. It is lost if the node stops, and
the oldest goes first if there is too much. `caudalis_history_lost_total` counts what is missing.

**Do.**

- "does not exist": `caudalis history migrate` was forgotten.
- "does not answer", or an address: the database or the way to it. The nodes find it by themselves later.
- A certificate: [Certificates](certificates.md). The name in it has to be the one in `node.conf`.
- The disk is full: `caudalis history keep 30` deletes measurements after 30 days instead of 90, and nothing
  else. That frees nothing at once, because the database deletes them later in the background, and it may
  fail on a disk that is quite full. So make room outside the database first.

**It worked if** `caudalis_history_well` is 1 and `caudalis_history_waiting` goes back to 0.

Tried by: `inv_18_26_the_history_tells_what_happened`

## The history of one site is lost

The other site has the same operator events and most of the rest, and `caudalis history` reads both. Prepare a
new database as in [deploy/README.md](../../deploy/README.md#history). The nodes write into it what they
still have: all operator events, and everything else from now on. There is no program that copies the
rest over.

Tried by: nobody has tried this.
