#!/usr/bin/env bash
# Print the notes of a GitHub release: the section of its version in CHANGELOG.md.
#
#   ./scripts/release-notes.sh v0.5.0
#
# GitHub takes no more than 125,000 characters, counted after the links are rewritten. Of a longer
# section, only the summary is printed, which is what it has before its first `###` heading, with a
# link to the whole section.
#
# Relative links to files of the repository are changed into full addresses under the tag of the
# version, as the release page of GitHub cannot open relative links. Anchors are kept, and full
# addresses, anchor-only links, and what is in code blocks or inline code stay as they are.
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

# Rewrite relative links to repository files in the section, so that they open on the release page.
rewrite() {
  awk -v repository="$repository" -v tag="v$version" '
    function fence_run(line,   s, i, ch, n) {
      s = line
      for (i = 0; i < 3 && substr(s, 1, 1) == " "; i++) s = substr(s, 2)
      ch = substr(s, 1, 1)
      if (ch != "`" && ch != "~") return ""
      n = 0
      while (substr(s, n + 1, 1) == ch) n++
      if (n < 3) return ""
      return ch n
    }

    function opens_fence(line,   marker) {
      marker = fence_run(line)
      if (marker == "") return 0
      fence_char = substr(marker, 1, 1)
      fence_len = substr(marker, 2) + 0
      return 1
    }

    function closes_fence(line,   s, i, n) {
      s = line
      for (i = 0; i < 3 && substr(s, 1, 1) == " "; i++) s = substr(s, 2)
      n = 0
      while (substr(s, n + 1, 1) == fence_char) n++
      if (n < fence_len) return 0
      return substr(s, n + 1) ~ /^[ \t]*$/
    }

    function closing_ticks(s, pos, want,   i, n, len) {
      len = length(s)
      i = pos
      while (i <= len) {
        if (substr(s, i, 1) == "`") {
          n = 0
          while (substr(s, i + n, 1) == "`") n++
          if (n == want) return i
          i += n
        } else {
          i++
        }
      }
      return 0
    }

    function rewritten_target(target,   hash, path, suffix) {
      if (target == "") return ""
      if (substr(target, 1, 1) == "#" || substr(target, 1, 1) == "/") return ""
      if (target ~ /^[A-Za-z][A-Za-z0-9+.-]*:/) return ""
      hash = index(target, "#")
      if (hash > 0) {
        path = substr(target, 1, hash - 1)
        suffix = substr(target, hash)
      } else {
        path = target
        suffix = ""
      }
      if (path == "") return ""
      return repository "/blob/" tag "/" path suffix
    }

    function rewrite_line(line,   out, pos, len, ch, n, closing, target, end) {
      out = ""
      len = length(line)
      pos = 1
      while (pos <= len) {
        ch = substr(line, pos, 1)
        if (ch == "`") {
          n = 0
          while (substr(line, pos + n, 1) == "`") n++
          closing = closing_ticks(line, pos + n, n)
          if (closing > 0) {
            out = out substr(line, pos, closing + n - pos)
            pos = closing + n
          } else {
            out = out substr(line, pos, n)
            pos += n
          }
          continue
        }
        if (ch == "]" && substr(line, pos + 1, 1) == "(") {
          end = index(substr(line, pos + 2), ")")
          if (end > 0) {
            target = substr(line, pos + 2, end - 1)
            target = rewritten_target(target)
            if (target != "") {
              out = out "](" target ")"
              pos += end + 2
              continue
            }
          }
        }
        out = out ch
        pos++
      }
      return out
    }

    BEGIN {
      fence_char = ""
      fence_len = 0
      indented = 0
      blank_before = 1
    }
    {
      if (fence_char != "") {
        print
        if (closes_fence($0)) {
          fence_char = ""
          blank_before = 0
        }
        next
      }
      if (opens_fence($0)) {
        print
        blank_before = 0
        next
      }
      if (indented) {
        if ($0 ~ /^[ \t]*$/ || $0 ~ /^(    |\t)/) {
          print
          blank_before = ($0 ~ /^[ \t]*$/)
          next
        }
        indented = 0
      }
      if (blank_before && $0 ~ /^(    |\t)/) {
        indented = 1
        print
        blank_before = 0
        next
      }
      print rewrite_line($0)
      blank_before = ($0 ~ /^[ \t]*$/)
    }
  '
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
  summary | rewrite
  echo "These are the main points. The [changelog]($repository/blob/v$version/CHANGELOG.md#$(anchor))" \
    "has every change of this version."
}

[ -n "$(heading_line)" ] || fail "CHANGELOG.md has no section \"$heading\""
if is_blank section; then fail "the section \"$heading\" of CHANGELOG.md is empty"; fi

length="$(section | rewrite | characters)"
if [ "$length" -le "$limit" ]; then
  section | rewrite
  exit
fi

too_long="the section \"$heading\" of CHANGELOG.md has $length characters, and GitHub takes $limit"
if is_blank summary; then fail "$too_long; write a summary above its first ### heading"; fi

length="$(shortened | characters)"
[ "$length" -le "$limit" ] || fail "$too_long; its summary is too long as well, with $length"
shortened
