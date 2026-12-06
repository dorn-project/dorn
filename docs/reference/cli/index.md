---
title: CLI reference
description: "Dorn commands, global options, and exit codes."
---

# CLI reference

Dorn is a deterministic, target-aware C and C++ package manager.

## Synopsis

```sh
dorn [OPTIONS] <COMMAND>
```

## Commands

| Command | Description |
| --- | --- |
| [`dorn init`](./init.md) | Create a project manifest |
| [`dorn lock`](./lock.md) | Resolve and lock dependencies |
| [`dorn fetch`](./fetch.md) | Fetch locked package sources |
| [`dorn build`](./build.md) | Build the project's locked dependencies |
| [`dorn install`](./install.md) | Resolve dependencies if needed and materialize package artifacts |
| [`dorn uninstall`](./uninstall.md) | Remove unmodified files owned by a package's receipts |
| [`dorn publish`](./publish.md) | Pack and publish the project to a local registry |
| [`dorn migrate`](./migrate.md) | Import a Conan or vcpkg project, recipe, or directory of recipes without executing them |
| [`dorn sbom`](./sbom.md) | Export the selected locked dependency graph |
| [`dorn toolchain`](./toolchain.md) | Inspect available toolchains |
| [`dorn cache`](./cache.md) | Inspect and maintain local caches, or publish an entry to a remote binary cache |
| [`dorn abi`](./abi.md) | Inspect ABI settings |
| [`dorn config`](./config.md) | Show effective user configuration and resolved cache paths |
| [`dorn completions`](./completions.md) | Generate shell completion scripts for bash, zsh, fish, powershell, or elvish |

Use `dorn --version` to print the installed version and `dorn help <COMMAND>` or `--help` to show usage.

## Global options

These options apply to all commands. The table shows parser defaults; environment variables and user configuration can affect the effective settings.

| Option | Argument | Default | Description |
| --- | --- | --- | --- |
| `--manifest-path` | `<PATH>` | `dorn.toml` | Project manifest path for commands that read a manifest. |
| `--cache-dir` | `<PATH>` | — | Override the per-user cache root (overrides DORN_HOME and config.toml). |
| `--offline` | — | `false` | Use cached registry metadata and fetched sources; do not request HTTP resources. |
| `--allow-unsandboxed` | — | `false` | Allow recipe steps without a sandbox when no sandbox is available. |
| `-v`, `--verbose` | — | `0` | Increase logging verbosity (repeat for more detail). |
| `--target` | `<TRIPLE>` | — | Compilation target as a Dorn triple (defaults to the host triple). |
| `--color` | `<WHEN>` | — | Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE). Values: `auto`, `always`, `never`. |

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Success |
| `1` | Error (invalid arguments, I/O, resolution, build, or verification failure) |
