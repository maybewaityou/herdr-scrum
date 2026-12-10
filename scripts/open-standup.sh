#!/usr/bin/env bash
# Open the daily standup report in a Herdr popup pane.
set -u

exec "${HERDR_BIN_PATH:-herdr}" plugin pane open \
  --plugin "${HERDR_PLUGIN_ID:-maybewaityou.scrum}" \
  --entrypoint standup
