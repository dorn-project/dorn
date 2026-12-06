---
title: dorn sbom
description: "Export the selected locked dependency graph"
---

# dorn sbom

Export the selected locked dependency graph.

## Synopsis

```sh
dorn sbom [OPTIONS]
```

## Options

| Option | Argument | Default | Required | Description |
| --- | --- | --- | --- | --- |
| `--format` | `<FORMAT>` | `cyclonedx-json` | No | SBOM output format. Values: `cyclonedx-json`. |
| `--timestamp` | — | `false` | No | Include a timestamp in the output. |

Also accepts [global options](./index.md#global-options).

## Examples

```sh
dorn sbom --format cyclonedx-json > sbom.json
```

## See also

- [`dorn lock`](./lock.md)
- [`dorn fetch`](./fetch.md)
