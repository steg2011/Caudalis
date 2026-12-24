#!/usr/bin/env bash
# Stop hook: run `just check` and send Claude back to work if it fails.
#
# It blocks with JSON on stdout and exit 0, not with exit 2. For a Stop hook, exit 2 is
# ignored when stderr contains "No such file", which compiler errors often do.
set -uo pipefail

input="$(cat)"
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"

# Already continuing because of this hook. Do not loop on a failure Claude cannot fix.
if [ "$(jq -r '.stop_hook_active // false' <<<"$input")" = true ]; then
  exit 0
fi

cd "${CLAUDE_PROJECT_DIR:?}" || exit 1
if ! command -v just >/dev/null 2>&1; then
  echo "just is not installed: run scripts/setup.sh" >&2
  exit 1
fi

if output="$(just check 2>&1)"; then
  exit 0
fi
# The log goes through stdin and is cut by size: one argument may not exceed 128 KiB.
tail -n 60 <<<"$output" | tail -c 8000 | jq -Rs \
  '{decision: "block", reason: ("`just check` failed. Fix it, or record it as failing in the spec Handoff.\n\n" + .)}'
