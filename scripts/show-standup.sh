#!/usr/bin/env bash
# Render the standup report and keep the popup open until Enter.
set -u

cd "${HERDR_PLUGIN_ROOT:-$(dirname "$0")/..}"
./target/release/herdr-scrum standup

printf '\nPress Enter to close...'
read -r _
