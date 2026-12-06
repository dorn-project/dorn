---
title: "Manifest: dorn.toml"
description: Project metadata, dependencies, target conditions, and workspace settings.
---

# Manifest: dorn.toml

Dorn reads `dorn.toml` for project metadata and dependency requirements.
Run [`dorn lock`](./cli/lock.md) to resolve those requirements into [`dorn.lock`](./lockfile.md).
The manifest rejects unknown fields.

## Package

`[package]` is required except at a virtual workspace root.

| Field | Type | Default or constraint |
| --- | --- | --- |
| `name` | Package name | Required. See [Names and paths](#names-and-paths). |
| `version` | SemVer string | Required. |
| `description`, `license` | String | Optional. |
| `c-standard`, `cxx-standard` | String | Optional. |
| `targets` | Array of target triples | Defaults to the six targets below. An explicit array must contain at least one target. |
| `include`, `exclude` | Array of glob strings | Default: empty arrays. [`dorn publish`](./cli/publish.md) applies these to the package's archive selection. |

The default Tier 1 targets are `x86_64-linux-gnu`, `aarch64-linux-gnu`,
`x86_64-macos`, `aarch64-macos`, `x86_64-windows-msvc`, and
`aarch64-windows-msvc`.

## Dependencies

In `[dependencies]`, each key is a package name. The value is either a SemVer
requirement string for the default registry or a table with these fields:

| Field | Type | Default or constraint |
| --- | --- | --- |
| `version` | SemVer requirement string | Required for registry dependencies; defaults to `"*"` for Git and path dependencies. |
| `registry` | String | Optional. Must name a configured registry alias. |
| `git` | String | Optional Git URL. Requires `rev`. Neither may be empty or contain whitespace or control characters. |
| `rev` | String | Required with `git`. Must not contain `#`. |
| `path` | Relative path string | Optional. Relative to the declaring project. |
| `features` | Array of strings | Default: `[]`. Requests features from the dependency. |
| `optional` | Boolean | Default: `false`. |
| `default-features` | Boolean | Default: `true`. |

Choose at most one source: `registry`, `git` with `rev`, or `path`. If you
omit all source fields, Dorn uses the default registry. The dependency
map defaults to empty.

## Target conditions

Use `[target.'cfg(...)'.dependencies]` for dependencies that apply only when
the condition matches. The entries use the same schema as `[dependencies]`.
Use the full quoted `cfg(...)` key, not a target triple. Dorn rejects duplicate
parsed conditions in the manifest.

| Predicate | Accepted form or values |
| --- | --- |
| `all`, `any`, `not` | Combine predicates, for example `cfg(all(unix, not(target_os = "macos")))`. `not` takes one predicate. |
| `unix`, `windows` | Bare predicates. Bare `linux` and `macos` are not valid. |
| `target_arch` | `"x86_64"`, `"aarch64"` |
| `target_os` | `"linux"`, `"macos"`, `"windows"` |
| `target_env` | `"gnu"`, `"musl"`, `"msvc"`, `"mingw"`, `""` |
| `target_family` | `"unix"`, `"windows"` |

## Features

`[features]` maps feature names to arrays of strings naming what each
feature enables. The map defaults to empty. Use `default` for the default
feature and `dep:<package>` to enable an optional dependency. Dorn checks
feature implications during resolution, not when it parses the manifest.

## Registries

Each `[registries.<alias>]` table selects a registry. See
[Registry configuration](./registries.md) for transport and identity rules.

| Field | Type | Default or constraint |
| --- | --- | --- |
| `protocol` | String | Default: `"dorn"`. Also accepts `"git"`, `"conan"`, and `"vcpkg"`. |
| `url` | String | Required except for `[registries.default]` with `protocol = "git"`. |
| `index` | String | Optional fetch location. |
| `overlay` | Relative path string | Optional; Conan and vcpkg only. |
| `ref` | String | Git only. Default: `"refs/heads/main"`. |

## Binary cache

`[cache]` is optional and applies at the project or workspace root. See
[Binary cache](./binary-cache.md) for URL validation and key configuration.

| Field | Type | Default or constraint |
| --- | --- | --- |
| `remote` | URL string | Required when the table is present. |
| `trusted-keys` | Array of strings | Default: `[]`. Each entry is an Ed25519 public-key pin. |

## Build

`[build]` is optional. It declares build metadata for local publishing.

| Field | Type | Default or constraint |
| --- | --- | --- |
| `backend` | String | Required when the table is present: `"cmake"`, `"meson"`, `"autotools"`, `"recipe"`, `"msbuild"`, or `"dorn-native"`. Local publish records `"dorn-native"` as `"recipe"`. |
| `options` | Map of strings to strings | Default: empty map. Backend-specific options. |

## Workspace

`[workspace]` has one required field, `members`, an array of exact relative
directory paths. Dorn looks for `dorn.toml` in each directory and does not
expand globs. It rejects `.`, duplicate members after resolving paths,
members outside the root directory, nested workspaces, and workspaces with
no packages.

- A package workspace root has both `[package]` and `[workspace]` and counts
  as a member without being listed.
- A virtual workspace root has no `[package]` and can contain only
  `[workspace]` and an optional `[cache]`.

## Names and paths

- A package name has one to four slash-separated segments. Each segment
  starts with a lowercase ASCII letter, contains at most 64 bytes, and
  contains only lowercase ASCII letters, digits, hyphens, and underscores.
  The reserved segments are `con`, `prn`, `aux`, `nul`, `com1`–`com9`, and
  `lpt1`–`lpt9`.
- A relative source path uses `/` separators. It cannot contain a backslash,
  colon, control character, or empty, `.`, or `..` segment. The full path
  `.` is a special case that denotes the project itself where permitted.
- A target triple uses `arch-os` or `arch-os-env`, with nonempty
  components containing lowercase ASCII letters, digits, or underscores.

## Examples

This project resolves zlib from the official Git registry and adds a
dependency for Windows:

```toml
[package]
name = "example/collector"
version = "0.1.0"

[registries.default]
protocol = "git"

[dependencies]
zlib = "1.4"

[target.'cfg(windows)'.dependencies]
miniz = { version = "3.1", default-features = false }
```

This virtual workspace root lists one member:

```toml
[workspace]
members = ["apps/collector"]
```

The member at `apps/collector/dorn.toml` declares its own package:

```toml
[package]
name = "example/collector"
version = "0.1.0"
```
