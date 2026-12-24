# ADR 0012: Rust, with control algorithms as pure functions

- Status: Accepted
- Date: 2026-12-24

## Context

The platform is a long-lived control system that runs on both data centre nodes and
roadside hardware. Memory safety, predictable latency and a small footprint matter. The
standby must be able to shadow the active site's control algorithms, and a later move to
both sites deciding from one ordered log should stay possible.

## Decision

- The field processor agent, the field gateway and the core services are written in Rust.
- The operator UI is TypeScript. Analytics and reporting are not forced into Rust.
- The first field processor target is an ARM64 Linux box (`aarch64-unknown-linux-musl`).
- Control algorithms are pure functions of an ordered event sequence: no wall-clock reads,
  no I/O, no unordered iteration, no threads and no randomness.
- All time comes from an injected clock, and all network I/O goes through traits the
  simulator can replace.

## Consequences

- Each component is a single static binary with no garbage collection pauses, and
  cross-compiles to ARM for field hardware.
- Recorded traffic can be replayed through a new algorithm version before it controls a
  real device.
- The standby's shadow output can be compared with the active site's continuously, which
  is the release gate in ADR 0011.
- The hiring pool is smaller than for Go, C# or Java. This matters for a product that
  customers expect to be supported for 15 years or more.

## Alternatives rejected

- **Go.** A larger hiring pool and a good fit for network services, but garbage collection
  pauses and weaker compile-time guarantees for the field processor.
- **C# or Java.** Mature ecosystems, heavier on roadside hardware.
- **Algorithms that read live state and the clock directly.** Cannot be replayed or
  compared between sites.
