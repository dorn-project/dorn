---
title: dorn publish
description: "Pack and publish the project to a local registry"
---

# dorn publish

Pack and publish the project to a local registry.

## Synopsis

```sh
dorn publish [OPTIONS] --registry <REGISTRY>
```

## Options

| Option | Argument | Default | Required | Description |
| --- | --- | --- | --- | --- |
| `--registry` | `<REGISTRY>` | — | Yes | Path to an initialized local registry. |

Also accepts [global options](./index.md#global-options).

## Examples

```sh
# From a copy of the examples/c-recipe directory:
dorn --manifest-path libgreet/dorn.toml publish --registry app/registry
```

## See also

- [`dorn install`](./install.md)
- [`dorn migrate`](./migrate.md)
