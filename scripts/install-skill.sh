#!/usr/bin/env bash
# Install the herdr-scrum Agent Skill for one or more coding agents.
#
# The bundle is installed once at .agents/skills/herdr-scrum, which is the
# shared source of truth used by Codex, pi, oh-my-pi and Antigravity. The
# agent-specific skill directories (Claude Code, pi, oh-my-pi, Antigravity)
# receive relative symlinks to that directory, matching the usual layout:
#
#   ~/.agents/skills/herdr-scrum                 (real bundle)
#   ~/.claude/skills/herdr-scrum        -> ../../.agents/skills/herdr-scrum
#   ~/.pi/agent/skills/herdr-scrum      -> ../../../.agents/skills/herdr-scrum
#   ~/.omp/agent/skills/herdr-scrum     -> ../../../.agents/skills/herdr-scrum
#   ~/.gemini/config/skills/herdr-scrum -> ../../../.agents/skills/herdr-scrum
set -euo pipefail

usage() {
    cat <<'EOF'
Usage: scripts/install-skill.sh [options]

Install the herdr-scrum Agent Skill into coding-agent skill directories.

The bundle is installed once at ~/.agents/skills/herdr-scrum (or
DIR/.agents/skills/herdr-scrum with --project). Claude Code, pi, oh-my-pi and
Antigravity get relative symlinks to that single copy.

Options:
  --target NAME     claude | codex | pi | omp | antigravity | all
                    (default: all)
  --project DIR     Install into DIR's project-level skill directories instead
                    of the user-level ones.
  --copy            Copy the bundle into .agents/skills (default).
  --link            Symlink .agents/skills/herdr-scrum to this checkout; the
                    agent directories then link to that symlink.
  --bin PATH        Record PATH as the herdr-scrum binary for copied installs.
                    Defaults to a binary found on PATH or under target/release.
  --force           Replace an existing installation or symlink.
  --dry-run         Print what would happen without touching the filesystem.
  -h, --help        Show this help.

User-level destinations:
  canonical bundle  ~/.agents/skills/herdr-scrum
  claude            ~/.claude/skills/herdr-scrum          -> canonical
  codex             ~/.agents/skills/herdr-scrum          (uses canonical)
  pi                ~/.pi/agent/skills/herdr-scrum        -> canonical
  omp               ~/.omp/agent/skills/herdr-scrum       -> canonical
  antigravity       ~/.gemini/config/skills/herdr-scrum   -> canonical

  CLAUDE_CONFIG_DIR and PI_CODING_AGENT_DIR are honoured when set.

Project-level destinations (--project DIR):
  canonical bundle  DIR/.agents/skills/herdr-scrum
  claude            DIR/.claude/skills/herdr-scrum        -> canonical
  codex             DIR/.agents/skills/herdr-scrum        (uses canonical)
  pi                DIR/.pi/skills/herdr-scrum            -> canonical
  omp               DIR/.omp/skills/herdr-scrum           -> canonical
  antigravity       DIR/.agents/skills/herdr-scrum        (uses canonical)

After installing, the agent discovers the skill on its next start. Invoke it by
name ("herdr-scrum") or let the agent match it from the description.
EOF
}

die() {
    printf 'install-skill.sh: %s\n' "$*" >&2
    exit 1
}

TARGET=all
SCOPE=user
PROJECT_DIR=
MODE=copy
FORCE=0
DRY_RUN=0
BIN_PATH=

while [ $# -gt 0 ]; do
    case "$1" in
        --target)
            [ $# -ge 2 ] || die "--target needs a value"
            TARGET=$2
            shift 2
            ;;
        --project)
            [ $# -ge 2 ] || die "--project needs a directory"
            SCOPE=project
            PROJECT_DIR=$2
            shift 2
            ;;
        --copy)
            MODE=copy
            shift
            ;;
        --link)
            MODE=link
            shift
            ;;
        --bin)
            [ $# -ge 2 ] || die "--bin needs a path"
            BIN_PATH=$2
            shift 2
            ;;
        --force)
            FORCE=1
            shift
            ;;
        --dry-run)
            DRY_RUN=1
            shift
            ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            die "unknown option: $1 (try --help)"
            ;;
    esac
done

case "$TARGET" in
    claude | codex | pi | omp | antigravity) TARGETS=$TARGET ;;
    all) TARGETS="claude codex pi omp antigravity" ;;
    *) die "unknown target: $TARGET (use claude|codex|pi|omp|antigravity|all)" ;;
esac

if [ -n "$BIN_PATH" ] && [ ! -x "$BIN_PATH" ] &&
    ! command -v "$BIN_PATH" >/dev/null 2>&1; then
    die "--bin is not executable: $BIN_PATH"
