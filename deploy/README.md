# Deployment

| Directory | What it holds |
| --- | --- |
| `config/` | An example of every configuration file, with an explanation of each line. They go to `/etc/caudalis`. |
| `systemd/` | Units of our own programs, their users and their directories. |
| `containers/` | Quadlet files for etcd, NATS and plugins, and the rule that images need a signature. |
| `lab/` | Two sites, a witness and two cabinets in Docker, for development only (ADR 0009). |

## What runs where

| Machine | Units | Configuration |
| --- | --- | --- |
| Site node | `caudalis-etcd`, `caudalis-nats`, `caudalis-node` | `etcd.env`, `nats.conf`, `node.conf`, `road.conf`, `operators.conf` |
| Witness | `caudalis-etcd` | `etcd.env` |
| Field processor | `caudalis-cabinet-nats`, one unit for each driver, `caudalis-fp-agent` | `cabinet-nats.conf`, `fp-agent.conf`, `driver-sample.env` |

Programs go to `/usr/bin`, units to `/etc/systemd/system`, Quadlet files to
`/etc/containers/systemd`, `caudalis.sysusers` to `/etc/sysusers.d/caudalis.conf`,
`caudalis.tmpfiles` to `/etc/tmpfiles.d/caudalis.conf`, `policy.json` to
`/etc/containers/policy.json`, and `registries.yaml` to
`/etc/containers/registries.d/caudalis.yaml`.

`scripts/test-units.sh` checks all of them, and is a part of `just check`.

Not here yet: metrics (M16); the appliance image, which has no milestone.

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
| `field` | field processor | `field-fp1`, with its ID |
| `agent` | field processor | `agent` |
| `bus` | field processor | `127.0.0.1` |
| `driver-sample` | field processor | `driver-` and the name of the driver |
| anywhere else | integrations | `plugin-` and the name of the integration |

There are three kinds of authorities: those for nodes, field processors, integrations and the
API, one for each site; those for etcd, one for each site and the witness; and one for each
cabinet. The names in a cabinet are the same everywhere, so with a common authority a key that
is stolen from one would open all. `scripts/dev-ca.sh` makes all of them for development, and `lab/prepare` shows how.

`bus` also has `users.conf`, who may do what there. Write it again and reload the bus whenever a
field processor, a driver or an integration comes or goes:

```sh
cd /etc/caudalis/tls/bus
caudalis-node bus-users /etc/caudalis/node.conf >users.new && mv users.new users.conf &&
  systemctl reload caudalis-nats
```

In a cabinet it is `caudalis-fp-agent bus-users /etc/caudalis/fp-agent.conf` and
`caudalis-cabinet-nats`.

A bus gives a certificate the rights of any user whose name is among its DNS names. So no
machine may be called `agent`, or have a name that begins with `node-`, `field-`, `plugin-` or
`driver-`, and no certificate may have two of these.

Every unit sets `SSL_CERT_FILE` to the authorities of its own program. The NATS client reads the
certificates of the operating system before each connection, although it does not use them, and
does not connect if one of them is broken.

## Lab

- `just lab` builds the programs and starts everything. The operator APIs are then at
  `https://127.0.0.1:8101` (a1), 8102 (a2), 8103 (b1) and 8104 (b2). The token is `lab`, and
  the authorities are in `deploy/lab/run/api-a1/ca.pem`.
- `just lab-play kill a1` turns a machine off, and `just lab-play start a1` on again. There is
  also `cut` and `mend` for the links between sites, and `signs`.
- `just lab-down` removes it.
- `just lab-test` starts one of its own beside it, plays outages and removes it.
