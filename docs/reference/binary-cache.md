---
title: Binary cache
description: Remote cache URLs, trusted signing keys, and local cache commands.
---

# Binary cache

Dorn can reuse built artifacts from the local binary cache and an optional
signed remote cache. Put `[cache]` in the root
[`dorn.toml`](./manifest.md), or in the workspace root manifest.
Use [user configuration](./configuration.md) to select the local cache
directory.

## Cache fields

| Field in `[cache]` | Type | Default or constraint |
| --- | --- | --- |
| `remote` | URL string | Required. An HTTPS URL with a host, or a `file://` URL that resolves to a local path. No credentials, query, or fragment. |
| `trusted-keys` | Array of strings | Default: `[]`. An empty array trusts no remote entries. |

Each pin uses `ed25519:<standard Base64>`, encoding the raw 32-byte Ed25519
public key. Dorn rejects malformed and weak keys. This example uses a
public test key; substitute the public key controlled by your cache publisher:

```toml
[cache]
remote = "https://cache.example.com/dorn/"
trusted-keys = ["ed25519:11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="]
```

## Remote layout and verification

The remote uses the first two hexadecimal characters as the shard and
the remaining 62 as the filename.

| Path | Key | Contents |
| --- | --- | --- |
| `index/<2>/<62>` | Build key | BLAKE3 digest of the artifact manifest. |
| `index/<2>/<62>.sig` | Build key | Detached Ed25519 signature in standard Base64. |
| `objects/<2>/<62>` | BLAKE3 object digest | Artifact manifest or artifact file bytes. |

Dorn checks the local cache first. On a remote lookup, the signature
binds the exact relative index path and its contents. A missing,
malformed, or untrusted signature on a retrieved index produces a warning
and a cache miss. A missing remote index or required object is also a miss.
Dorn verifies object digests before adding a hit to the local index.
Transport and integrity errors, such as a failed request or a digest
mismatch, fail the operation. Offline mode bypasses the remote and
allows local reuse.

## Publishing to the remote

To publish an existing local build result, set `BUILD_KEY` to its
64-character hexadecimal build key (no `blake3:` prefix). Pass the path
to a file containing exactly 32 raw seed bytes for a key in `trusted-keys`:

```sh
dorn cache push "$BUILD_KEY" --allow-write --signing-key /secure/dorn-cache.seed
```

[`dorn cache push`](./cli/cache.md#dorn-cache-push) requires `--allow-write`
and fails in offline mode. It uploads verified objects, then the index
and its signature. Repeating a push with identical content is safe:
Dorn does not replace conflicting existing content.

## Local maintenance

| Command | Behavior |
| --- | --- |
| `dorn cache stats` | Reports the count and total bytes of unique local CAS objects. |
| `dorn cache verify` | Rehashes local CAS objects and fails if any object is corrupt. |
| `dorn cache gc` | Removes unreferenced local CAS objects and cached foreign archives whose modification times are at least 3,600 seconds (one hour) old. Recorded source roots and local binary cache references protect marked content. |
| `dorn cache gc --dry-run` | Reports what garbage collection would remove without deleting it. |

These commands use the resolved [local cache root](./configuration.md#cache-directory-layout)
and do not inspect the remote.
