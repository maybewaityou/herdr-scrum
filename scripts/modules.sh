#!/usr/bin/env bash
# List what each module of src is for: its path, and the first sentence of its `//!` comment.
#
#   ./scripts/modules.sh           # all modules
#   ./scripts/modules.sh service   # those of one layer, which is a directory of src
#
# Test modules are left out. Their names do not tell (`agent_tests.rs` is not one), so what
# counts is that `mod` declares them under `#[cfg(test)]`.
#
# It has to work with the bash 3.2 of macOS, and with any awk.
set -euo pipefail

# Sort and compare bytes, so that the list is the same everywhere.
export LC_ALL=C

cd "$(dirname "$0")/.."

layer="${1:-}"
layers=""
is_known=""
for directory in src/*/; do
  name="$(basename "$directory")"
  layers="$layers $name"
  if [ "$name" = "$layer" ]; then is_known=1; fi
done

if [ $# -gt 1 ] || { [ $# -eq 1 ] && [ -z "$is_known" ]; }; then
  echo "usage: scripts/modules.sh [layer]" >&2
  echo "not a layer: $*" >&2
  echo "layers:$layers" >&2
  exit 2
fi

find src -type f -name '*.rs' | sort | awk -v wanted="src/${layer:+$layer/}" '
  # The first sentence of `text`, or all of it if no sentence ends there. After "e.g." the
  # sentence goes on in lower case.
  function first_sentence(text,    from, rest) {
    from = 1
    while (match(substr(text, from), /[.!?][])"*_`]* /)) {
      from += RSTART + RLENGTH - 1
      rest = substr(text, from)
      if (rest !~ /^[a-z]/) return substr(text, 1, from - 2)
    }
    return text
  }

  {
    path = $0
    # Where the modules are that this file declares.
    children = path
    if (!sub(/\/(mod|main|lib)\.rs$/, "/", children)) sub(/\.rs$/, "/", children)

    text = ""
    in_header = 1    # Nothing but comments and attributes of the file so far.
    in_paragraph = 1 # The first paragraph of the `//!` comment has not ended.
    under_test = 0   # The next item is under `#[cfg(test)]`.
    while ((getline line < path) > 0) {
      if (in_header && line ~ /^\/\/!/) {
        sub(/^\/\/![ \t]*/, "", line)
        sub(/[ \t]+$/, "", line)
        if (line == "") in_paragraph = (text == "")
        else if (in_paragraph) text = text (text == "" ? "" : " ") line
        continue
      }
      if (line !~ /^(\/\/|#!\[|[ \t]*$)/) in_header = 0

      if (line ~ /^#\[cfg\(test\)\]/) under_test = 1
      else if (under_test && line !~ /^(#\[|\/\/)/) {
        if (line ~ /^(pub(\([a-z]+\))? )?mod [a-z0-9_]+;/) {
          sub(/;.*/, "", line)
          sub(/.*mod /, "", line)
          tests[children line] = 1
        }
        under_test = 0
      }
    }
    close(path)
    paths[NR] = path
    sentences[NR] = first_sentence(text)
  }

  # Whether the module or one that it is in is a test module.
  function is_test(path,    module) {
    module = path
    sub(/(\/mod)?\.rs$/, "", module)
    while (module ~ /\//) {
      if (module in tests) return 1
      sub(/\/[^\/]*$/, "", module)
    }
    return 0
  }

  END {
    for (i = 1; i <= NR; i++) {
      if (index(paths[i], wanted) != 1 || is_test(paths[i])) continue
      print paths[i] ": " (sentences[i] == "" ? "(no `//!` comment)" : sentences[i])
    }
  }
'
