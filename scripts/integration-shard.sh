#!/usr/bin/env bash
# Run one shard of the integration tests, split so that every test runs in exactly one shard.
#
#   ./scripts/integration-shard.sh SHARD COUNT             # e.g. 2 3
#   ./scripts/integration-shard.sh SHARD COUNT --print     # list its tests instead
#   ./scripts/integration-shard.sh SHARD COUNT --test-threads=8
#
# The list comes from `cargo test --test integration --locked -- --list`. The tests are sorted
# and dealt round-robin to the shards, so a new test falls into a shard without a list here.
# The script fails when it cannot take the list or the list is empty, and when any shard would
# be empty.
#
# It has to work with the bash 3.2 of macOS, and with any awk.
set -euo pipefail

# Sort and compare bytes, so that every machine deals the tests the same way.
export LC_ALL=C

cd "$(dirname "$0")/.."

usage() {
  echo "usage: scripts/integration-shard.sh SHARD COUNT [--print] [TEST-ARGS...]" >&2
  exit 2
}

if [ "$#" -lt 2 ]; then usage; fi

shard="$1"
total="$2"
shift 2

print=""
if [ "$#" -gt 0 ] && [ "$1" = "--print" ]; then
  print=1
  shift
fi

case "$shard" in
  ''|*[!0-9]*) usage ;;
esac
case "$total" in
  ''|*[!0-9]*) usage ;;
esac
if [ "$total" -lt 1 ] || [ "$shard" -lt 1 ] || [ "$shard" -gt "$total" ]; then
  usage
fi

tmp="$(mktemp -d "${TMPDIR:-/tmp}/herdr-scrum-shard.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

if ! cargo test --test integration --locked -- --list >"$tmp/list" 2>"$tmp/errors"; then
  echo "integration-shard: cannot list the integration tests:" >&2
  cat "$tmp/errors" >&2
  exit 1
fi

sed -n 's/^\(.*\): test$/\1/p' "$tmp/list" | sort >"$tmp/all"

awk -v total="$total" -v wanted="$shard" -v chosen="$tmp/shard" '
  {
    part = (NR - 1) % total + 1
    sizes[part]++
    if (part == wanted) print > chosen
  }
  END {
    if (NR == 0) {
      print "integration-shard: the list of integration tests is empty" > "/dev/stderr"
      exit 1
    }
    for (part = 1; part <= total; part++) {
      if (!(part in sizes)) {
        printf("integration-shard: shard %d of %d is empty (%d tests in all)\n",
               part, total, NR) > "/dev/stderr"
        exit 1
      }
    }
  }
' "$tmp/all"

if [ ! -s "$tmp/shard" ]; then
  echo "integration-shard: shard $shard of $total is empty" >&2
  exit 1
fi

if [ -n "$print" ]; then
  cat "$tmp/shard"
  exit 0
fi

tests=()
while IFS= read -r name; do
  tests+=("$name")
done <"$tmp/shard"

cargo test --test integration --locked -- --exact "${tests[@]}" "$@"
