# Caudalis

Caudalis is a resilient traffic management platform: two independent sites, one holding a
control lease, driving roadside field processors.

## Read first

- `docs/architecture.md` for the design.
- `docs/adr/` for each decision and the alternatives that were rejected. Do not reintroduce
  a rejected alternative without a new ADR.
- `docs/invariants.md` for the rules every change must keep.
- The Handoff section of the spec you are working on, before anything else in it. It says
  what is done, what is next and what is failing.

## Current scope

- First delivery target: variable speed signs, lane-use signs and variable message signs,
  with operator-confirmed incident response plans.
- Field processor target: ARM64 Linux (`aarch64-unknown-linux-musl`).
- Lease store: etcd. Bus and field link: NATS. History store: TimescaleDB.
- All 12 ADRs are Accepted. Changing one needs a new ADR that supersedes it.

## Commands

Run `scripts/setup.sh` first if a tool is missing.

- `just check` runs format, clippy with warnings as errors, unit and property tests, and
  the fast simulation suite. It must pass before any task is done.
- `just sim` runs the full simulation and scenario suite.
- `just sim-replay <seed>` reruns a failed simulation from its seed.
- `just integration` runs the slow tier against real etcd and NATS. It needs Docker.
- `just lab` starts two sites, a witness and two cabinets in Docker. See `deploy/README.md`.
- `just lab-test` plays outages in a lab of its own.

## Workspace layout

- `crates/proto` protobuf contracts for the field protocol and the event log.
- `crates/lease` lease, epoch and self-fencing logic.
- `crates/fp-agent` field processor agent.
- `crates/gateway` field gateway.
- `crates/core` operator commands, plans, projections.
- `crates/control` control algorithms. Pure functions only.
- `crates/host` clocks, files and bus links that programs share.
- `crates/etcd` the lease store on etcd.
- `crates/node` runs the core and the gateway as a site node.
- `crates/integration` the slow test tier: real etcd and NATS in Docker.
- `crates/sim` simulated controllers, field processors, network and clock.
- `crates/plugin-sdk` for writing plugins, and the conformance check.
- `crates/api` the operator API and its client.
- `crates/noded` the program `caudalis-node`.
- `plugins/` drivers and integrations, each its own process.
- `deploy/` systemd units, Quadlet files, appliance image build.
- `specs/` one spec per feature.

## Conventions

- Rust stable. No `unsafe` without a comment explaining why and a human review.
- No `unwrap` or `expect` outside tests.
- All time comes from an injected clock. Never call the system clock directly.
- All network I/O goes through traits the simulator can replace.
- Every message type lives in `crates/proto`. No ad hoc JSON between services.
- Errors are typed per crate. Log with `tracing`, with device ID, epoch and plan ID as fields.
- Commit subjects start with the crate name, for example `lease: add self-fence deadline`.

## Hard rules

- Protobuf changes must be backward compatible with the previous release. Never renumber
  or reuse a field.
- Database migrations are expand then contract, in separate releases.
- New behaviour in the lease, fencing or command-handling code needs a simulation test
  that fails without it.
- A spec's acceptance criteria cite the invariant IDs it touches.

## Workflow

1. Work from a spec in `specs/`. If there isn't one, write it first.
2. Plan before editing anything that touches more than one crate.
3. Write the failing test, then the implementation.
4. Run `just check`.
5. If a decision changed, update its ADR in the same commit.

## Needs human sign-off

Stop and ask before:

- Changing anything in `docs/adr/` from Accepted, or `docs/invariants.md`.
- Changing an existing message in `crates/proto`.
- Changing `crates/lease` or the command acceptance logic in `crates/fp-agent`.
- Adding a dependency to `crates/lease`, `crates/control` or `crates/fp-agent`.
