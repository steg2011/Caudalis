# Caudalis

Caudalis is a resilient traffic management platform: two independent sites, one holding a
control lease, driving roadside field processors.

## Read first

- `docs/handover.md` for what is merged, open, provisional and next, and for what costs time in
  this environment.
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
- Lease store: etcd. Bus and field link: NATS. Versions of the road: Postgres. History:
  TimescaleDB.
- Everything has run in simulation and Docker only, never on real machines or signs.
- Operator UI: TypeScript, React and MapLibre (ADR 0016).
- Sign drivers: the RTA protocol and NTCIP 1203. Reference corridor: the South Eastern Freeway,
  only from datasets the South Australian Government publishes on Data SA and Location SA. A
  sign type with no published dataset is synthetic (ADR 0017). Never commit a specification
  document, or data from a source that is not public.
- Do not decide the open questions in `docs/architecture.md`. They have configurable, provisional
  defaults, listed in `docs/review-queue.md`.
- All 18 ADRs are Accepted. Changing one needs a new ADR that supersedes it. ADRs 0013 to 0016
  supersede parts of earlier ones and name the changes to `docs/invariants.md` that they require.

## Commands

Run `scripts/setup.sh` first if a tool is missing.

- `just check` runs format, clippy with warnings as errors, unit and property tests, and
  the fast simulation suite. It must pass before any task is done. Run `cargo fmt --all` first.
- `just sim [seeds]` runs the full simulation and scenario suite, 5,000 seeds by default.
- `just sim-replay <seed> [scenario]` reruns a failed simulation from its seed.
- `just integration` runs the slow tier against real etcd, NATS and Postgres. It needs Docker.
- `just integration-clean` removes what a killed run left behind.
- `just lab` starts two sites, a witness, cabinets and databases in Docker, `just lab-play` plays
  outages in it, and `just lab-down` removes it. See `deploy/README.md`.
- `just storm` has 5,000 field processors come back at once. It takes the whole machine, and Docker.
- `just lab-test` plays outages in a lab of its own.
- `just ui` checks, tests and builds the operator interface. It installs its own Node.js, once.
- `just demo` runs that interface on a simulated freeway and prints the link to open.
- `just arm` builds the programs of a cabinet for ARM64 and runs their tests in an emulator.

One test: `cargo nextest run -p caudalis-core <name>`. Tests that cover INV-NN have `inv_NN` in
their name.

## Workspace layout

- `crates/proto` protobuf contracts for the field protocol and the event log.
- `crates/lease` lease, epoch and self-fencing logic.
- `crates/fp-agent` field processor agent, the program `caudalis-fp-agent`.
- `crates/fp-manager` looks after a field processor as a machine, the program `caudalis-fp-manager`. The agent goes on without it.
- `crates/gateway` field gateway.
- `crates/core` operator commands, plans, projections.
- `crates/control` control algorithms. Pure functions only.
- `crates/host` clocks, files and bus links that programs share.
- `crates/etcd` the lease store on etcd.
- `crates/node` runs the core and the gateway as a site node.
- `crates/db` versions of the road, and history, in Postgres and TimescaleDB.
- `crates/integration` the slow test tier: real etcd, NATS and Postgres in Docker, and the lab.
- `crates/sim` simulated controllers, field processors, network and clock.
- `crates/plugin-sdk` for writing plugins, and the conformance check.
- `crates/api` the operator API and its client.
- `crates/noded` the program `caudalis-node`.
- `crates/cli` the administrator's program `caudalis`: status, handover, upgrade, road, history.
- `crates/demo` the program `caudalis-demo`: the simulator in real time, with the API and the interface.
- `ui` the operator interface, in TypeScript. It works out no plan itself.
- `crates/probe` the availability probe `caudalis-probe`.
- `crates/rta-controller` simulated signs that speak the RTA protocol. It shares no code with the driver.
- `crates/ntcip-controller` simulated signs that speak NTCIP 1203. It shares no code with the driver.
- `crates/camera-server` a simulated camera server that speaks OPC UA, for the integration `plugins/cascade`.
- `crates/loop-controller` a simulated unit for road loops. It shares no code with the driver.
- `plugins/sample-sign` a sample driver. Each driver and integration is its own process.
- `plugins/rta-sign` the driver for signs with the RTA protocol, the program `caudalis-rta-sign`.
- `plugins/ntcip-dms` the driver for signs with NTCIP 1203, the program `caudalis-ntcip-dms`.
- `plugins/cascade` reads incident detection cameras over OPC UA, the program `caudalis-cascade`.
- `plugins/road-loops` the driver for units of road loops, the program `caudalis-road-loops`.
- `deploy/` configuration, systemd units, Quadlet files and the lab in Docker.
- `docs/runbooks/` what to do when something is wrong. A test compares the names in them with the code.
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
4. Run `just check`. If the change touches programs, `deploy/` or a real server, run
   `just integration` and `just lab-test` too.
5. If a decision changed, update its ADR in the same commit.
6. Update the spec's Handoff. When it is merged without a review by a person, add it to
   `docs/review-queue.md`.

## Needs human sign-off

Stop and ask before:

- Changing anything in `docs/adr/` from Accepted, or `docs/invariants.md`.
- Changing an existing message in `crates/proto`.
- Changing `crates/lease` or the command acceptance logic in `crates/fp-agent`.
- Adding a dependency to `crates/lease`, `crates/control` or `crates/fp-agent`.
