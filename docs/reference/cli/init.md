---
title: dorn init
description: "Create a project manifest"
---

# dorn init

Create a project manifest.

## Synopsis

```sh
dorn init [OPTIONS] [PATH]
```

## Arguments

| Name | Required | Default | Description |
| --- | --- | --- | --- |
| `PATH` | No | `.` | Directory in which to create dorn.toml. |

Also accepts [global options](./index.md#global-options).

## Examples

```sh
dorn init my-project
```

## See also

- [`dorn lock`](./lock.md)
- [`dorn config`](./config.md)
