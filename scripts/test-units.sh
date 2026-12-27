#!/usr/bin/env bash
# Checks the files in deploy/ (spec 009, AC5): systemd accepts every unit, Podman's generator
# every Quadlet file, and every program and file that they name exists here.
set -euo pipefail
cd "$(dirname "$0")/.."

if ! command -v systemd-analyze >/dev/null; then
  echo "units: not checked, there is no systemd-analyze"
  exit 0
fi
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
units=$root/etc/systemd/system
mkdir -p "$units" "$root/usr/bin" "$root/etc/caudalis" "$root/usr/lib/systemd/system"
cp deploy/systemd/*.service deploy/systemd/*.path "$units"
cp -r deploy/config/* "$root/etc/caudalis"

fail() {
  echo "units: $1" >&2
  exit 1
}

# Programs are those that the workspace builds.
for program in $(cargo metadata --locked --no-deps --format-version 1 |
  grep -o '"kind":\["bin"\],"crate_types":\["bin"\],"name":"[^"]*"' | grep -o 'caudalis[^"]*'); do
  printf '#!/bin/sh\n' >"$root/usr/bin/$program"
  chmod +x "$root/usr/bin/$program"
done

mkdir -p "$root/bin"
printf '#!/bin/sh\n' >"$root/bin/sh"
chmod +x "$root/bin/sh"

# Every file of ours that a unit names is an example here.
for file in $(grep -rhoE '/etc/caudalis/[a-z.-]+\b(/[a-z-]+)?' deploy/systemd/*.service deploy/containers deploy/config); do
  # Every installation makes its own certificates and secrets.
  [[ $file == /etc/caudalis/tls/* || $file == *.token ]] && continue
  [ -e "$root$file" ] || fail "$file has no example in deploy/config"
done

# Podman refuses every image if it is not told where the signatures of its registry are.
registry=$(sed -n 's/^  \(registry[^:]*\):$/\1/p' deploy/containers/registries.yaml)
grep -q "\"$registry\"" deploy/containers/policy.json || fail "policy.json is about another registry"
for image in $(sed -n 's/^Image=//p' deploy/containers/*.container); do
  [[ $image == "$registry"/* ]] || fail "$image comes from another registry"
done

# What is tested is what runs.
for image in nats etcd; do
  ours=$(sed -nE "s/^Image=.*\/$image:v?//p" deploy/containers/*.container | sort -u)
  grep -qE "$image:v?${ours//./\\.}(-alpine)?\"" crates/integration/src/lab.rs || fail "$image $ours is not the one in the tests"
  others=$(grep -E "$image:v?[0-9]" deploy/lab/compose.yaml | grep -vE "$image:v?${ours//./\\.}(-alpine)?$" || true)
  [ -z "$others" ] || fail "the lab has another version: $others"
done

# What the manager of a field processor may restart is what it offers to restart.
offered=$(sed -nE 's/^(service|driver|feature) [a-z-]+ ([a-z-]+\.service) .*/\2/p' deploy/config/fp-manager.conf | sort)
allowed=$(sed -nE 's/^ *"(caudalis-[a-z-]+\.service)",$/\1/p' deploy/polkit/50-caudalis-manager.rules)
# It ends by itself to start again.
allowed=$(printf '%s\n' "$allowed" caudalis-fp-manager.service | sort)
[ "$offered" = "$allowed" ] || fail "fp-manager.conf and the polkit rule name other units"

# See deploy/README.md: without this, a broken file of the operating system cuts them off.
for file in deploy/systemd/caudalis-{node,fp-agent,fp-manager}.service deploy/config/{driver-{sample,rta,ntcip,loops},plugin-cascade}.env; do
  grep -qE 'SSL_CERT_FILE=.*/ca\.pem$' "$file" || fail "$file does not set SSL_CERT_FILE"
done

generator=/usr/lib/systemd/system-generators/podman-system-generator
if [ -x "$generator" ]; then
  made=$(QUADLET_UNIT_DIRS=$PWD/deploy/containers "$generator" --dryrun 2>"$root/errors") ||
    fail "$(cat "$root/errors")"
  # Older versions report a mistake and succeed.
  if grep -iE 'error|unsupported|converting' "$root/errors"; then
    fail "a Quadlet file is wrong"
  fi
  # It prints each unit after a line with its name.
  awk -v dir="$units" '/^---.*---$/ { gsub(/-?---$|^---/, ""); file = dir "/" $0; next } file { print > file }' <<<"$made"
  for container in deploy/containers/*.container; do
    unit=$units/$(basename "$container" .container).service
    [ -s "$unit" ] || fail "$container makes no unit"
  done
  printf '#!/bin/sh\n' >"$root/usr/bin/podman"
  chmod +x "$root/usr/bin/podman"
else
  echo "units: Quadlet files not checked, there is no Podman"
fi

# systemd says nothing of a unit that another one only wants, or comes after.
for unit in $(sed -nE 's/^(Wants|After|Requires|BindsTo)=//p' deploy/systemd/*.service deploy/containers/*.container); do
  [[ $unit == caudalis-* ]] || continue
  [ -e "deploy/systemd/$unit" ] || [ -e "deploy/containers/${unit%.service}.container" ] ||
    fail "there is no $unit"
done

# Targets and mounts of the system itself are not ours to check.
for unit in "$units"/*.service "$units"/*.path; do
  said=$(systemd-analyze verify --root="$root" --recursive-errors=no --man=no "$unit" 2>&1) ||
    fail "$(basename "$unit"): $said"
  said=$(grep -vE 'Unit (.*) (not found|failed to load)' <<<"$said" || true)
  [ -z "$said" ] || fail "$(basename "$unit"): $said"
done
echo "units: ok"
