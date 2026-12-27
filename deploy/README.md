# Deployment

| Directory | What it holds |
| --- | --- |
| `config/` | An example of every configuration file, with an explanation of each line. They go to `/etc/caudalis`, except `database/`. |
| `systemd/` | Units of our own programs, their users and their directories. |
| `containers/` | Quadlet files for etcd, NATS and plugins, and the rule that images need a signature. |
| `lab/` | Two sites, a witness and two cabinets in Docker, for development only (ADR 0009). |

## What runs where

| Machine | Units | Configuration |
| --- | --- | --- |
| Site node | `caudalis-etcd`, `caudalis-nats`, `caudalis-node`, `caudalis-bus-users.path` | `etcd.env`, `nats.conf`, `node.conf`, `road.conf`, `operators.conf` |
| Witness | `caudalis-etcd` | `etcd.env` |
| One machine at each site, for cameras | `caudalis-plugin-cascade` | `plugin-cascade.env`, `cascade.conf` |
| Database | any Postgres 17 with TimescaleDB, one writable server and replicas | `database/` |
| Administrator's | none, the program `caudalis` | `cli.conf` |
| Probe, one at each site | `caudalis-probe` | `probe.conf` |
| Field processor | `caudalis-cabinet-nats`, one unit for each driver, `caudalis-fp-agent`, `caudalis-fp-manager` | `cabinet-nats.conf`, `fp-agent.conf`, `fp-manager.conf`, `driver-sample.env`; for signs with the RTA protocol `driver-rta.env` and `rta-sign.conf`, for signs with NTCIP `driver-ntcip.env` and `ntcip-dms.conf`, for road loops `driver-loops.env` and `road-loops.conf`. Only root may read the `.conf` files of the two sign drivers |

Programs go to `/usr/bin`, units to `/etc/systemd/system`, Quadlet files to
`/etc/containers/systemd`, `caudalis.sysusers` to `/etc/sysusers.d/caudalis.conf`,
`caudalis.tmpfiles` to `/etc/tmpfiles.d/caudalis.conf`,
`polkit/50-caudalis-manager.rules` to `/etc/polkit-1/rules.d` of a field processor, `policy.json` to
`/etc/containers/policy.json`, and `registries.yaml` to
`/etc/containers/registries.d/caudalis.yaml`.

`scripts/test-units.sh` checks all of them, and is a part of `just check`.

Not here yet: the appliance image, which has no milestone; replication and failover of the database,
which nobody has chosen (spec 011, A3).

## Certificates

Nothing starts without them (spec 010). Each identity is a directory in `/etc/caudalis/tls` with
`ca.pem` (all authorities that it trusts), `certificate.pem` and `key.pem`. Only the user who
runs the program may read it.

| Directory | Where | DNS name in the certificate |
| --- | --- | --- |
| `node` | site node | `node-a1`, with the ID of the node |
| `api` | site node | what consoles call it |
| `bus` | site node | what nodes and field processors call it, and `127.0.0.1` |
| `etcd` | site node, witness | what members and nodes call it, and `127.0.0.1` |
| `etcd-client` | site node | anything |
| `admin` | administrator's machine | `admin`, for the database |
| the database's | database | what nodes and the administrator call it |
| `field` | field processor | `field-fp1`, with its ID |
| `agent` | field processor | `agent` |
| `manager` | field processor | `manager-fp1`, with its ID |
| `bus` | field processor | `127.0.0.1` |
| `driver-sample` | field processor | `driver-` and the name of the driver |
| anywhere else | integrations | `plugin-` and the name of the integration |

There are three kinds of authorities: those for nodes, field processors, integrations and the
API, one for each site; those for etcd, one for each site and the witness; and one for each
cabinet. The names in a cabinet are the same everywhere, so with a common authority a key that
is stolen from one would open all. `scripts/dev-ca.sh` makes all of them for development, and `lab/prepare` shows how.

`bus` also has `users.conf`, who may do what there. On a site node, `caudalis-bus-users.path`
writes it again whenever the node takes another version of the road. For everything else, such as
an integration or a driver that comes or goes, do it by hand:

```sh
cd /etc/caudalis/tls/bus
caudalis-node bus-users /etc/caudalis/node.conf >users.new && mv users.new users.conf &&
  systemctl reload caudalis-nats
```

In a cabinet it is `caudalis-fp-agent bus-users /etc/caudalis/fp-agent.conf` and
`caudalis-cabinet-nats`.

A bus gives a certificate the rights of any user whose name is among its DNS names. So no
machine may be called `agent`, or have a name that begins with `node-`, `field-`, `manager-`, `plugin-` or
`driver-`, and no certificate may have two of these.

