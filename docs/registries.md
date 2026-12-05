# Registries and binary caches

Dorn has no built-in public default registry yet. Declare the registries your
project uses in `dorn.toml`.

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
