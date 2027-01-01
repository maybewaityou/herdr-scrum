#!/usr/bin/env bash
# Remove what this repository built from target, so that only dependencies stay for caching.
#
#   ./scripts/ci-drop-own-output.sh
#
# Cargo 1.101 and later keep each package's output under target/<profile>/build/<package>/, while
# older Cargo, such as 1.89, keeps build scripts under build/<package>-<hash>, libraries and
# binaries under deps/ and fingerprints under .fingerprint/. Remove both layouts.
# CARGO_TARGET_DIR names another target directory.
set -euo pipefail

cd "$(dirname "$0")/.."

target="${CARGO_TARGET_DIR:-target}"

rm -rf \
  "$target"/*/build/herdr-scrum \
  "$target"/*/build/herdr-scrum-* \
  "$target"/*/deps/*herdr_scrum* \
  "$target"/*/deps/integration-* \
  "$target"/*/deps/libintegration-* \
  "$target"/*/.fingerprint/herdr-scrum-* \
  "$target"/*/incremental \
  "$target"/*/herdr-scrum \
  "$target"/*/herdr-scrum.d
