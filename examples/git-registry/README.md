# Git registry (v1) locking and offline replay

This example creates a local signed SHA-256 Git registry (`git-index/v1`),
configures it as `[registries.default]` with `protocol = "git"`, locks an
unqualified dependency without downloading any source archive, replays the
locked snapshot offline, and exports a CycloneDX 1.5 SBOM with SHA-512 and
license metadata.

From this directory, with `dorn` and `dorn-index` on `PATH` (or built via
`cargo build --bin dorn --bin dorn-index` from the workspace root):

```sh
# 1. Generate a throwaway Ed25519 signing keypair and build a signed SHA-256 Git registry
rm -rf registry-repo signing.key signing.pub dorn.lock .dorn
dorn-index keygen --key signing.key --public-key signing.pub

git init --object-format=sha256 -b main registry-repo
mkdir -p registry-repo/packages/demo/hello
cp packages/demo/hello/index.json registry-repo/packages/demo/hello/index.json

NOW=$(date +%s)
dorn-index build \
  --root registry-repo \
  --registry https://example.invalid/registry \
  --sequence 1 \
  --issued-at "$((NOW - 60))" \
  --expires-at "$((NOW + 86400))"
dorn-index sign --root registry-repo --key signing.key
dorn-index verify \
  --root registry-repo \
  --registry https://example.invalid/registry \
  --trusted-key signing.pub
PIN=$(cat signing.pub)

git -C registry-repo add -A
git -C registry-repo -c user.name=dorn-example -c user.email=example@dorn.invalid \
  commit -m "initial signed snapshot"

# 2. Configure [registries.default] pointing at the local Git registry
cat > dorn.toml <<EOF
[package]
name = "git-registry-example"
version = "0.1.0"
targets = ["x86_64-linux-gnu", "aarch64-linux-gnu", "aarch64-macos", "x86_64-windows-msvc"]

[registries.default]
protocol = "git"
url = "https://example.invalid/registry"
index = "registry-repo"
trusted-keys = ["$PIN"]

[dependencies]
"demo/hello" = "^1.0"
EOF

# 3. Lock metadata-only (isolated cache), replay offline, and export CycloneDX SBOM
dorn --cache-dir "$PWD/.dorn/cache" lock
dorn --cache-dir "$PWD/.dorn/cache" lock --offline --locked
dorn --cache-dir "$PWD/.dorn/cache" sbom --offline --target x86_64-linux-gnu
```

## Live `dorn-project/registry` quickstart (network + C/C++ toolchain + CMake)

To lock, build, install, and replay offline directly from the public
`https://github.com/dorn-project/registry.git` registry (omitting `url`,
`index`, and `trusted-keys` so Dorn uses the compiled-in trust root):

```sh
mkdir -p /tmp/dorn-live-example && cd /tmp/dorn-live-example
cat > dorn.toml <<'EOF'
[package]
name = "live-git-registry-example"
version = "0.1.0"
targets = ["x86_64-linux-gnu", "aarch64-linux-gnu", "aarch64-macos", "x86_64-windows-msvc"]

[registries.default]
protocol = "git"

[dependencies]
miniz = "^3.1"
EOF

dorn lock
dorn build
dorn install
dorn install --verify
dorn lock --offline --locked
dorn build --offline
dorn sbom --offline --target x86_64-linux-gnu
```

That selects `https://github.com/dorn-project/registry`
(`index = "https://github.com/dorn-project/registry.git"`,
`ref = "refs/heads/main"`) and verifies snapshots against Dorn's compiled-in
trust root.

The local walkthrough above demonstrates signed Git registry resolution,
snapshot pinning (`[[registry]]` in `dorn.lock`), offline replay, and SBOM
export without network access or a C/C++ compiler.
