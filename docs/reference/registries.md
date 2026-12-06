---
title: Registry configuration and formats
description: Git, local, sparse, Conan, and vcpkg registry settings and metadata.
---

# Registry configuration and formats

Configure registry aliases in [`dorn.toml`](./manifest.md). Set
`registry = "<alias>"` on a dependency to use a named registry; dependencies
without an explicit source use the `default` alias.

## Registry fields

| Field in `[registries.<alias>]` | Type | Default or constraint |
| --- | --- | --- |
| `protocol` | String | Default: `"dorn"`. Also accepts `"git"`, `"conan"`, and `"vcpkg"`. |
| `url` | String | Registry identity. Required except for the default Git registry. With no `index`, this can also locate the registry. |
| `index` | String | Optional fetch location, separate from identity. Defaults to `url` except for the official default Git location. Relative locations resolve from the declaring project. |
| `overlay` | Relative directory string | Optional. Conan and vcpkg only. Points to a local Dorn registry of reviewed replacements. |
| `ref` | String | Git only. Default: `"refs/heads/main"`. Must start with `refs/` and cannot contain `..`. |

Dorn reserves `default`: only `protocol = "git"` can redefine it. Without a
definition, the implicit identity is `https://index.dorn.invalid/`.

## Git registry

[`dorn init`](./cli/init.md) writes this configuration for the official registry:

```toml
[registries.default]
protocol = "git"
```

It resolves to identity `https://github.com/dorn-project/registry`, fetch
location `https://github.com/dorn-project/registry.git`, and Git ref
`refs/heads/main`. A named Git registry requires an HTTPS identity `url`.
The Git fetch location can be an HTTPS, SSH, or `file://` URL, or a
project-relative directory. Git registries do not accept `overlay`.

This configuration fetches from a local mirror while retaining the
registry's HTTPS identity:

```toml
[registries.sdk]
protocol = "git"
url = "https://registry.example.com/sdk"
index = "mirrors/sdk"
ref = "refs/heads/stable"
```

