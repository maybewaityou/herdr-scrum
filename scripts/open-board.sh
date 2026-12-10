#!/usr/bin/env bash
# Open the Scrum board in a Herdr plugin pane.
#
# Plugin actions run outside a pane, so a TUI must be launched through
# `herdr plugin pane open`. Carry the focused workspace and cwd when available.
set -u

HERDR="${HERDR_BIN_PATH:-herdr}"
PLUGIN_ID="${HERDR_PLUGIN_ID:-maybewaityou.scrum}"

args=(plugin pane open --plugin "$PLUGIN_ID" --entrypoint board)

if [ -n "${HERDR_PLUGIN_CONTEXT_JSON:-}" ]; then
  if command -v jq >/dev/null 2>&1; then
    cwd=$(printf '%s' "$HERDR_PLUGIN_CONTEXT_JSON" | jq -r '.focused_pane_cwd // .workspace_cwd // empty' 2>/dev/null)
    [ -n "$cwd" ] && [ -d "$cwd" ] && args+=(--cwd "$cwd")
  fi
fi

exec "$HERDR" "${args[@]}"
