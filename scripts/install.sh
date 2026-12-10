#!/bin/sh
# Install a prebuilt herdr-scrum binary into this plugin checkout.
#
# Usage:
#   ./scripts/install.sh [--version v0.1.0] [--to PATH] [--force]
#
# The binary is downloaded from GitHub Releases, verified with SHA-256 and
# placed at target/release/herdr-scrum by default, which is the path the
# Herdr plugin manifest uses. Run `herdr plugin link <checkout>` afterwards.

set -eu

REPO="${HERDR_SCRUM_REPO:-maybewaityou/herdr-scrum}"
VERSION="latest"
DEST=""
FORCE=0

usage() {
  cat <<'EOF'
Usage: scripts/install.sh [options]

  --version VERSION  Release tag to install (default: latest)
  --to PATH          Destination file (default: <checkout>/target/release/herdr-scrum)
  --force            Overwrite an existing binary
  -h, --help         Show this help

Environment:
  HERDR_SCRUM_REPO   GitHub owner/repo (default: maybewaityou/herdr-scrum)
  HERDR_SCRUM_VERSION  Same as --version
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --version)
      VERSION="${2:?--version needs a value}"
      shift 2
      ;;
    --to)
      DEST="${2:?--to needs a value}"
      shift 2
      ;;
    --force)
      FORCE=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [ -n "${HERDR_SCRUM_VERSION:-}" ]; then
  VERSION="$HERDR_SCRUM_VERSION"
fi

os="$(uname -s)"
arch="$(uname -m)"

case "$os" in
  Darwin)
    case "$arch" in
      arm64) target="aarch64-apple-darwin" ;;
      x86_64) target="x86_64-apple-darwin" ;;
      *) echo "unsupported macOS architecture: $arch" >&2; exit 1 ;;
    esac
    ;;
  Linux)
    case "$arch" in
      x86_64) target="x86_64-unknown-linux-gnu" ;;
      *)
        echo "no prebuilt binary for Linux $arch; run 'cargo build --release' instead" >&2
        exit 1
        ;;
    esac
    ;;
  *)
    echo "unsupported OS: $os (macOS or Linux required)" >&2
    exit 1
    ;;
esac

script_dir="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
checkout="$(CDPATH= cd -- "$script_dir/.." && pwd)"
if [ -z "$DEST" ]; then
  DEST="$checkout/target/release/herdr-scrum"
fi

asset="herdr-scrum-$target.tar.gz"
if [ "$VERSION" = "latest" ]; then
  base="https://github.com/$REPO/releases/latest/download"
else
  base="https://github.com/$REPO/releases/download/$VERSION"
fi

tmpdir="$(mktemp -d "${TMPDIR:-/tmp}/herdr-scrum.XXXXXX")"
trap 'rm -rf "$tmpdir"' EXIT INT TERM

echo "downloading $asset ($VERSION)…" >&2
curl -fsSL -o "$tmpdir/$asset" "$base/$asset"
curl -fsSL -o "$tmpdir/$asset.sha256" "$base/$asset.sha256"

expected="$(awk '{print $1}' "$tmpdir/$asset.sha256")"
if [ -z "$expected" ]; then
  echo "could not read the checksum file" >&2
  exit 1
fi
if command -v sha256sum >/dev/null 2>&1; then
  actual="$(sha256sum "$tmpdir/$asset" | awk '{print $1}')"
else
  actual="$(shasum -a 256 "$tmpdir/$asset" | awk '{print $1}')"
fi
if [ "$expected" != "$actual" ]; then
  echo "checksum mismatch: expected $expected, got $actual" >&2
  exit 1
fi

tar -xzf "$tmpdir/$asset" -C "$tmpdir"
if [ ! -f "$tmpdir/herdr-scrum" ]; then
  echo "archive did not contain herdr-scrum" >&2
  exit 1
fi
if [ -e "$DEST" ] && [ "$FORCE" -ne 1 ]; then
  echo "$DEST already exists; pass --force to overwrite" >&2
  exit 1
fi

mkdir -p "$(dirname -- "$DEST")"
install -m 755 "$tmpdir/herdr-scrum" "$DEST"
echo "installed $DEST" >&2
echo "run: herdr plugin link \"$checkout\"" >&2
