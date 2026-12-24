#!/usr/bin/env bash
# INV-30: check that clippy.toml in crates/control really rejects what it is there to reject.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir "$work/src"
cp "$repo_root/crates/control/clippy.toml" "$repo_root/rust-toolchain.toml" "$work/"
cat >"$work/Cargo.toml" <<'EOF'
[package]
name = "violations"
edition = "2024"
[workspace]
EOF

violations=(
  'let _ = std::time::SystemTime::now();'
  'let _ = std::time::Instant::now();'
  'let _ = std::time::UNIX_EPOCH.elapsed();'
  'let _ = std::collections::HashMap::<u8, u8>::new();'
  'let _ = std::collections::HashSet::<u8>::new();'
  'let _ = std::fs::read("x");'
  'let _ = std::env::var("X");'
  'let _ = std::thread::spawn(|| ());'
)
{
  for i in "${!violations[@]}"; do
    echo "pub fn violation_$i() { ${violations[$i]} }"
  done
} >"$work/src/lib.rs"

cd "$work"
# No colour, whatever the caller asks for: the escape codes would break the match below.
log="$(CARGO_TERM_COLOR=never CARGO_TARGET_DIR="$work/target" cargo clippy --offline 2>&1)" || true
for i in "${!violations[@]}"; do
  line=$((i + 1))
  grep -q -- "--> src/lib.rs:$line:" <<<"$log" || {
    echo "FAIL: clippy accepted: ${violations[$i]}" >&2
    exit 1
  }
done
echo "control lints: ok"