fi

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
REPO_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd -P)
SKILL_SRC="$REPO_ROOT/skills/herdr-scrum"

[ -f "$SKILL_SRC/SKILL.md" ] || die "skill bundle not found at $SKILL_SRC"

if [ "$SCOPE" = project ]; then
    [ -n "$PROJECT_DIR" ] || die "--project needs a directory"
    [ -d "$PROJECT_DIR" ] || die "project directory does not exist: $PROJECT_DIR"
    PROJECT_ROOT=$(CDPATH= cd -- "$PROJECT_DIR" && pwd -P)
    CANONICAL_DIR="$PROJECT_ROOT/.agents/skills/herdr-scrum"
else
    [ -n "${HOME:-}" ] || die "HOME is not set; use --project DIR instead"
    PROJECT_ROOT=
    CANONICAL_DIR="$HOME/.agents/skills/herdr-scrum"
fi

# The agent-specific destination. Codex and project-level Antigravity use the
# canonical directory directly; the others get a symlink.
target_dir() {
    agent=$1
    if [ "$SCOPE" = project ]; then
        case "$agent" in
            claude) printf '%s\n' "$PROJECT_ROOT/.claude/skills/herdr-scrum" ;;
            codex | antigravity) printf '%s\n' "$CANONICAL_DIR" ;;
            pi) printf '%s\n' "$PROJECT_ROOT/.pi/skills/herdr-scrum" ;;
            omp) printf '%s\n' "$PROJECT_ROOT/.omp/skills/herdr-scrum" ;;
        esac
    else
        case "$agent" in
            claude) printf '%s\n' "${CLAUDE_CONFIG_DIR:-$HOME/.claude}/skills/herdr-scrum" ;;
            codex) printf '%s\n' "$CANONICAL_DIR" ;;
            pi) printf '%s\n' "${PI_CODING_AGENT_DIR:-$HOME/.pi/agent}/skills/herdr-scrum" ;;
            omp) printf '%s\n' "$HOME/.omp/agent/skills/herdr-scrum" ;;
            antigravity) printf '%s\n' "$HOME/.gemini/config/skills/herdr-scrum" ;;
        esac
    fi
}

