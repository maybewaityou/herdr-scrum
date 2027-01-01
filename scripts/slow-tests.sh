#!/usr/bin/env bash
# Run the tests and list the slowest ones, the time of each module and the total.
#
#   ./scripts/slow-tests.sh                  # unit and integration tests
#   ./scripts/slow-tests.sh unit             # the unit tests of the binary only
#   ./scripts/slow-tests.sh integration      # the integration tests only
#
# Further arguments are passed to the test binary as a filter, for example
# `./scripts/slow-tests.sh integration agent_event`.
#
# The test binary reports the time of each test with a nightly option, which
# RUSTC_BOOTSTRAP=1 turns on for a stable Rust as well. Set SLOWEST to change
# how many of the slowest tests are listed (25 by default).
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

kind=all
if [ "$#" -gt 0 ]; then
  case "$1" in
    unit|integration) kind="$1"; shift ;;
  esac
fi

tmp="$(mktemp -d "${TMPDIR:-/tmp}/herdr-scrum-slow-tests.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
log="$tmp/output"
status=0

case "$kind" in
  unit) targets="--bins" ;;
  integration) targets="--test integration" ;;
  *) targets="--all-targets" ;;
esac

RUSTC_BOOTSTRAP=1 cargo test --locked $targets -- \
  -Z unstable-options --report-time "$@" >"$log" 2>&1 || status=$?

if ! awk -v tests="$tmp/tests" -v modules="$tmp/modules" -v total="$tmp/total" '
  /^test .* \.\.\. / {
    line = $0
    sub(/^test /, "", line)
    sep = index(line, " ... ")
    if (sep == 0) next
    name = substr(line, 1, sep - 1)
    rest = substr(line, sep + 5)
    if (!match(rest, /<[0-9.]+s>/)) next
    time = substr(rest, RSTART + 1, RLENGTH - 3) + 0
    module = name
    while (sub(/::[^:]+$/, "", module)) {}
    if (module == name) module = "(top level)"
    printf("%.3f\t%s\n", time, name) > tests
    mod_time[module] += time
    mod_count[module] += 1
    count += 1
    sum += time
    seen = 1
  }
  END {
    if (!seen) exit 1
    for (module in mod_time) {
      printf("%.3f\t%s\t%d\n", mod_time[module], module, mod_count[module]) > modules
    }
    printf("%.3f\t%d\n", sum, count) > total
  }
' "$log"; then
  echo "no test results in the output:" >&2
  cat "$log" >&2
  exit 1
fi

if [ "$status" -ne 0 ]; then
  echo "Failed tests:"
  grep ' \.\.\. FAILED' "$log" || true
  echo
fi

limit="${SLOWEST:-25}"
cut -f1,2 "$tmp/total" | {
  IFS='	' read -r sum count
  echo "Slowest $limit tests:"
  sort -rn "$tmp/tests" | head -n "$limit" |
    awk -F '\t' '{ printf("  %8.3fs  %s\n", $1, $2) }'
  echo
  echo "Time by module:"
  sort -rn "$tmp/modules" |
    awk -F '\t' '{ printf("  %8.3fs  %s (%d tests)\n", $1, $2, $3) }'
  echo
  printf 'Total: %.3fs in %d tests\n' "$sum" "$count"
}

exit "$status"
