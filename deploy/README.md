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

Not here yet: TLS between machines (M10), so nothing of this belongs on a network that others
can reach; metrics (M16); the appliance image, which has no milestone.

## Lab

- `just lab` builds the programs and starts everything. The operator APIs are then at
  `http://127.0.0.1:8101` (a1), 8102 (a2), 8103 (b1) and 8104 (b2). The token is `lab`.
- `just lab-play kill a1` turns a machine off, and `just lab-play start a1` on again. There is
  also `cut` and `mend` for the links between sites, and `signs`.
- `just lab-down` removes it.
- `just lab-test` starts one of its own beside it, plays outages and removes it.
