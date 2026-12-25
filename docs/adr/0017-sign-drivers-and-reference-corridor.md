# ADR 0017: Sign drivers for the RTA protocol and NTCIP, and the South Eastern Freeway as reference corridor

- Status: Accepted
- Date: 2026-12-25

## Context

Until now the only driver is `plugins/sample-sign`, and every earlier run was told to build
no driver for a real sign protocol. The road model used in tests is a small invented
fixture. The owner has now asked for two real drivers, and for simulation to use a real
road.

## Decision

### Drivers

Two drivers are to be built as plugins under ADR 0010, each its own process:

- **`plugins/rta-sign`:** the RTA protocol, which is TfNSW specification TSI-SP-003,
  "Communications Protocol for Roadside Devices", together with VicRoads specification
  TCS 060, "VicRoads Extensions to RTA Protocol for Roadside Devices".
- **`plugins/ntcip-dms`:** NTCIP 1203, "Object Definitions for Dynamic Message Signs".

Rules for both:

- The specification documents are not committed to this repository and their text is not
  copied into it. Code and specs cite document, version and section number.
- The documents are read from `refs/`, which is ignored by git. If a document is missing,
  that driver is not started, and the handover says so.
- Each driver gets a controller simulator for its tests, written from the specification
  and kept apart from the driver's own code.
- If the driver contract needs more, for example what a sign can show, it is extended
  additively and the change is listed at the top of `docs/review-queue.md`.

### Reference corridor

The South Eastern Freeway in South Australia becomes the reference corridor for the
simulator, the lab and the golden plan files. It is built only from data that the South
Australian Government publishes, on data.sa.gov.au and location.sa.gov.au:

| Dataset | Used for |
|---|---|
| Location SA dataset 2594, variable speed signs and lane use management signs | Real names and locations of the variable speed and lane-use signs |
| State Maintained Roads | Centreline and road running distance |
| Bluetooth Detection Sites | Real detector names and locations |
| Steep Descent Warning Signs | Real static signs on the descent |
| Regulatory Signs on State Maintained Roads | Real static speed signs |
| Traffic Volumes | Realistic flows for simulated detectors |

- Only the part of each dataset that covers the freeway is committed, under `data/sef/`,
  with a notice that gives the source, the licence and the date it was retrieved.
- Before any data from a dataset is committed, its licence is read from its metadata page
  and recorded in the notice. If the licence does not allow redistribution, the data is
  not committed and is fetched when the corridor is built.
- Dataset 2594 was named by the owner. It could not be read while this ADR was written,
  because location.sa.gov.au refuses requests from outside Australia. Its fields and its
  licence are therefore unconfirmed, and its download has to run from a network in Australia.
- A sign type with no published dataset is **synthetic**: placed by a documented spacing
  rule and named so that nobody can mistake it for a real asset. As far as is known this
  applies to message signs. Variable speed and lane-use signs come from dataset 2594.
- No source that is not public is used for the corridor, at any time. This repository is
  public.

## Proposed details, to confirm

These are working assumptions, not owner decisions:

- RTA protocol over TCP first. Serial links through a terminal server come later.
- TSI-SP-003 version 3.1 as the base, with TCS 060.
- NTCIP 1203 version 03 over SNMP, message signs first.

## Consequences

- A simulator written from the same reading of a specification as its driver proves that
  the two agree, not that either is right. Neither driver may be called working until it
  has driven a real controller.
- SA TS 5719 is the Standards Australia successor to TSI-SP-003 and is described as
  backwards compatible with version 3.1. It is not in scope here.
- The earlier rule "no real sign protocol drivers" is lifted for these two.

## Alternatives rejected

- **Invent device positions for the whole corridor.** The real centreline, chainage,
  detector sites and variable speed and lane-use signs are published, so only sign types
  without a published dataset need to be synthetic.
- **Use an internal asset list for sign positions.** Not public, so not for this repository.
