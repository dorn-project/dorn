# Registries and binary caches

Dorn supports signed Git registries (`protocol = "git"`, `git-index/v1`),
local Dorn registries, and sparse HTTPS registries. Declare the registries your
project uses in `dorn.toml`.

## Default Git registry (`dorn-project/registry`)

Opt in to the public `dorn-project/registry` Git registry by declaring
`[registries.default]` with `protocol = "git"`:

```toml
[registries.default]
protocol = "git"

[dependencies]
"demo/hello" = "^1.0"
```

When `url` is omitted on `[registries.default]`:

- `url` defaults to `https://github.com/dorn-project/registry` (the signed
  registry identity recorded in `dorn.lock`).
- `index` defaults to `https://github.com/dorn-project/registry.git` (override
  with an `https://`, `ssh://`, `file://`, or project-relative path for a
  mirror).
- `ref` defaults to `refs/heads/main`.
- `trusted-keys` defaults to Dorn's compiled-in trust root for
  `https://github.com/dorn-project/registry` (currently the staging signing key
  until the first public release). Setting `trusted-keys` explicitly replaces
  the compiled-in key list.
- Unqualified dependencies (such as `"demo/hello" = "^1.0"`) resolve from
  `[registries.default]`.

### Custom Git registries and mirrors

Any registry alias can use `protocol = "git"`. Non-default aliases must set an
HTTPS `url` (the signed registry identity) and explicit `trusted-keys`:

```toml
[registries.corp]
protocol = "git"
url = "https://packages.example.com/registry"
index = "ssh://git@mirror.example.com/registry.git"
ref = "refs/heads/main"
minimum-sequence = 1
trusted-keys = ["ed25519:<base64-public-key>"]
```

`overlay` is not allowed on Git registries.

### Caching, snapshot pinning, and offline replay

- Dorn caches each Git registry as a bare SHA-256 repository under
  `<cache-dir>/registry/git/<blake3(identity NUL ref)>/` using shallow
  blobless fetches (`--depth=1 --filter=blob:none`).
- Only snapshots whose canonical `git-index/v1/manifest.json` passes Ed25519
  verification, expiry checks, `minimum-sequence`, and monotonic checkpoint
  checks are promoted. Lower sequences or a different manifest digest at the
  same sequence are rejected.
- `dorn lock` is metadata-only (no source archives are downloaded) and records a
  `[[registry]]` snapshot (`source`, `format = 1`, `revision`, `sequence`,
  `manifest`) plus per-package `sha512` and `[package.provenance]` in
  `dorn.lock`. Existing locks replay their pinned snapshot so a newer signed
  head never silently moves a lock.
- `dorn fetch`, `dorn build`, and `dorn install` always replay the locked
  snapshot and verify BLAKE3, SHA-256, and SHA-512 before CAS import and on
  every CAS hit. With `--offline`, Dorn replays cached snapshots without
  fetching.
- See [examples/git-registry/README.md](../examples/git-registry/README.md) for
  a runnable local SHA-256 Git registry walkthrough.
- **Current limitation:** building Git registry releases that require recipe or
  patch sidecars, or `strip_components != 1`, fails explicitly until sidecar
  staging is implemented.

## Local and sparse TOML registry v1

A local registry directory contains `config.toml`, `index/`, and `archives/`:

```toml
# registry/config.toml
index = 1
protocol = "dorn"
url = "https://example.invalid/"
```

Reference it from a consumer's `dorn.toml` (project-relative paths must not
contain `..`; use a `file://` URL for registries outside the project):

```toml
[registries.local]
protocol = "dorn"
url = "https://example.invalid/"
index = "registry"
```

### Publishing to a local registry

Pack and publish a project into an initialized local registry outside the
project directory:

```sh
dorn --manifest-path libgreet/dorn.toml publish --registry app/registry
```

Pass `--signing-key <32-byte-seed-file>` to write a detached Ed25519
`.toml.sig` signature over the exact index bytes.

### Sparse HTTPS registries

Point `[registries.<alias>]` at an HTTPS URL serving the same index layout:

```toml
[registries.corp]
protocol = "dorn"
url = "https://packages.example.com/"
trusted-keys = ["ed25519:<base64-public-key>"]
```

Metadata and ETags are cached under `<cache-dir>/registry/`. With `--offline`,
Dorn uses cached metadata and CAS-stored archives without making HTTP requests.

### Trust pinning

Keys advertised inside a registry's `config.toml` are **not** trusted
automatically. Pin public keys out of band in `trusted-keys` in `dorn.toml`.
When `trusted-keys` is set, every index file must have a valid adjacent
`.toml.sig` verified with strict Ed25519 verification against one of the pinned
keys. Multiple keys may be listed during key rotation.

## Git registry v1

The [Git registry specification](https://github.com/dorn-project/registry/blob/main/SPEC.md)
defines signed snapshots under `git-index/v1/`. This is a separate format from
the local/sparse TOML index above. `dorn-index` maintains and verifies Git
snapshots; the `dorn` CLI does not yet fetch them.

## Remote binary cache

Configure a read-only remote binary cache in the project or workspace root
`dorn.toml`:

```toml
[cache]
remote = "https://cache.example.com/"
trusted-keys = ["ed25519:<base64-public-key>"]
```

On a local cache miss, Dorn checks the remote cache and imports artifacts only
when the detached signature binds the digest to the build key using a pinned
key, and every blob matches its expected BLAKE3 digest. Unsigned or untrusted
remote entries warn and fall back to a local build. Offline mode skips remote
caches.

To publish a locally built artifact key to a remote cache:

```sh
dorn cache push <build-key> --allow-write --signing-key <seed-file>
```

## Cache maintenance

```sh
dorn cache gc --dry-run   # preview reclaimable CAS bytes
dorn cache gc             # remove unreferenced objects older than 1 hour
dorn cache verify         # rehash all CAS objects and report corruption
```
