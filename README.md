# Caudalis

A resilient traffic management platform for managed motorways and field ITS devices.

Two independent sites, one holding a control lease, drive roadside field processors. The
target is 99.999% availability for the monitor-and-control path, with no single failure
interrupting control for more than 5 seconds.

## Status

In development, in simulation only. Progress is in the Handoff section of each file in
`specs/`.

## Where to start

- `docs/architecture.md`: the design.
- `docs/adr/`: the 12 accepted decisions and the alternatives that were rejected.
- `docs/invariants.md`: the 32 rules every change must keep.
- `scripts/setup.sh` then `just check`: install the tools and run every check.
- `just demo`: try the operator interface on the simulated motorways of Adelaide, in a browser.
- `CLAUDE.md`: conventions and workflow for building with Claude Code.
