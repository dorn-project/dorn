---
title: dorn migrate
description: "Import a Conan or vcpkg project, recipe, or directory of recipes without executing them"
---

# dorn migrate

Import a Conan or vcpkg project, recipe, or directory of recipes without executing them.

## Synopsis

```sh
dorn migrate [OPTIONS] <ECOSYSTEM> <PATH>
```

## Arguments

| Name | Required | Default | Description |
| --- | --- | --- | --- |
| `ECOSYSTEM` | Yes | — | Source ecosystem. Values: `conan`, `vcpkg`. |
| `PATH` | Yes | — | Path to a project manifest, recipe, or directory of recipes. |

## Options

| Option | Argument | Default | Required | Description |
| --- | --- | --- | --- | --- |
| `--out` | `<OUT>` | `.` | No | Output directory. |
| `--registry` | `<REGISTRY>` | — | No | Registry alias for imported dependencies (defaults to the ecosystem name). |
| `--map` | `<MAP>` | — | No | TOML file with custom package name mappings. |
| `--fetch` | — | `false` | No | Download recipe sources and verify their pinned checksums. |

Also accepts [global options](./index.md#global-options).

## Examples

```sh
dorn migrate conan conanfile.txt --out migrated
```

## See also

- [`dorn init`](./init.md)
- [`dorn lock`](./lock.md)
