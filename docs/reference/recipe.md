---
title: "Recipe: recipe.toml"
description: Source metadata, declarative build targets, install rules, and recipe steps.
---

# Recipe: recipe.toml

The `recipe` build backend reads `recipe.toml` to describe how to build and
install a package. It rejects unknown fields.

## Top-level fields

| Field | Type | Default or constraint |
| --- | --- | --- |
| `recipe` | Unsigned 32-bit integer | Required. Must be `1`. |
| `package`, `source` | Tables | Required. |
| `library`, `executable`, `install`, `step` | Arrays of tables | Default: empty arrays. |
| `target` | Map of target conditions to tables | Default: empty map. See [Target overrides](#target-overrides). |

## Package

`[package]` requires `name` (a [package name](./manifest.md#names-and-paths))
and `version` (a SemVer string).

## Source

| Field in `[source]` | Type | Default or constraint |
| --- | --- | --- |
| `url` | String | Required. Nonempty and without whitespace. A Git registry sidecar must match the release's HTTPS source URL. |
| `checksum` | [Digest string](./lockfile.md#digests-and-source-ids) | Required. BLAKE3 pin for the source archive. |
| `strip-components` | Unsigned 32-bit integer | Default: `0`. Leading archive path components to remove on extraction. |
| `patches` | Array of tables | Default: `[]`. Each entry requires a relative `path` and a BLAKE3 `checksum`. |

When the recipe is embedded in the source tree, its package name and version
must match the locked package. An embedded recipe requires
`strip-components = 0` and no patches. A [Git registry sidecar](./registries.md#git-registry-v1)
can use both: the registry verifies the sidecar against its digest and
checks the package identity, source URL, archive digest, strip count,
and ordered patch paths and digests against the release.

## Libraries and executables

`[[library]]` and `[[executable]]` use the fields below. Names must be
nonblank and unique across both arrays. Build output names must begin with
an ASCII letter or digit, use only ASCII letters, digits, `-`, `_`, `+`,
or `.`, and be valid artifact paths.

| Field | Type | Default or constraint |
| --- | --- | --- |
| `name` | String | Required. |
| `kind` | String | Libraries only; required. One of `"static"`, `"shared"`, or `"header-only"`. |
| `sources` | Array of relative path or glob strings | Default: `[]`. Dorn sorts and deduplicates source matches; an unmatched glob fails. |
| `include-dirs` | Array of relative directory strings | Default: `[]`. |
| `public-include-dirs` | Array of relative directory strings | Libraries only. Default: `[]`. |
| `defines` | Map of strings to strings | Default: empty map. Preprocessor definitions. |
| `link` | Array of strings | Default: `[]`. Each entry names a recipe library or an external library. |
| `c-standard`, `cxx-standard` | String | Libraries only; optional. |

## Install rules

Each `[[install]]` rule copies a file or directory tree.

| Field | Type | Constraint |
| --- | --- | --- |
| `from` | Relative path string | Required. Relative to the source root. |
| `to` | Relative path string | Required. Relative to the install root; must be a valid artifact path. |

Source, include, patch, and install paths use the manifest's
[relative path syntax](./manifest.md#names-and-paths), but cannot be `.`.
Dorn also checks source paths for containment within the source tree
when building.

## Steps

Each `[[step]]` runs one process.

| Field | Type | Default or constraint |
| --- | --- | --- |
| `program` | String | Required executable name or path. Must not be blank or contain control characters. |
| `args` | Array of strings | Default: `[]`. Passed directly to the program. |
| `env` | Map of strings to strings | Default: empty map. Adds or overrides step environment entries. |
| `cfg` | [Target condition](./manifest.md#target-conditions) string | Optional. If omitted, the step applies to every target. |

Dorn runs matching steps in declaration order, before the declarative
build. It passes arguments without interpreting `${...}` and supplies
[`DORN_BUILD_DIR` and `DORN_INSTALL_DIR`](./environment.md#recipe-step-variables)
as environment variables. Declaring any step makes the recipe non-hermetic
on every target, even when no step matches. Dorn rejects applicable steps
for cross-architecture builds and rejects `.bat` and `.cmd` step programs
on Windows.

Dorn tries to run steps in a sandbox. When no sandbox is available, it
rejects the step unless you pass `--allow-unsandboxed`.

## Target overrides

Use `[[target.'cfg(...)'.library]]` or
`[[target.'cfg(...)'.executable]]` to add fields to an existing target of the
same kind. Each entry requires its exact `name`. The same list and map fields
as the base target are allowed; library overrides cannot set `kind`,
`c-standard`, or `cxx-standard`. Names cannot repeat within one condition.

Dorn applies every matching condition in parsed condition order. Lists
append in declaration order, and later `defines` entries win for the same
macro. Overrides cannot create new targets.

## Example

This embedded recipe builds a static library from `src/greet.c` and copies
the public header into the install tree. The source fields describe
the package archive.

```toml
recipe = 1

[package]
name = "example/greet"
version = "1.0.0"

[source]
url = "https://example.invalid/greet-1.0.0.tar.gz"
checksum = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"

[[library]]
name = "greet"
kind = "static"
sources = ["src/greet.c"]
public-include-dirs = ["include"]

[[install]]
from = "include/greet.h"
to = "include/greet.h"
```
