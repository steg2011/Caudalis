# Run `scripts/setup.sh` once first.

export PATH := env("CARGO_HOME", env("HOME") / ".cargo") / "bin" + ":" + env("PATH")

# Turns on the tests that need Docker.
docker := "caudalis-integration/docker,caudalis-sample-sign/docker"

_default:
    @just --list

# Format, lints, target check and tests. Must pass before any task is done.
[parallel]
check: _fmt _clippy _check-arm _test _hooks

_fmt:
    cargo fmt --all --check

_clippy:
    cargo clippy --workspace --all-targets --locked --features {{docker}} -- -D warnings

# The field processor target. Type-checking needs no cross linker.
_check-arm:
    cargo check --locked -p caudalis-fp-agent --target aarch64-unknown-linux-musl

_test:
    cargo nextest run --workspace --locked

# Full simulation and scenario suite.
sim seeds="5000":
    cargo run --release --locked -p caudalis-sim -- run {{seeds}}

# Rerun one simulation from its seed and print what happened.
sim-replay seed scenario="random":
    cargo run --release --locked -p caudalis-sim -- replay {{seed}} {{scenario}}

# Slow tier against real etcd and NATS. Needs Docker.
integration:
    cargo nextest run --locked --no-fail-fast -p caudalis-integration -p caudalis-sample-sign --features {{docker}}

# Removes what a run of `just integration` left behind that was killed.
integration-clean:
    docker ps --all --quiet --filter label=caudalis-lab | xargs --no-run-if-empty docker rm --force --volumes
    docker network prune --force --filter label=caudalis-lab

_hooks:
    scripts/test-claude-hooks.sh
    scripts/test-control-lints.sh
