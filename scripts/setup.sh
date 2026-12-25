#!/usr/bin/env bash
# Install the tools `just check` needs. Installs only what is missing, so it is safe to
# run twice. Works on a bare Ubuntu image, as root or with sudo.
set -euo pipefail

JUST_VERSION=1.60.0
NEXTEST_VERSION=0.9.154

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"

have() { command -v "$1" >/dev/null 2>&1; }
say() { printf 'setup: %s\n' "$*"; }

as_root() {
  if [ "$(id -u)" -eq 0 ]; then
    "$@"
  elif have sudo; then
    sudo "$@"
  else
    say "need root or sudo to run: $*" >&2
    return 1
  fi
}

# System packages. `cc` links Rust binaries; `clang` and
# `llvm-ar` build the C parts of dependencies for the field processor target; `jq` is used by the scripts in .claude and
# `python3` by data/sef.
packages=()
have curl || packages+=(curl ca-certificates)
have cc || packages+=(build-essential)
have clang || packages+=(clang)
have llvm-ar || packages+=(llvm)
have jq || packages+=(jq)
have python3 || packages+=(python3)
# libprotobuf-dev holds the well-known types, which protobuf-compiler only recommends.
have protoc || packages+=(protobuf-compiler)
[ -e /usr/include/google/protobuf/timestamp.proto ] || packages+=(libprotobuf-dev)
if [ "${#packages[@]}" -gt 0 ]; then
  say "installing ${packages[*]}"
  as_root apt-get update -qq
  as_root env DEBIAN_FRONTEND=noninteractive \
    apt-get install -y -qq --no-install-recommends "${packages[@]}"
fi

if ! have rustup; then
  say "installing rustup"
  # The installer binary and its checksum, from the host the toolchain itself comes from.
  base="https://static.rust-lang.org/rustup/dist/$(uname -m)-unknown-linux-gnu"
  download="$(mktemp -d)"
  curl --proto '=https' --tlsv1.2 -fsSL "$base/rustup-init" -o "$download/rustup-init"
  expected="$(curl --proto '=https' --tlsv1.2 -fsSL "$base/rustup-init.sha256" | cut -d' ' -f1)"
  echo "$expected  $download/rustup-init" | sha256sum --check --quiet
  chmod +x "$download/rustup-init"
  "$download/rustup-init" -y --profile minimal --default-toolchain none --no-modify-path
  rm -rf "$download"
fi

# Any rustup command that needs the active toolchain installs what rust-toolchain.toml asks
# for. Newer versions of rustup want to be asked; older ones do not know how.
say "checking the Rust toolchain"
rustup toolchain install 2>/dev/null || rustup show active-toolchain
cargo --version >/dev/null

cargo_tool() { # crate, version, command that prints the installed version
  local crate="$1" version="$2"
  shift 2
  if "$@" 2>/dev/null | head -n 1 | grep -qwF "$version"; then
    return
  fi
  say "installing $crate $version"
  cargo install --locked --force --version "$version" "$crate"
}
cargo_tool just "$JUST_VERSION" just --version
cargo_tool cargo-nextest "$NEXTEST_VERSION" cargo nextest --version

say "ready: $(rustc --version), $(just --version), $(protoc --version), cargo-nextest $NEXTEST_VERSION"
