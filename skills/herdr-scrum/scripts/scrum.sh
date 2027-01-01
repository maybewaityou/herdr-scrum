#!/usr/bin/env sh
# Locate the herdr-scrum binary and forward all arguments to it.
#
# Resolution order:
#   1. $HERDR_SCRUM_BIN (explicit override)
#   2. the optional path recorded in .herdr-scrum-bin next to this skill
#   3. herdr-scrum on PATH
#   4. $HERDR_PLUGIN_ROOT/target/release/herdr-scrum
#   5. the checkout this skill belongs to (skills/herdr-scrum/scripts/../../..)
#   6. Herdr plugin installation directories
#
# It never runs ./target/release/herdr-scrum from the current directory: that
# may be a different repository, or an older build of the one being worked on.
#
# Set HERDR_SCRUM_BIN to override everything. This wrapper is intentionally
# POSIX sh so it works the same on macOS and Linux.

set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)

fail() {
    printf '%s\n' "scrum.sh: $*" >&2
    exit 127
}

resolve() {
    if [ -n "${HERDR_SCRUM_BIN:-}" ]; then
        if [ -x "$HERDR_SCRUM_BIN" ]; then
            printf '%s\n' "$HERDR_SCRUM_BIN"
            return 0
        fi
        if command -v "$HERDR_SCRUM_BIN" >/dev/null 2>&1; then
            command -v "$HERDR_SCRUM_BIN"
            return 0
        fi
        fail "HERDR_SCRUM_BIN is set but not executable: $HERDR_SCRUM_BIN"
    fi

    recorded="$here/../.herdr-scrum-bin"
    if [ -f "$recorded" ]; then
        path=$(sed -n '1p' "$recorded")
        if [ -n "$path" ] && [ -x "$path" ]; then
            printf '%s\n' "$path"
            return 0
        fi
    fi

    if command -v herdr-scrum >/dev/null 2>&1; then
        command -v herdr-scrum
        return 0
    fi

    if [ -n "${HERDR_PLUGIN_ROOT:-}" ] &&
        [ -x "$HERDR_PLUGIN_ROOT/target/release/herdr-scrum" ]; then
        printf '%s\n' "$HERDR_PLUGIN_ROOT/target/release/herdr-scrum"
        return 0
    fi

    for candidate in \
        "$here/../../../target/release/herdr-scrum" \
        "$here/../../target/release/herdr-scrum"; do
        if [ -x "$candidate" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done

    for candidate in \
        "$HOME"/.config/herdr/plugins/github-installations/*/*/checkout/target/release/herdr-scrum \
        "$HOME"/.local/share/herdr/plugins/*/target/release/herdr-scrum; do
        if [ -x "$candidate" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done

    return 1
}

if ! binary=$(resolve); then
    cat >&2 <<'EOF'
scrum.sh: cannot find the herdr-scrum binary.

Fix one of these:
  - build the plugin checkout:  cargo build --release
  - install the Herdr plugin:   herdr plugin install maybewaityou/herdr-scrum --yes
  - point at a binary:          export HERDR_SCRUM_BIN=/path/to/herdr-scrum
EOF
    exit 127
fi

exec "$binary" "$@"
