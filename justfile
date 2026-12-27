# Run `scripts/setup.sh` once first.

export PATH := env("CARGO_HOME", env("HOME") / ".cargo") / "bin" + ":" + env("PATH")

# Turns on the tests that need Docker.
docker := "caudalis-integration/docker,caudalis-integration/lab,caudalis-sample-sign/docker,caudalis-rta-sign/docker,caudalis-ntcip-dms/docker,caudalis-fp-manager/docker"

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
    cargo check --locked -p caudalis-fp-agent -p caudalis-fp-manager --target aarch64-unknown-linux-musl

_test:
    cargo nextest run --workspace --locked

# Builds the programs of a cabinet for its machine, and runs their tests there or in an emulator
# (`apt-get install qemu-user-static`). They are in target/aarch64-unknown-linux-musl/release.
arm:
    #!/usr/bin/env bash
    set -euo pipefail
    target=(--locked --target aarch64-unknown-linux-musl -p caudalis-fp-agent -p caudalis-fp-manager -p caudalis-sample-sign -p caudalis-rta-sign -p caudalis-ntcip-dms -p caudalis-road-loops)
    cargo build --release "${target[@]}"
    if [ "$(uname -m)" != aarch64 ]; then
      export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUNNER=qemu-aarch64-static
    fi
    cargo nextest run --no-fail-fast "${target[@]}" -p caudalis-host

# Full simulation and scenario suite.
sim seeds="5000":
    cargo run --release --locked -p caudalis-sim -- run {{seeds}}

# Rerun one simulation from its seed and print what happened.
sim-replay seed scenario="random":
    cargo run --release --locked -p caudalis-sim -- replay {{seed}} {{scenario}}

# Slow tier against real etcd and NATS. Needs Docker.
integration:
    cargo nextest run --locked --no-fail-fast -p caudalis-integration -p caudalis-sample-sign -p caudalis-rta-sign -p caudalis-ntcip-dms -p caudalis-fp-manager --features {{docker}} -E 'not binary(compose)'

# How many sign controllers on the network one field processor can carry. Needs Docker, and about a minute.
capacity counts="16 32 64 128":
    cargo build --release --locked -p caudalis-fp-agent
    CAUDALIS_COUNTS="{{counts}}" cargo test -q --release --locked -p caudalis-rta-sign --features docker --test capacity -- --ignored --nocapture

# So many field processors lose their sites at once and come back. Needs Docker and the whole machine:
# 4 cores for 5,000 with the site in control, and 8 or more with both sites.
storm fields="5000" sites="one":
    cargo run --release --locked -p caudalis-integration --bin caudalis-storm -- {{fields}} {{sites}}

# Removes what a run of `just integration` left behind that was killed.
integration-clean:
    docker ps --all --quiet --filter label=caudalis-lab | xargs --no-run-if-empty docker rm --force --volumes
    docker network prune --force --filter label=caudalis-lab

# Two sites, a witness and two cabinets in Docker. deploy/README.md says what to do with them.
lab: _lab-image
    docker compose -f deploy/lab/compose.yaml up --detach --wait
    @echo "a1 https://127.0.0.1:8101, a2 :8102, b1 :8103, b2 :8104, token lab, authorities in deploy/lab/run/api-a1/ca.pem"

# Plays outages in the lab, for example `just lab-play kill a1`.
lab-play *args:
    deploy/lab/play {{args}}

lab-down:
    docker compose -f deploy/lab/compose.yaml --profile "*" down --volumes --timeout 0

# Starts a lab of its own, plays outages in it and removes it.
lab-test: _lab-image
    cargo nextest run --locked -p caudalis-integration --features caudalis-integration/lab --test compose --success-output final

_lab-image:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release --locked -p caudalis-cli -p caudalis-noded -p caudalis-fp-agent -p caudalis-sample-sign -p caudalis-probe
    context=$(mktemp -d)
    trap 'rm -rf "$context"' EXIT
    cp "${CARGO_TARGET_DIR:-target}"/release/caudalis{,-node,-fp-agent,-sample-sign,-probe} "$context"
    docker build --quiet --tag caudalis-lab --file deploy/lab/Dockerfile "$context"
    deploy/lab/prepare

# The operator interface: checks its types, tests it and builds it into ui/dist.
ui:
    #!/usr/bin/env bash
    set -euo pipefail
    bin=$(scripts/setup-ui.sh)
    export PATH="$bin:$PATH"
    cd ui
    npm ci --ignore-scripts --no-audit --no-fund
    npm test
    npm run build

# The operator interface on the simulated motorways of Adelaide, for trying it. Prints the link to open.
demo address="127.0.0.1:8080" protocol="mixed": ui
    cargo run --release --locked -p caudalis-demo -- {{address}} {{protocol}}

_hooks:
    scripts/test-claude-hooks.sh
    scripts/test-control-lints.sh
    scripts/test-units.sh
    scripts/test-roads.sh
