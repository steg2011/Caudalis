# Spec 017: Runbooks

- Branch: `m17/runbooks`
- Status: Done
- ADRs relied on: 0002, 0003, 0006, 0007, 0008, 0011

## Goal

Whoever is called at night finds in `docs/runbooks/` what an alarm means, what the system does by
itself, and what to do, in the order in which to do it. The runbooks say what the code does, not what
the design hopes for, and tests keep the two together.

## Out of scope

- Who is called and when, and how an operator talks to the police. That is up to the agency.
- Machines, networks and operating systems, and how to install etcd, NATS or Postgres.
- `deploy/README.md` stays the place for installation, versions, upgrades and metrics. The runbooks
  refer to it and do not repeat it.

## Assumptions

- A1. A runbook has four parts: what one sees, what happens without anybody, what to do, and how to
  tell that it worked.
- A2. Each procedure names the test that plays it. If there is none, it says so, because a procedure
  that nobody has tried is a guess. Nothing here has been tried on real machines with systemd.
- A3. Where a runbook has to go around the normal protection, it says what is lost by that, and that
  two people should do it.
- A4. The alarms are ordered by kind, as operators see it, and a test compares the list with the code.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-04 | The lease store must never forget the epoch. One runbook sets it by hand after a total loss. |
| INV-14, INV-19 | Every kind of alarm is explained. |
| INV-15 | Which files of a field processor may never be deleted without thought, and what the signs do then. |
| INV-26, INV-28 | What to expect after a failure and at a handover. |

## Acceptance criteria

- [x] AC1 (INV-14, INV-19): Every kind of alarm has a section, and no section is about one that does not
  exist.
- [x] AC2: Every command, metric, link and test that a runbook names exists.
- [x] AC3 (INV-26, INV-28): There is a runbook for the loss of each part: a node, a site, both sites, the
  lease store, a bus, a field processor, a sign, a database, a certificate.
- [x] AC4 (INV-04): After a total loss of the lease store the epoch goes on above the last one, by the
  commands in the runbook, on a real etcd.

## Plan

1. The runbooks and the test that compares them with the code (AC1 to AC3).
2. The test that carries out the lease store's runbook (AC4).

## Handoff

- **Open** as pull request 18, on 17.
- **Done:** both steps, and what the review by a fresh agent found in the procedures: adding members back
  after `ETCD_FORCE_NEW_CLUSTER`, a diagnosis that works without a quorum, the loss of both sites, a change
  of authority that would have stopped the lease store, and "Tried by" lines that claimed too much.
- **Next:** play the procedures that say "nobody has tried this" on a test installation, first "Three
  members are lost for good" and "Change an authority".
- **Failing:** nothing.
- **Blocked:** the merge, until GitHub Actions runs.
- **Known limits of the test** (`crates/cli/tests/runbooks.rs`): it compares names, not arguments, times or
  quoted messages, and does not look at the options of `etcdctl`, `podman` and `systemctl`. AC3 was checked by
  reading. AC4 covers setting the key, not the restarts around it.
- **Left from the review:** nothing of ours tells that a member of the lease store is missing while there is
  still a quorum; `kept` is only in the JSON of `/v1/status`.
