---
title: dorn build
description: "Build the project's locked dependencies"
---

# dorn build

Build the project's locked dependencies.

## Synopsis

```sh
dorn build [OPTIONS]
```

## Options

| Option | Argument | Default | Required | Description |
| --- | --- | --- | --- | --- |
| `--profile` | `<PROFILE>` | `release` | No | Build profile. Values: `release`, `debug`. |
| `--compile-commands` | — | `false` | No | Export compiler commands, consumer flags and CMake presets under .dorn/targets/&lt;target&gt;. |

Also accepts [global options](./index.md#global-options).

## Examples

```sh
dorn build --profile debug --compile-commands
```

## See also

- [`dorn fetch`](./fetch.md)
- [`dorn install`](./install.md)
