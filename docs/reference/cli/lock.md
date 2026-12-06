---
title: dorn lock
description: "Resolve and lock dependencies"
---

# dorn lock

Resolve and lock dependencies.

## Synopsis

```sh
dorn lock [OPTIONS]
```

## Options

| Option | Argument | Default | Required | Description |
| --- | --- | --- | --- | --- |
| `--locked` | — | `false` | No | Fail if the lockfile is missing or would need to change. |

Also accepts [global options](./index.md#global-options).

## Examples

```sh
dorn lock
dorn lock --locked
```

## See also

- [`dorn fetch`](./fetch.md)
- [`dorn sbom`](./sbom.md)
