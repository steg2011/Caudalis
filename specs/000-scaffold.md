# Spec 000: Workspace scaffold

- Branch: `scaffold/workspace`
- Status: Done
- ADRs relied on: 0004, 0012

## Goal

A Cargo workspace, one-command checks and CI, so that every later milestone starts from a
tree where `just check` means something.

## Out of scope

Any product behaviour. The crates hold only their doc comments. `just sim`,
`just sim-replay` and `just integration` exist but report that they are not implemented.

## Assumptions

- A1. "Current stable" is Rust 1.100.1, read from `channel-rust-stable.toml` on
  2026-12-24. The toolchain is pinned to that exact version, not to the `stable` channel.
- A2. `just` and `cargo-nextest` are installed with `cargo install --locked` from
  crates.io at pinned versions, not from prebuilt binaries. This is slower on the first run
  but every download comes from `static.rust-lang.org`, crates.io or Ubuntu. CI caches the
  result.
- A3. `protoc` comes from Ubuntu's `protobuf-compiler` package. Ubuntu 24.04 ships 3.21,
  which supports `optional` in proto3.
- A4. `just check` also type-checks `fp-agent` for `aarch64-unknown-linux-musl`, because
  that is the first field processor target and `cargo check` needs no cross linker.
- A5. The Stop hook does not block twice in a row. If the check still fails after Claude
  has continued once because of it, the session may stop, so that it cannot loop.
- A6. Clippy enforces some CLAUDE.md conventions across the workspace: no `unwrap` or
  `expect` outside tests, no system clock calls, no `unsafe` without an explicit
  `#[allow]`. `crates/control` also bans `HashMap` and `HashSet`.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-30 | Adds the lint rule on the control crate. The replay tests come with the algorithms. |

## Acceptance criteria

- [x] AC1: Crates proto, lease, fp-agent, gateway, core, control and sim compile, each with
  a crate doc comment saying what belongs in it. Test: `just check`.
- [x] AC2: `rust-toolchain.toml` pins the toolchain with rustfmt, clippy and the
  `aarch64-unknown-linux-musl` target. Test: `rustup show active-toolchain`.
- [x] AC3: `scripts/setup.sh` installs only what is missing and succeeds when run twice.
  Test: run it twice by hand; CI runs it on a fresh runner.
- [x] AC4: `just sim`, `just sim-replay 1` and `just integration` print
  "not implemented yet" and exit non-zero. Test: by hand.
- [x] AC5: CI runs `scripts/setup.sh` then `just check` on push and pull request.
- [x] AC6: The Stop hook blocks when `just check` fails and is silent when it passes.
  Test: `scripts/test-claude-hooks.sh`.
- [x] AC7: The status line writes `rate_limits` to `.claude/usage.json`, which git ignores.
  Test: `scripts/test-claude-hooks.sh`.
- [x] AC8 (INV-30): `HashMap`, `HashSet` and system clock calls in `crates/control` fail
  clippy. Test: `scripts/test-control-lints.sh`.

## Plan

1. Workspace, toolchain, lints and crate skeletons.
2. Setup script, justfile and CI.
3. Stop hook, status line and their test.
4. CLAUDE.md edits.

## Handoff

- **Merged** into `main` with pull request 1, as f8f53a1.
- **Done:** everything. CI passes. Reviewed by a fresh agent and its findings fixed: the Stop
  hook failed on very long log lines, and the lints missed `elapsed()` and file access.
- **Next:** nothing here.
- **Failing:** nothing.
- **Blocked:** nothing. This session's network policy refuses `get.nexte.st`,
  `sh.rustup.rs` and GitHub release downloads; `setup.sh` needs none of them.
- **Not tested:** `setup.sh` in a bare Ubuntu container, and the status line in a live
  terminal. If `CLAUDE_PROJECT_DIR` is not set for status line commands, the script is found
  only when Claude Code was started in the repository root.
