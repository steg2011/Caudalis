# ADR 0019: The motorways of Adelaide beside the South Eastern Freeway

- Status: Proposed
- Date: 2026-12-26
- Extends: ADR 0017, the roads that are modelled from public data

## Context

ADR 0017 makes the South Eastern Freeway the reference corridor. The owner has asked for the other motorways of Adelaide and
their devices as well: the Northern Expressway, the Northern Connector, the South Road Superway, the Southern Expressway "etc.".

## Decision

- `data/adelaide/` holds a second road, made of the South Eastern Freeway as it is in `data/sef/` and of the other motorways. The
  demonstration uses it.
- The South Eastern Freeway stays the reference corridor of ADR 0017: for the lab, its golden plan files and the random runs.
- Every rule of ADR 0017 about sources holds for the new part: only what the South Australian Government publishes, its
  licence and date in a notice, only the part that is needed, and `SYNTH-` in the name of whatever is made up.
- Roads that are no motorways are in it where dataset 2594 has signs on them in greater Adelaide.

## Consequences

- ADR 0017 is not changed, and nothing in it is superseded.
- No dataset gives the lanes at a place. Spec 038 lists where each number comes from, and most are provisional.

## Alternatives rejected

- **One road that replaces the freeway everywhere.** The golden plans, the lab and the random runs would all change, and
  would take several times as long.
- **A road version for each motorway.** A site has one road version (ADR 0011), and a plan could not follow a ramp from one to another.
