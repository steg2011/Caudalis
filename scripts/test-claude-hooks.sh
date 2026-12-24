#!/usr/bin/env bash
# Tests for the scripts in .claude, using a stand-in `just` and a throwaway project.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/bin" "$work/project/.claude"

fail() { echo "FAIL: $*" >&2; exit 1; }

fake_just() { printf '#!/bin/sh\n%s\n' "$1" >"$work/bin/just"; chmod +x "$work/bin/just"; }
# CARGO_HOME points at the stand-in, because the hook puts $CARGO_HOME/bin first on PATH.
stop_hook() {
  printf '%s' "$1" | CARGO_HOME="$work" CLAUDE_PROJECT_DIR="$work/project" \
    bash "$repo_root/.claude/hooks/stop-check.sh"
}

fake_just 'exit 0'
[ -z "$(stop_hook '{"stop_hook_active":false}')" ] || fail "a passing check must be silent"

fake_just 'echo "error: No such file or directory"; exit 1'
out="$(stop_hook '{"stop_hook_active":false}')"
[ "$(jq -r .decision <<<"$out")" = block ] || fail "a failing check must block"
jq -r .reason <<<"$out" | grep -q 'No such file' || fail "the reason must carry the log"
[ -z "$(stop_hook '{"stop_hook_active":true}')" ] || fail "must not block twice in a row"

usage="$work/project/.claude/usage.json"
status() { bash "$repo_root/.claude/statusline.sh"; }
base="{\"workspace\":{\"project_dir\":\"$work/project\"},\"model\":{\"display_name\":\"M\"}"

[ "$(status <<<"$base}")" = "M" ] || fail "status line without limits"
[ ! -e "$usage" ] || fail "no limits must write no file"
line="$(status <<<"$base,\"rate_limits\":{\"seven_day\":{\"used_percentage\":41.2,\"resets_at\":1}}}")"
[ "$line" = "M | 7d 41%" ] || fail "status line text: $line"
[ "$(jq .seven_day.used_percentage "$usage")" = 41.2 ] || fail "usage.json contents"
status <<<"$base}" >/dev/null
[ -e "$usage" ] || fail "absent limits must leave the last file alone"
[ "$(ls "$work/project/.claude")" = usage.json ] || fail "temporary files left behind"
git -C "$repo_root" check-ignore -q .claude/usage.json || fail "usage.json must be ignored"

echo "claude hooks: ok"
