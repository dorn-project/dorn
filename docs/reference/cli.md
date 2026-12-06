---
title: CLI reference
description: Commands, options and usage generated from Dorn's CLI.
---

# CLI reference

Generated from Dorn's command definitions. To regenerate from the repository root:

```sh
DORN_UPDATE_CLI_REFERENCE=1 cargo test -p dorn-cli --locked --lib cli_reference_matches_clap
```

## `dorn`

```text
A deterministic, target-aware C and C++ package manager

Usage: dorn [OPTIONS] <COMMAND>

Commands:
  init         Create a project manifest
  lock         Resolve and lock dependencies
  fetch        Fetch locked package sources
  sbom         Export the selected locked dependency graph
  publish      Pack and publish the project to a local registry
  migrate      Import a Conan or vcpkg project, recipe, or directory of recipes without executing them
  build        Build the project's locked dependencies
  install      Resolve dependencies if needed and materialize package artifacts
  uninstall    Remove unmodified files owned by a package's receipts
  toolchain    Inspect available toolchains
  cache        Inspect the binary cache
  abi          Inspect ABI settings
  config       Show effective user configuration and resolved cache paths
  completions  Generate shell completion scripts for bash, zsh, fish, powershell, or elvish
  help         Print this message or the help of the given subcommand(s)

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help

  -V, --version
          Print version

Examples:
  dorn init                         Create a new dorn.toml manifest
  dorn lock --locked                Verify dorn.lock matches dorn.toml
  dorn install                      Resolve, build or reuse cache, and install
  dorn config --json                Show effective configuration as JSON
  dorn completions bash             Generate shell completions for Bash

Exit codes:
  0  Success
  1  Error (invalid arguments, I/O, resolution, build, or verification failure)
  2  Unimplemented command
```

## `dorn init`

```text
Create a project manifest

Usage: dorn init [OPTIONS] [PATH]

Arguments:
  [PATH]
          [default: .]

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn lock`

```text
Resolve and lock dependencies

Usage: dorn lock [OPTIONS]

Options:
      --locked
          Fail if the lockfile is missing or would need to change

      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn fetch`

```text
Fetch locked package sources

Usage: dorn fetch [OPTIONS]

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn sbom`

```text
Export the selected locked dependency graph

Usage: dorn sbom [OPTIONS]

Options:
      --format <FORMAT>
          [default: cyclonedx-json]
          [possible values: cyclonedx-json]

      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --timestamp


      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn publish`

```text
Pack and publish the project to a local registry

Usage: dorn publish [OPTIONS] --registry <REGISTRY>

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --registry <REGISTRY>


      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn migrate`

```text
Import a Conan or vcpkg project, recipe, or directory of recipes without executing them

Usage: dorn migrate [OPTIONS] <ECOSYSTEM> <PATH>

Arguments:
  <ECOSYSTEM>
          [possible values: conan, vcpkg]

  <PATH>


Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --out <OUT>
          [default: .]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --registry <REGISTRY>


      --map <MAP>


      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

      --fetch
          Download recipe sources and verify their pinned checksums

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn build`

```text
Build the project's locked dependencies

Usage: dorn build [OPTIONS]

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --profile <PROFILE>
          [default: release]
          [possible values: release, debug]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --compile-commands
          Export compiler commands, consumer flags and CMake presets under .dorn/targets/<target>

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn install`

```text
Resolve dependencies if needed and materialize package artifacts

Usage: dorn install [OPTIONS]

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --prefix <PREFIX>
          Absolute destination (default: .dorn/prefix for host, .dorn/targets/<target>/prefix otherwise)

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --profile <PROFILE>
          [default: release]
          [possible values: release, debug]

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --verify
          Verify installed files against their receipts without building

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn uninstall`

```text
Remove unmodified files owned by a package's receipts

Usage: dorn uninstall [OPTIONS] <PACKAGE>

Arguments:
  <PACKAGE>


Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --prefix <PREFIX>
          Absolute destination (default: .dorn/prefix for host, .dorn/targets/<target>/prefix otherwise)

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn toolchain`

```text
Inspect available toolchains

Usage: dorn toolchain [OPTIONS] <COMMAND>

Commands:
  list
  help  Print this message or the help of the given subcommand(s)

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn toolchain list`

```text
Usage: dorn toolchain list [OPTIONS]

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn cache`

```text
Inspect the binary cache

Usage: dorn cache [OPTIONS] <COMMAND>

Commands:
  stats
  gc      Remove unreferenced CAS objects older than one hour
  verify  Rehash CAS objects and report corruption
  push    Publish an exact local build key to the configured remote
  help    Print this message or the help of the given subcommand(s)

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn cache stats`

```text
Usage: dorn cache stats [OPTIONS]

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn cache gc`

```text
Remove unreferenced CAS objects older than one hour

Usage: dorn cache gc [OPTIONS]

Options:
      --dry-run


      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn cache verify`

```text
Rehash CAS objects and report corruption

Usage: dorn cache verify [OPTIONS]

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn cache push`

```text
Publish an exact local build key to the configured remote

Usage: dorn cache push [OPTIONS] --allow-write --signing-key <SIGNING_KEY> <KEY>

Arguments:
  <KEY>


Options:
      --allow-write


      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --signing-key <SIGNING_KEY>
          File containing the 32-byte Ed25519 seed for a configured pin

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn abi`

```text
Inspect ABI settings

Usage: dorn abi [OPTIONS] <COMMAND>

Commands:
  show  Display the host target triple
  help  Print this message or the help of the given subcommand(s)

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn abi show`

```text
Display the host target triple

Usage: dorn abi show [OPTIONS]

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn config`

```text
Show effective user configuration and resolved cache paths

Usage: dorn config [OPTIONS]

Options:
      --json
          Output configuration as JSON

      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```

## `dorn completions`

```text
Generate shell completion scripts for bash, zsh, fish, powershell, or elvish

Usage: dorn completions [OPTIONS] <SHELL>

Arguments:
  <SHELL>
          Target shell

          [possible values: bash, elvish, fish, powershell, zsh]

Options:
      --manifest-path <PATH>
          Project manifest path for commands that read a manifest

          [default: dorn.toml]

      --cache-dir <PATH>
          Override the per-user cache root (overrides DORN_HOME and config.toml)

      --offline
          Use cached registry metadata and fetched sources; do not request HTTP resources

      --allow-unsandboxed
          Allow recipe steps without a sandbox when bubblewrap is unavailable

  -v, --verbose...
          Increase logging verbosity (repeat for more detail)

      --target <TRIPLE>
          Compilation target as a Dorn triple (defaults to the host triple)

      --color <WHEN>
          Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE)

          [possible values: auto, always, never]

  -h, --help
          Print help
```
