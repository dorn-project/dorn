---
title: dorn uninstall
description: "Remove unmodified files owned by a package's receipts"
---

# dorn uninstall

Remove unmodified files owned by a package's receipts.

## Synopsis

```sh
dorn uninstall [OPTIONS] <PACKAGE>
```

## Arguments

| Name | Required | Default | Description |
| --- | --- | --- | --- |
| `PACKAGE` | Yes | — | Name of the installed package. |

## Options

| Option | Argument | Default | Required | Description |
| --- | --- | --- | --- | --- |
| `--prefix` | `<PREFIX>` | — | No | Absolute destination (default: .dorn/prefix for host, .dorn/targets/&lt;target&gt;/prefix otherwise). |

Also accepts [global options](./index.md#global-options).

## Examples

```sh
dorn uninstall example/greet
```

## See also

- [`dorn install`](./install.md)
- [`dorn publish`](./publish.md)