The snapshot's identity must match `url`. Dorn uses SHA-256 Git repositories
and caches them under `registry/git/`. [`dorn.lock`](./lockfile.md#registry-snapshots)
records the identity, commit, and snapshot digest, not the fetch location
or ref. Commands that consume the lockfile use the pinned snapshot.

## Local and sparse Dorn v1

For `protocol = "dorn"`, a directory or `file://` URL selects a local
registry. An HTTPS location selects a sparse registry. Sparse registry base
URLs cannot include credentials, a query, or a fragment.

Both formats use a `config.toml` at the registry root. All three fields
are required:

```toml
index = 1
protocol = "dorn"
url = "https://registry.example.com/libs/"
```

The `index` field in this file is an unsigned 32-bit format version, not a
fetch location. The `url` string identifies the registry. For sparse
registries and local registries with an explicit `index` location, the
identity in `config.toml` must match the project configuration. A local
registry without an explicit `index` can supply its identity from
`config.toml`.

Each package has an `index/<name>.toml` file with a required `version`
array. Namespaced package names create nested paths. Versions must be
unique; Dorn sorts them by SemVer on read.

| Field in `[[version]]` | Type | Default or constraint |
| --- | --- | --- |
| `version` | SemVer string | Required. |
| `checksum` | [Digest string](./lockfile.md#digests-and-source-ids) | Required archive BLAKE3 pin. |
| `archive` | String | Required relative archive path. Sparse registries also accept absolute HTTPS archive URLs. |
| `sha256` | String | Optional. Exactly 64 hexadecimal characters, either case. |
| `language` | String | Optional. |
| `yanked` | Boolean | Default: `false`. |
| `dependency` | Array of tables | Default: `[]`. |
| `features` | Map of strings to string arrays | Default: empty map. |
| `build` | Table | `backend` is a string (default: `"cmake"`); `options` maps strings to strings (default: empty map). |

Relative archive paths follow the
[relative path rules](./manifest.md#names-and-paths), exclude `.` and
the characters `<`, `>`, `"`, `|`, `?`, and `*`, and cannot have a
segment ending in a dot or space. Sparse relative paths also exclude
`%`, `#`, and whitespace.

| Field in `[[version.dependency]]` | Type | Default or constraint |
| --- | --- | --- |
| `name` | Package name | Required. |
| `req` | SemVer requirement string | Required. |
| `source` | [Source ID string](./lockfile.md#digests-and-source-ids) | Optional. Defaults to the current registry. |
| `cfg` | [Target condition](./manifest.md#target-conditions) string | Optional. |
| `features` | Array of strings | Default: `[]`. |
| `optional` | Boolean | Default: `false`. |
| `default-features` | Boolean | Default: `true`. |

[`dorn publish --registry <REGISTRY>`](./cli/publish.md) writes an archive
and version entry to an initialized local registry outside the project
directory. It does not publish to a sparse or Git registry.

## Git registry v1

Dorn requires canonical JSON: compact encoding, recursively sorted object
keys, and a trailing newline. A snapshot contains these files:

| Path | Fields |
| --- | --- |
| `git-index/v1/manifest.json` | `schema` (unsigned 32-bit integer, `1`), `registry` (HTTPS identity string), and `packages` (map from package names to BLAKE3 shard digests). |
| `git-index/v1/packages/<name>.json` | `schema` (unsigned 32-bit integer, `1`), `name` (package name), and `versions` (nonempty release array, strictly sorted by rendered version string). |

Dorn verifies the shard digest against the snapshot manifest and checks
that the shard name matches the requested package. Each release requires
`version` (SemVer string), `yanked` (boolean), and the fields below.
Unless noted otherwise, absent optional values serialize as `null`.

| Release field | Contents |
| --- | --- |
| `metadata` | `license` (SPDX expression), optional `homepage` (HTTP or HTTPS URL), and optional `language` (nonempty string with no control characters). |
| `source` | `url` (HTTPS archive URL), `blake3` (digest string), `strip_components` (unsigned 32-bit integer), and at least one of `sha256` or `sha512` (64 or 128 lowercase hexadecimal characters, respectively). |
| `dependencies` | Array of objects with `name` (package name), `req` (SemVer requirement string), optional `source` (registry Source ID), optional `cfg` (target condition string), `features` (string array), and booleans `optional` and `default_features`. |
| `features` | Map from feature names to arrays of implication strings. |
| `build` | `backend` (`autotools`, `cmake`, `meson`, `msbuild`, or `recipe`), `options` (map of strings to strings), `recipe` (digest required exactly for the `recipe` backend), `patches` (array of up to 9,999 digests), and optional `source_subdir` (normalized relative directory, omitted when absent). |
| `provenance` | `ecosystem`, `status`, and the upstream fields described below. |

Dependencies must be strictly sorted by `(name, rendered source, rendered cfg)`.
Dependency feature arrays and feature implication arrays must be sorted
without duplicates. Feature names are nonempty and contain only ASCII
letters, digits, hyphens, or underscores. Each implication must be a
declared feature, `default`, or `dep:<name>` for an optional dependency.
Build option names must be nonempty and contain no control characters;
option values must not contain a NUL character.

The `provenance.status` string is one of:

| Status | Required provenance |
| --- | --- |
| `native` | `ecosystem = "dorn"` with no upstream or importer fields. |
| `verified` | A non-Dorn, unnamespaced ecosystem name, plus `upstream_url` (HTTP or HTTPS), `upstream_ref` and `upstream_revision` (nonempty strings without whitespace or control characters), and `importer_version` (SemVer string). |

Sidecar paths, relative to the Git repository root, are
`packages/<name>/v-<blake3>/recipe.toml` and
`packages/<name>/v-<blake3>/patches/0001.patch` (then `0002.patch`, and so on).
The version directory suffix is the unprefixed BLAKE3 hex digest of
the rendered version string. Dorn verifies sidecar bytes against the
release's pins and checks [recipe metadata](./recipe.md#source) against
the release.

This canonical snapshot manifest describes a registry with no packages yet:

```json
{"packages":{},"registry":"https://registry.example.com/sdk","schema":1}
```

## Foreign registry adapters

Use `protocol = "conan"` for a Conan index or `protocol = "vcpkg"` for a
vcpkg index. Their fetch locations can be local directories, `file://` URLs,
or HTTPS URLs. An optional `overlay` selects a local Dorn registry of
reviewed replacements. `ref` is not accepted for these protocols.
