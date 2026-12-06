#!/usr/bin/env sh
set -eu

# Install Dorn on Linux (x86_64, aarch64) or macOS (arm64, x86_64).
# Environment:
#   DORN_INSTALL_PREFIX  Default install prefix (default: ~/.local)
#   DORN_REPO            GitHub repository (default: dorn-project/dorn)

REPO="${DORN_REPO:-dorn-project/dorn}"
PREFIX="${DORN_INSTALL_PREFIX:-$HOME/.local}"
VERSION=""
FROM_DIR=""

while [ $# -gt 0 ]; do
    case "$1" in
        --version|--prefix|--from-dir)
            if [ -z "${2:-}" ]; then
                echo "error: $1 requires a value" >&2
                exit 1
            fi
            ;;
    esac
    case "$1" in
        --version)
            VERSION="$2"
            shift 2
            ;;
        --prefix)
            PREFIX="$2"
            shift 2
            ;;
        --from-dir)
            FROM_DIR="$2"
            shift 2
            ;;
        -h|--help)
            echo "Usage: sh install.sh [--version <vX.Y.Z|X.Y.Z>] [--prefix <dir>] [--from-dir <local-dist-dir>]"
            exit 0
            ;;
        *)
            echo "error: unknown option: $1" >&2
            exit 1
            ;;
    esac
done

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
    Linux)
        case "$ARCH" in
            x86_64|amd64) TARGET="x86_64-unknown-linux-gnu" ;;
            aarch64|arm64) TARGET="aarch64-unknown-linux-gnu" ;;
            *) echo "error: unsupported Linux architecture: $ARCH" >&2; exit 1 ;;
        esac
        ;;
    Darwin)
        if [ "$ARCH" = x86_64 ] && [ "$(sysctl -in sysctl.proc_translated)" = 1 ]; then
            ARCH=arm64
        fi
        case "$ARCH" in
            arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
            x86_64) TARGET="x86_64-apple-darwin" ;;
            *) echo "error: unsupported macOS architecture: $ARCH" >&2; exit 1 ;;
        esac
        ;;
    *)
        echo "error: unsupported OS: $OS (use install.ps1 on Windows)" >&2
        exit 1
        ;;
esac

if [ -z "$VERSION" ]; then
    if [ -n "$FROM_DIR" ]; then
        echo "error: --version is required with --from-dir" >&2
        exit 1
    fi
    release="$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest")"
    VERSION="$(printf '%s\n' "$release" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
    if [ -z "$VERSION" ]; then
        echo "error: could not determine latest release version for $REPO" >&2
        exit 1
    fi
fi

VER_NO_V="${VERSION#v}"
case "$VER_NO_V" in
    ''|*[!0-9A-Za-z.+-]*)
        echo "error: invalid release version: $VERSION" >&2
        exit 1
        ;;
esac
TAG="v$VER_NO_V"
PKG="dorn-$VER_NO_V-$TARGET"
ARCHIVE="$PKG.tar.gz"

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

if [ -n "$FROM_DIR" ]; then
    cp "$FROM_DIR/$ARCHIVE" "$TMP_DIR/$ARCHIVE"
    cp "$FROM_DIR/SHA256SUMS.txt" "$TMP_DIR/SHA256SUMS.txt"
else
    BASE_URL="https://github.com/$REPO/releases/download/$TAG"
    curl -fsSL "$BASE_URL/$ARCHIVE" -o "$TMP_DIR/$ARCHIVE"
    curl -fsSL "$BASE_URL/SHA256SUMS.txt" -o "$TMP_DIR/SHA256SUMS.txt"
fi

EXPECTED="$(awk -v file="$ARCHIVE" '$2 == file { print $1 }' "$TMP_DIR/SHA256SUMS.txt")"
if [ -z "$EXPECTED" ]; then
    echo "error: $ARCHIVE not found in SHA256SUMS.txt" >&2
    exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
    ACTUAL="$(sha256sum < "$TMP_DIR/$ARCHIVE")"
elif command -v shasum >/dev/null 2>&1; then
    ACTUAL="$(shasum -a 256 < "$TMP_DIR/$ARCHIVE")"
else
    echo "error: sha256sum or shasum is required to verify the download" >&2
    exit 1
fi
ACTUAL="${ACTUAL%% *}"

if [ "$EXPECTED" != "$ACTUAL" ]; then
    echo "error: checksum mismatch for $ARCHIVE (expected $EXPECTED, got $ACTUAL)" >&2
    exit 1
fi

tar -xzf "$TMP_DIR/$ARCHIVE" -C "$TMP_DIR"
mkdir -p "$PREFIX/bin"
install -m 0755 "$TMP_DIR/$PKG/dorn" "$PREFIX/bin/dorn"

echo "Installed dorn $VER_NO_V ($TARGET) to $PREFIX/bin/dorn"
case ":${PATH:-}:" in
    *":$PREFIX/bin:"*) ;;
    *) echo "Add $PREFIX/bin to your PATH to run 'dorn'." ;;
esac
