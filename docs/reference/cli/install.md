---
title: dorn install
description: "Resolve dependencies if needed and materialize package artifacts"
---

# dorn install

Resolve dependencies if needed and materialize package artifacts.

## Synopsis

```sh
dorn install [OPTIONS]
```

## Options

| Option | Argument | Default | Required | Description |
| --- | --- | --- | --- | --- |
| `--prefix` | `<PREFIX>` | — | No | Absolute destination (default: .dorn/prefix for host, .dorn/targets/&lt;target&gt;/prefix otherwise). |
| `--profile` | `<PROFILE>` | `release` | No | Build profile. Values: `release`, `debug`. |
| `--verify` | — | `false` | No | Verify installed files against their receipts without building. |

Also accepts [global options](./index.md#global-options).

## Examples

```sh
dorn install --profile release
dorn install --verify
```

## See also

- [`dorn build`](./build.md)
- [`dorn uninstall`](./uninstall.md)
