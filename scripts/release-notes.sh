#!/usr/bin/env bash
# Print the notes of a GitHub release: the section of its version in CHANGELOG.md.
#
#   ./scripts/release-notes.sh v0.5.0
#
# GitHub takes no more than 125,000 characters. Of a longer section, only the summary is printed,
# which is what it has before its first `###` heading, with a link to the whole section.
#
# It has to work with the bash 3.2 of macOS, and with any awk.
set -euo pipefail

# Work on bytes, so that the result does not depend on the language of the computer.
export LC_ALL=C

limit=125000
repository="https://github.com/maybewaityou/herdr-scrum"

if [ $# -ne 1 ] || [ -z "${1#v}" ]; then
  echo "usage: scripts/release-notes.sh vX.Y.Z" >&2
  exit 2
fi

cd "$(dirname "$0")/.."

version="${1#v}"
heading="## [$version]"

fail() {
  echo "release-notes.sh: $*" >&2
  exit 1
}

# The heading itself, to the end of its line.
heading_line() {
  awk -v heading="$heading" '
    !found && index($0, heading) == 1 { found = 1; print }
  ' CHANGELOG.md
}

# What is below it, up to the next version.
section() {
  awk -v heading="$heading" '
    /^## \[/ { found = index($0, heading) == 1; next }
    found
  ' CHANGELOG.md
}

# What is above the first heading in it.
summary() {
  section | awk '/^### / { ended = 1 } !ended'
}

is_blank() {
  [ -z "$("$1" | tr -d '[:space:]')" ]
}

# Count the characters of UTF-8: every byte but those that continue one.
characters() {
  tr -d '\200-\277' | wc -c | tr -d ' '
}

# Where GitHub puts the heading: in lower case, without punctuation, with hyphens for spaces.
anchor() {
  heading_line | sed 's/^## //' | tr '[:upper:]' '[:lower:]' | tr -cd 'a-z0-9 _-' | tr ' ' '-'
}

shortened() {
  summary
  echo "These are the main points. The [changelog]($repository/blob/v$version/CHANGELOG.md#$(anchor))" \
    "has every change of this version."
}

[ -n "$(heading_line)" ] || fail "CHANGELOG.md has no section \"$heading\""
if is_blank section; then fail "the section \"$heading\" of CHANGELOG.md is empty"; fi

length="$(section | characters)"
if [ "$length" -le "$limit" ]; then
  section
  exit
fi

too_long="the section \"$heading\" of CHANGELOG.md has $length characters, and GitHub takes $limit"
if is_blank summary; then fail "$too_long; write a summary above its first ### heading"; fi

length="$(shortened | characters)"
[ "$length" -le "$limit" ] || fail "$too_long; its summary is too long as well, with $length"
shortened