# Relative path from a directory to a target, for portable symlinks.
relpath() {
    local from="$1" to="$2"
    local -a from_parts to_parts
    local i common=0 out=

    IFS=/ read -r -a from_parts <<<"${from#/}"
    IFS=/ read -r -a to_parts <<<"${to#/}"

    while [ "$common" -lt "${#from_parts[@]}" ] &&
        [ "$common" -lt "${#to_parts[@]}" ] &&
        [ "${from_parts[$common]}" = "${to_parts[$common]}" ]; do
        common=$((common + 1))
    done

    for ((i = common; i < ${#from_parts[@]}; i++)); do
        out="../$out"
    done
    for ((i = common; i < ${#to_parts[@]}; i++)); do
        out="$out${to_parts[$i]}/"
    done

    printf '%s\n' "${out%/}"
}

# True when DEST is a symlink that resolves to the canonical bundle.
is_linked_to_canonical() {
    local dest=$1
    [ -L "$dest" ] || return 1
    [ -e "$CANONICAL_DIR" ] || return 1
    [ "$(cd -- "$dest" 2>/dev/null && pwd -P)" = "$(cd -- "$CANONICAL_DIR" 2>/dev/null && pwd -P)" ]
}

detect_binary() {
    if [ -n "$BIN_PATH" ]; then
        if [ -x "$BIN_PATH" ]; then
            printf '%s\n' "$BIN_PATH"
            return 0
        fi
        if command -v "$BIN_PATH" >/dev/null 2>&1; then
            command -v "$BIN_PATH"
            return 0
        fi
        die "--bin is not executable: $BIN_PATH"
    fi
    if [ -n "${HERDR_SCRUM_BIN:-}" ] && [ -x "$HERDR_SCRUM_BIN" ]; then
        printf '%s\n' "$HERDR_SCRUM_BIN"
        return 0
    fi
    if command -v herdr-scrum >/dev/null 2>&1; then
        command -v herdr-scrum
        return 0
    fi
    if [ -x "$REPO_ROOT/target/release/herdr-scrum" ]; then
        printf '%s\n' "$REPO_ROOT/target/release/herdr-scrum"
        return 0
    fi
    return 1
}

DESTINATIONS=$(
    for agent in $TARGETS; do
        target_dir "$agent"
    done | sort -u
)

while IFS= read -r dest; do
    [ -n "$dest" ] || continue
    case "$dest" in
        */herdr-scrum) ;;
        *) die "refusing to install to an unexpected path: $dest" ;;
    esac
done <<EOF
$DESTINATIONS
EOF

# Preflight: an existing canonical bundle is left alone unless --force, so a
# later install with more targets only adds the missing symlinks. A dangling
# (broken) canonical symlink cannot be reused and needs --force.
CANONICAL_READY=0
CONFLICTS=
if [ -e "$CANONICAL_DIR" ]; then
    CANONICAL_READY=1
elif [ -L "$CANONICAL_DIR" ]; then
    CONFLICTS="${CONFLICTS}  ${CANONICAL_DIR} (broken symlink)\n"
fi

while IFS= read -r dest; do
    [ -n "$dest" ] || continue
    [ "$dest" = "$CANONICAL_DIR" ] && continue
    if [ -e "$dest" ] || [ -L "$dest" ]; then
        if ! is_linked_to_canonical "$dest"; then
            CONFLICTS="${CONFLICTS}  ${dest}\n"
        fi
    fi
done <<EOF
$DESTINATIONS
EOF

if [ -n "$CONFLICTS" ] && [ "$FORCE" -eq 0 ] && [ "$DRY_RUN" -eq 0 ]; then
    printf 'install-skill.sh: already installed:\n' >&2
    printf '%b' "$CONFLICTS" >&2
    die "re-run with --force to replace the existing installation"
fi

RECORDED_BIN=
if [ "$MODE" = copy ]; then
    if RECORDED_BIN=$(detect_binary); then
        :
    else
        RECORDED_BIN=
    fi
    if [ -z "$RECORDED_BIN" ]; then
        printf 'install-skill.sh: warning: herdr-scrum binary not found.\n' >&2
        printf '  The skill will still install; build the plugin or set\n' >&2
        printf '  HERDR_SCRUM_BIN before using it.\n' >&2
    fi
fi

if [ "$DRY_RUN" -eq 1 ]; then
    if [ "$CANONICAL_READY" -eq 1 ] && [ "$FORCE" -eq 0 ]; then
        printf 'would keep canonical %s\n' "$CANONICAL_DIR"
    else
        printf 'would install %s -> %s (%s)\n' "$SKILL_SRC" "$CANONICAL_DIR" "$MODE"
    fi
    while IFS= read -r dest; do
        [ -n "$dest" ] || continue
        [ "$dest" = "$CANONICAL_DIR" ] && continue
        printf 'would link %s -> %s\n' "$dest" "$(relpath "$(dirname -- "$dest")" "$CANONICAL_DIR")"
    done <<EOF
$DESTINATIONS
EOF
    exit 0
fi

# 1. Install the single canonical bundle, unless it is already present and the
# caller did not ask for a refresh.
if [ "$CANONICAL_READY" -eq 1 ] && [ "$FORCE" -eq 0 ]; then
    printf 'canonical already present %s\n' "$CANONICAL_DIR"
else
    if [ -e "$CANONICAL_DIR" ] || [ -L "$CANONICAL_DIR" ]; then
        rm -rf -- "$CANONICAL_DIR"
    fi
    mkdir -p -- "$(dirname -- "$CANONICAL_DIR")"

    if [ "$MODE" = link ]; then
        ln -s -- "$SKILL_SRC" "$CANONICAL_DIR"
        printf 'linked canonical %s -> %s\n' "$CANONICAL_DIR" "$SKILL_SRC"
    else
        mkdir -p -- "$CANONICAL_DIR"
        cp -R -- "$SKILL_SRC/." "$CANONICAL_DIR/"
        if [ -n "$RECORDED_BIN" ]; then
            printf '%s\n' "$RECORDED_BIN" >"$CANONICAL_DIR/.herdr-scrum-bin"
        fi
        chmod +x "$CANONICAL_DIR/scripts/scrum.sh"
        printf 'installed canonical %s\n' "$CANONICAL_DIR"
    fi
fi

# 2. Link each agent-specific directory to the canonical bundle.
while IFS= read -r dest; do
    [ -n "$dest" ] || continue
    [ "$dest" = "$CANONICAL_DIR" ] && continue

    if is_linked_to_canonical "$dest"; then
        printf 'already linked %s\n' "$dest"
        continue
    fi

    if [ -e "$dest" ] || [ -L "$dest" ]; then
        rm -rf -- "$dest"
    fi
    mkdir -p -- "$(dirname -- "$dest")"
    relative=$(relpath "$(dirname -- "$dest")" "$CANONICAL_DIR")
    ln -s -- "$relative" "$dest"
    printf 'linked %s -> %s\n' "$dest" "$relative"
done <<EOF
$DESTINATIONS
EOF

printf '\nDone (%s scope, %s mode).\n' "$SCOPE" "$MODE"
printf 'Ask the agent to use the "herdr-scrum" skill, or let it match the description.\n'
