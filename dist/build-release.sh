#!/usr/bin/env bash
set -euo pipefail

# Build a reproducible Dorn release archive, SHA256SUMS.txt, and run a smoke test.
# Usage: ./dist/build-release.sh [--target <triple>] [--version <semver>] [--out-dir <dir>]

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TARGET=""
VERSION=""
OUT_DIR="$REPO_ROOT/target/dist"

while [ $# -gt 0 ]; do
    case "$1" in
        --target)
            TARGET="$2"
            shift 2
            ;;
        --version)
            VERSION="$2"
            shift 2
            ;;
        --out-dir)
            OUT_DIR="$2"
            shift 2
            ;;
        -h|--help)
            sed -n '3,5p' "$0" | sed 's/^# //'
            exit 0
            ;;
        *)
            echo "unknown option: $1" >&2
            exit 1
            ;;
    esac
done

if [ -z "$TARGET" ]; then
    TARGET="$(rustc -vV | awk '/^host:/ { print $2 }')"
fi

if [ -z "$VERSION" ]; then
    VERSION="$(awk -F'"' '/^version[[:space:]]*=/ { print $2; exit }' "$REPO_ROOT/Cargo.toml")"
fi

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

echo "Building dorn $VERSION for $TARGET..."
(cd "$REPO_ROOT" && cargo build --release --locked --target "$TARGET" -p dorn-cli)

BIN="$REPO_ROOT/target/$TARGET/release/dorn"
if [ ! -x "$BIN" ]; then
    echo "expected binary not found: $BIN" >&2
    exit 1
fi

HOST_TARGET="$(rustc -vV | awk '/^host:/ { print $2 }')"
PKG="dorn-$VERSION-$TARGET"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

STAGE="$TMP_DIR/$PKG"
mkdir -p "$STAGE/completions"
cp "$BIN" "$STAGE/dorn"
chmod 0755 "$STAGE/dorn"
cp "$REPO_ROOT/LICENSE-MIT" "$REPO_ROOT/LICENSE-APACHE" "$REPO_ROOT/README.md" "$STAGE/"

if [ "$TARGET" = "$HOST_TARGET" ]; then
    "$BIN" completions bash > "$STAGE/completions/dorn.bash"
    "$BIN" completions zsh > "$STAGE/completions/dorn.zsh"
    "$BIN" completions fish > "$STAGE/completions/dorn.fish"
    "$BIN" completions powershell > "$STAGE/completions/dorn.ps1"
    "$BIN" completions elvish > "$STAGE/completions/dorn.elv"
fi

ARCHIVE="$OUT_DIR/$PKG.tar.gz"
if tar --version 2>/dev/null | grep -qi "gnu tar"; then
    tar --sort=name --mtime='UTC 1970-01-01' --owner=0 --group=0 --numeric-owner \
        -C "$TMP_DIR" -cf - "$PKG" | gzip -n -9 > "$ARCHIVE"
else
    COPYFILE_DISABLE=1 tar -C "$TMP_DIR" -cf - "$PKG" | gzip -n -9 > "$ARCHIVE"
fi

if command -v sha256sum >/dev/null 2>&1; then
    (cd "$OUT_DIR" && sha256sum "$PKG.tar.gz" > "$PKG.tar.gz.sha256" && sha256sum dorn-*.tar.gz 2>/dev/null | sort -k2 > SHA256SUMS.txt)
    (cd "$OUT_DIR" && sha256sum -c "$PKG.tar.gz.sha256")
elif command -v shasum >/dev/null 2>&1; then
    (cd "$OUT_DIR" && shasum -a 256 "$PKG.tar.gz" > "$PKG.tar.gz.sha256" && shasum -a 256 dorn-*.tar.gz 2>/dev/null | sort -k2 > SHA256SUMS.txt)
    (cd "$OUT_DIR" && shasum -a 256 -c "$PKG.tar.gz.sha256")
else
    echo "neither sha256sum nor shasum found" >&2
    exit 1
fi

if [ -n "${DORN_SIGN_CMD:-}" ]; then
    echo "Signing $ARCHIVE with DORN_SIGN_CMD..."
    $DORN_SIGN_CMD "$ARCHIVE"
fi

if [ "$TARGET" = "$HOST_TARGET" ]; then
    VERIFY_DIR="$TMP_DIR/verify"
    mkdir -p "$VERIFY_DIR"
    tar -xzf "$ARCHIVE" -C "$VERIFY_DIR"
    "$VERIFY_DIR/$PKG/dorn" --version
    "$VERIFY_DIR/$PKG/dorn" --help >/dev/null
    "$VERIFY_DIR/$PKG/dorn" config --json >/dev/null
    echo "Smoke test passed for $PKG"
fi

echo "Release artifact ready: $ARCHIVE"