Every unit sets `SSL_CERT_FILE` to the authorities of its own program. The NATS client reads the
certificates of the operating system before each connection, although it does not use them, and
does not connect if one of them is broken.

## Signs that several field processors can drive

A sign controller on the network can go to another field processor when its own is off (ADR 0022). It takes about 90 s. The sign shows
meanwhile what it did. Signs that are wired to a cabinet cannot, and nothing is shared unless you say so. To begin:

1. Put this release on every site node, and write `users.conf` of their buses again as above.
2. Put it on the field processors. Write `users.conf` of their buses again too.
3. On each field processor that may take over a sign, add its `device` line, give it to a driver, configure that driver for its controller
   with the same passwords and the same address, and add the sign to `shared` in `fp-agent.conf`. Leave the firewall open from there to the controller.
4. Last, add it to `shared` at its own field processor. From then on it needs a right to drive the sign.

To end it, go the other way round: first take the sign out of the others, and at its own field processor last.

The page "Field processors" shows how full each is, and whether the others have room for its signs.

Do that for every sign on the network at every field processor, and each sign can be on any of them (ADR 0024). The others then need room for all
signs of the largest. An administrator moves signs on the page "Signs". A sign that its field processor cannot reach goes to another one
after 30 s, and signs with the same address of the controller go together. A driver has a thread for each controller, and `TasksMax` in its
unit allows for about 600.

## Detectors

Cameras and road loops only tell operators something. No sign changes because of them (`specs/045-detectors.md`). Neither has
ever been tried with a product: the names of nodes and the format of the lines are our own, until somebody has the documents of the makers.

- **Cameras:** add `plugin cascade` to `node.conf` of every node, write `users.conf` of their buses again, and give the integration a certificate
  with the name `plugin-cascade`. The camera server has to trust the certificate that the integration makes for it at its first start.
  The user in the container has to be allowed to write in `/var/lib/caudalis-cascade/pki`.
- **Road loops:** add a `station` line with a driver to `fp-agent.conf`, write `users.conf` of that cabinet again, and give the driver a certificate
  with the name `driver-loops`. The station has to be on the road, too.

## Managing field processors

`caudalis-fp-manager` tells the sites how each machine is, and restarts a service or the machine when an administrator asks for it
in the operator interface (ADR 0021). It has no right to do anything but what
[the polkit rule](polkit/50-caudalis-manager.rules) names, so a new service needs a line there and one in `fp-manager.conf`.

A driver is a feature: it is off where no sign needs it, and can be switched on beforehand. While it is off there is a file such as
`/var/lib/caudalis-fp-manager/rta.off`, and its unit does not start. To switch it on without the interface:

```sh
rm /var/lib/caudalis-fp-manager/rta.off && touch /var/lib/caudalis-fp-manager/rta.on && systemctl start caudalis-driver-rta
```

## Versions of the road

Until there is a database, or while it has assigned nothing, a node runs its `road.conf`. The
database is outside the control path: without it only this section stops working (ADR 0008).

1. For a new database, run `config/database/init.sql` as the user `postgres`, and use `pg_hba.conf`
   and `pg_ident.conf`. Then `caudalis config migrate`, and again before each new release.
2. `caudalis config add road.conf "what is new"` checks the file and gives it a number.
3. `caudalis config stage 7` gives version 7 to the site that is not in control.
4. `caudalis status` shows whether its nodes run it, and how they compare.
5. `caudalis handover b` gives control to site b. The new version now drives the road. If the nodes
   there have not compared long enough, it says so and changes nothing. A note names the corridors
   that nobody could compare, because they have changed.
6. `caudalis config finish` gives it to the other site.

To put speed signs together or apart, `caudalis config group VSS-193 VSS-194` or `caudalis config ungroup VSS-193` makes a new
version from the one in force. Go on with step 3.

`caudalis config revert` takes the last version away again, before or after step 6, but only one
step. A node that stops twice while it tries a version goes back by itself and raises an alarm. So
does one that cannot read it. If a staged version turns out to be wrong, stage a better one, or
revert. If it was not the version's fault, a node tries it again once it is assigned anew: `stage`
does that with the same number, also after step 6.

A sign that an operator or a plan has set can still be released after a version without it has
come, but not set again. The status lists such signs under `kept` until nobody holds them.

A device cannot move to another field processor in one step. Add a version without it, finish it,
and then add one that has it in the new place.

If control goes to the site where a version is staged before that site has taken it, because the
other site has failed for instance, it goes on with the version it had, and the status says so.
Hand over or revert.

