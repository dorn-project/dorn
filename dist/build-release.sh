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

CARGO_VERSION="$(awk -F'"' '/^version[[:space:]]*=/ { print $2; exit }' "$REPO_ROOT/Cargo.toml")"
if [ -z "$VERSION" ]; then
    VERSION="$CARGO_VERSION"
elif [ "$VERSION" != "$CARGO_VERSION" ]; then
    echo "error: requested version '$VERSION' does not match Cargo.toml version '$CARGO_VERSION'" >&2
    exit 1
fi

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"

echo "Building dorn $VERSION for $TARGET..."
(cd "$REPO_ROOT" && cargo build --release --locked --target-dir "$TARGET_DIR" --target "$TARGET" -p dorn-cli)

BIN="$TARGET_DIR/$TARGET/release/dorn"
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
GNU_TAR=""
if tar --version 2>/dev/null | grep -qi "gnu tar"; then
    GNU_TAR="tar"
elif command -v gtar >/dev/null 2>&1 && gtar --version 2>/dev/null | grep -qi "gnu tar"; then
    GNU_TAR="gtar"
fi

if [ -n "$GNU_TAR" ]; then
    "$GNU_TAR" --sort=name --mtime='UTC 1970-01-01' --owner=0 --group=0 --numeric-owner \
        -C "$TMP_DIR" -cf - "$PKG" | gzip -n -9 > "$ARCHIVE"
elif command -v python3 >/dev/null 2>&1; then
    python3 - "$TMP_DIR" "$PKG" "$ARCHIVE" <<'PY'
import gzip, os, sys, tarfile

root, pkg, out = sys.argv[1], sys.argv[2], sys.argv[3]
base = os.path.join(root, pkg)
paths = []
for dirpath, dirnames, filenames in os.walk(base):
    dirnames.sort()
    filenames.sort()
    paths.append(dirpath)
    for f in filenames:
        paths.append(os.path.join(dirpath, f))

with open(out, "wb") as raw:
    with gzip.GzipFile(filename="", mode="wb", fileobj=raw, compresslevel=9, mtime=0) as gz:
        with tarfile.open(fileobj=gz, mode="w", format=tarfile.GNU_FORMAT) as tf:
            for p in paths:
                arcname = os.path.relpath(p, root)
                ti = tf.gettarinfo(p, arcname=arcname)
                ti.uid = 0
                ti.gid = 0
                ti.uname = ""
                ti.gname = ""
                ti.mtime = 0
                if ti.isfile():
                    with open(p, "rb") as fh:
                        tf.addfile(ti, fh)
                else:
                    tf.addfile(ti)
PY
else
    echo "error: GNU tar (tar/gtar) or python3 is required for deterministic archives" >&2
    exit 1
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
