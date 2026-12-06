---
title: dorn completions
description: "Generate shell completion scripts for bash, zsh, fish, powershell, or elvish"
---

# dorn completions

Generate shell completion scripts for bash, zsh, fish, powershell, or elvish.

## Synopsis

```sh
dorn completions [OPTIONS] <SHELL>
```

## Arguments

| Name | Required | Default | Description |
| --- | --- | --- | --- |
| `SHELL` | Yes | — | Target shell. Values: `bash`, `elvish`, `fish`, `powershell`, `zsh`. |

Also accepts [global options](./index.md#global-options).

## Examples

```sh
dorn completions bash > dorn.bash
```

## See also

- [`dorn config`](./config.md)
- [`dorn init`](./init.md)