If the database had to be restored from a backup, the nodes may know later assignments than it
does. They keep what they run and say so in the status. The numbers have to go on from there. The
file `versions/state` of each node has them at `known`: take the highest, 57 for example, and run

```sql
ALTER TABLE assignment ALTER COLUMN serial RESTART WITH 58;
```

as `postgres`. Then `add` the road that is to run once more, and `stage` and `finish` that.
If a node knows it and the database does not, it is in the folder `versions` of the node.

## Upgrades

`caudalis upgrade` says at any time what comes next, and why it has to wait. It changes nothing
itself. The order is always the same (ADR 0011):

1. Put the new release on the nodes of the site that is not in control, one after the other:
   install the package and restart `caudalis-node`. `caudalis config migrate` and `caudalis history
   migrate` come before, with the new `caudalis`.
2. Those nodes now work out everything beside the one in control. After 360 steps, an hour, the
   gate opens if there was never another result. If there was one, put the old release back and
   report it. Only if the new release is meant to act differently, an administrator may [override the
   gate](../docs/runbooks/handover.md#a-change-that-is-meant), once and with a reason.
3. `caudalis handover b`. It says how long that took.
4. Leave the other site as it is for seven days. `caudalis handover a` goes back at once, without
   asking the gate, as long as one node there is ready. So `caudalis config stage` refuses a new road
   until the upgrade is finished.
5. Put the new release on the other site.

The release that shows speeds over lanes (ADR 0018) needs one step before these: put it on every field processor first, and
only then on a site. An older field processor refuses a speed for a lane-use sign, and a plan is then partly applied.

`caudalis handover` is also for the change of the active site each month. Both sites run the same
then, so the gate is not asked. It does want an answer from every node there, because any of them may
take control. Take one that is off for good out of `cli.conf`. Never run more than two releases at
once.

## Availability

A probe at each site commands a sign once a second, as an operator would, and keeps count
(ADR 0001). It should not run on a machine with a node.

1. Give one message sign in `road.conf` the line `canary`, on a field processor of its own with the
   sample driver. A node of a release before this line refuses such a file, so upgrade every node
   first. Never put this sign on a road later, nor give its name to another one: it would go on
   showing "CANARY".
2. Give the probe a token with the role `probe` in `operators.conf`, and fill in `probe.conf`.
3. `sudo caudalis-probe report /etc/caudalis/probe.conf`, or `/availability` at port 8083, has every
   day and every interruption, with its reason and its length to the second.

A day with 100 % means that no probe failed. A whole day has 86,400 of them, and the rest was not
measured. If the link between the sites is cut, control stays where it is, and the probe at the
other site fails for as long as that lasts: nobody there can work. "through a" and "through b" tell
whether both ways to the road work: one is enough for an operator, but then nothing may fail.
Planned work counts too. If the canary itself fails, that counts as an interruption, and its reason
is "the canary did not carry it out".

## History

Each site has a database with what happened: operator events, an audit log, what every sign showed
and what the detectors counted. It is outside the control path. Without the lines `history` and
`audit-log` in `node.conf` a node records nothing.

1. Install TimescaleDB, set `shared_preload_libraries = 'timescaledb'` and
   `timescaledb.telemetry_level = off`, and run `config/database/history.sql` once at each site as
   the user `postgres`.
2. `caudalis history migrate` prepares both databases. Run it again before each new release.
3. `caudalis history events yesterday now` tells who did what. `caudalis history sign speed1
   "2026-05-01 07:00" "2026-05-01 09:00"` tells what a sign showed, and `station` what was measured.
   They ask both sites, take each entry once and say if a site is missing.

`GET /v1/status` has under `history` how it goes: what waits, what was lost, and the last problem.
After an outage of the database everything but old measurements and changes of signs is written
later. Measurements are deleted after 90 days, which is provisional: `caudalis history keep 30`
changes that at both sites. Nothing else is ever deleted, and there is no backup unless you make
one.

## At a cabinet

Somebody at the cabinet can see every sign and take one over, also when no site can be reached:

```sh
sudo caudalis-fp-agent signs /etc/caudalis/fp-agent.conf
sudo caudalis-fp-agent maintain /etc/caudalis/fp-agent.conf speed1 60
sudo caudalis-fp-agent maintain /etc/caudalis/fp-agent.conf speed1 release
```

The sign keeps that, whatever the centre says and through restarts, until it is released **there**.
Operators see that it is under local maintenance, and cannot end it. The agent logs who it was.

`just arm` builds the programs for the machine in the cabinet, ARM64, and runs their tests in an
emulator.

## Metrics

`GET /metrics` at the address of `health` is a page for Prometheus or anything that reads its
format: port 8081 at a node, 8082 at a field processor, 8083 at a probe. By default only the machine
itself can ask. For a collector on another one, set `health` to an address of the maintenance
network, and keep everybody else out with a firewall. Each number has its explanation on the page.
What is worth an alert, if it lasts for 30 seconds, because a program that has just started knows
nothing yet:

| Metric | Where | Alert |
| --- | --- | --- |
| `caudalis_healthy`, `caudalis_ready` | all | 0, or no page at all |
| `sum(caudalis_in_control)` over all nodes | node | not 1 |
| `caudalis_probes_total` with `failed` | probe | it grows by more than 5 in a minute, which is INV-26 |
| `caudalis_alarms_total` | node | it grows. Operators see the same alarms |
| `caudalis_commands_total` with `refused` or `unconfirmed` | node | it grows |
| `caudalis_command_seconds` | node | the 99th percentile is over 1 s |
| `caudalis_loop_gap_seconds` | node | its count grows faster than that of `le="0.5"`: the machine is too slow |
| `caudalis_signs` with `silent` or `faulty` | node | over 0 |
| `caudalis_bus_connected`, `caudalis_node_silent_seconds` | node | 0, or over 5 |
| `caudalis_lease_store_answers` | node | 0. The others go on, but one or two more losses leave nobody in control |
| `caudalis_log_behind_seconds` | node | over 5 |
| `caudalis_shadow_steps` with `mismatched` | node | over 0, and always before an upgrade |
| `caudalis_road_refused` | node | 1. An ordinary staged change is `caudalis_road_waits` |
| `caudalis_history_well`, `caudalis_history_lost_total` | node | 0 for an hour, or it grows |
| `caudalis_site_connected`, `caudalis_cut_off_seconds` | field processor | 0, or over 5 |
| `caudalis_driver_up` | field processor | 0 |
| `caudalis_unsaved` | field processor | 1: the disk fails, and every command is refused |
| `caudalis_signs` with `maintenance` | both | over 0 for longer than the work takes |
| `caudalis_certificate_expires_seconds` | node, field processor | less than 14 days after `time()` |

The certificates of NATS, etcd, the databases, drivers and integrations are not watched.

## Logs

Every program writes one line for each thing to its standard output, and systemd keeps it. A line
starts with the time, the level and the `program` that wrote it. A command has the same three
values, `device`, `epoch` and `sequence`, wherever it is mentioned, so this finds its whole way in
the logs of all machines:

```sh
grep --word-regexp "device=speed1" | grep --word-regexp "epoch=12" | grep --word-regexp "sequence=34"
```

| Program | Line | Says also |
| --- | --- | --- |
| `node-…` | `command asked for` | `operator`. Missing if an algorithm did it, or a sign that came back got its plan again |
| `node-…` | `command issued` | `plan`, `source` |
| `field-…` | `command applied` | `plan` |
| `node-…` | `command confirmed` | `ms` since it was issued, and `via`, the site through which it went |
| `node-…` | `command refused`, `command unconfirmed` | `reason` |

With `CAUDALIS_LOG=debug` the gateways tell their part too, and there is more about every probe. That
is several lines a second.

## Lab

- `just lab` builds the programs and starts everything. The operator APIs are then at
  `https://127.0.0.1:8101` (a1), 8102 (a2), 8103 (b1) and 8104 (b2). The token is `lab`, and
  the authorities are in `deploy/lab/run/api-a1/ca.pem`.
- `just lab-play kill a1` turns a machine off, and `just lab-play start a1` on again. There is
  also `cut` and `mend` for the links between sites, `signs`, and `cabinet fp1 signs` for what
  somebody at a cabinet can do.
- Its road is the South Eastern Freeway, from public data (`specs/030-sef-corridor.md`). Its lanes, message signs and
  cabinets are made up, and nothing in it reaches the real one. `fp1` has the signs away from Adelaide, `fp2` those on the
  descent. `data/sef/build.py` makes `road.conf`, `road-2.conf` and `fp1.conf` to `fp3.conf`, with the `.env` beside each.
- To add the inbound signs east of Crafers, which `fp3` drives:

  ```sh
  just lab-play admin config migrate
  just lab-play admin config add /lab/road-2.conf "the signs east of Crafers"
  just lab-play admin config stage 1
  just lab-play users
  docker compose -f deploy/lab/compose.yaml up --detach --wait fp3 nats-fp3 driver-fp3 agent-fp3
  ```

  Then hand over, and `just lab-play admin config finish`.
- `just lab-down` removes it.
- `just lab-test` starts one of its own beside it, plays outages and removes it.
