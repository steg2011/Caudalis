#!/usr/bin/env bash
# Status line. Also saves the rate limits it is given to .claude/usage.json, so a session
# can check plan usage before it starts a milestone. The field is absent on some plans and
# before the first API response; the last known file is left alone then.
set -uo pipefail

input="$(cat)"
project="$(jq -r '.workspace.project_dir // .cwd // "."' <<<"$input")"
limits="$(jq -c '.rate_limits // empty' <<<"$input")"

if [ -n "$limits" ] && [ -d "$project/.claude" ]; then
  # Write then rename, so a reader never sees half a file.
  tmp="$(mktemp "$project/.claude/usage.json.XXXXXX")" &&
    printf '%s\n' "$limits" >"$tmp" &&
    mv "$tmp" "$project/.claude/usage.json"
fi

jq -r '
  def pct($name; $v): if $v == null then empty else "\($name) \($v | floor)%" end;
  [ .model.display_name // "Claude",
    pct("context"; .context_window.used_percentage),
    pct("5h"; .rate_limits.five_hour.used_percentage),
    pct("7d"; .rate_limits.seven_day.used_percentage)
  ] | join(" | ")' <<<"$input"
