#!/usr/bin/env bash
# Run the command that shows an item's changes, for the board's diff key.
#
# Herdr closes the pane as soon as this ends. A pager quits by itself when the
# diff is empty or fits on the screen, so an end nobody can have asked for yet
# waits for Enter, and so does an error.
set -u

sh -c "$HERDR_SCRUM_DIFF_COMMAND"
code=$?

# Leaving the pager before Git has written everything ends Git with SIGPIPE.
[ "$code" -eq 141 ] && code=0

if [ "$code" -ne 0 ] || [ "$SECONDS" -lt 2 ]; then
  printf '\n%s\nExit code %s. Press Enter to close...' "$HERDR_SCRUM_DIFF_COMMAND" "$code"
  read -r _
fi
