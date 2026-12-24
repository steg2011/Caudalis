# Run `scripts/setup.sh` once first.

export PATH := env("CARGO_HOME", env("HOME") / ".cargo") / "bin" + ":" + env("PATH")

_default:
    @just --list

# Format, lints, target check and tests. Must pass before any task is done.
check: _fmt _clippy _check-arm _test _hooks

_fmt:
    cargo fmt --all --check

_clippy:
    cargo clippy --workspace --all-targets --locked -- -D warnings

# The field processor target. Type-checking needs no cross linker.
_check-arm:
    cargo check --locked -p caudalis-fp-agent --target aarch64-unknown-linux-musl

_test:
    cargo nextest run --workspace --locked --no-tests=pass

# Full simulation and scenario suite.
sim:
    @echo "not implemented yet"; exit 1

# Rerun one simulation from its seed.
sim-replay seed:
    @echo "not implemented yet"; exit 1

# Slow tier against real etcd, NATS and Postgres.
integration:
    @echo "not implemented yet"; exit 1

_hooks:
    scripts/test-claude-hooks.sh
    scripts/test-control-lints.sh
