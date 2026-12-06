---
title: Registries and binary caches
description: Configure registries, pinned Git snapshots, and remote binary caches.
---

# Registries and binary caches

Dorn supports Git registries (`protocol = "git"`, `git-index/v1`),
local Dorn registries, and sparse HTTPS registries. Declare the registries your
project uses in `dorn.toml`.

## Default Git registry (`dorn-project/registry`)

Opt in to the public `dorn-project/registry` Git registry by declaring
`[registries.default]` with `protocol = "git"`:

```toml
[registries.default]
protocol = "git"

[dependencies]
miniz = "^3.1"
```

When `url` is omitted on `[registries.default]`:

- `url` defaults to `https://github.com/dorn-project/registry` (the
  registry identity recorded in `dorn.lock`).
- `index` defaults to `https://github.com/dorn-project/registry.git` (override
  with an `https://`, `ssh://`, `file://`, or project-relative path for a
  mirror).
- `ref` defaults to `refs/heads/main`.
- Unqualified dependencies (such as `miniz = "^3.1"`) resolve from
  `[registries.default]`.

### Custom Git registries and mirrors

Any registry alias can use `protocol = "git"`. Non-default aliases must set an
HTTPS `url` (the registry identity):

```toml
[registries.corp]
protocol = "git"
url = "https://packages.example.com/registry"
index = "ssh://git@mirror.example.com/registry.git"
ref = "refs/heads/main"
```

Git registries accept HTTPS, SSH, and local files or paths. Plaintext
`http://` and `git://` are not supported. `overlay` is not allowed.

### Caching, snapshot pinning, and offline replay

- Dorn caches each Git registry as a bare SHA-256 repository under
  `<cache-dir>/registry/git/<hash of identity, ref, and origin>/` using shallow
  blobless fetches (`--depth=1 --filter=blob:none`).
- Dorn validates the canonical `git-index/v1/manifest.json` and registry identity
  before accepting a head, and verifies each shard against its manifest digest.
- `dorn lock` is metadata-only (no source archives are downloaded) and records a
  `[[registry]]` snapshot (`source`, `format = 1`, `revision`,
  `manifest`) plus per-package `sha512` and `[package.provenance]` in
  `dorn.lock`. Existing locks replay their pinned snapshot so a newer
  head never silently moves a lock.
- `dorn fetch`, `dorn build`, and `dorn install` always replay the locked
  snapshot and verify BLAKE3, SHA-256, and SHA-512 before CAS import and on
  every CAS hit. With `--offline`, Dorn can replay the exact locked snapshot
  from another mirror's cache without fetching. Unpinned heads are never shared
  across origins.
- See [examples/git-registry/README.md](../examples/git-registry/README.md) for
  a runnable local SHA-256 Git registry walkthrough.
- Builds stage verified recipes and patches privately, strip the requested
  leading directories, and configure from `build.source_subdir` when set.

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

### Sparse HTTPS registries

Point `[registries.<alias>]` at an HTTPS URL serving the same index layout:

```toml
[registries.corp]
protocol = "dorn"
url = "https://packages.example.com/"
```

Metadata and ETags are cached under `<cache-dir>/registry/`. With `--offline`,
Dorn uses cached metadata and CAS-stored archives without making HTTP requests.

## Remote binary cache

Configure a read-only remote binary cache in the project or workspace root
`dorn.toml`:

```toml
[cache]
remote = "https://cache.example.com/"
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
