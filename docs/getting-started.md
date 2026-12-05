# Getting started

## Prerequisites

- **Rust 1.85+** (only when building Dorn from source).
- A **C/C++ compiler** (`gcc`, `clang`, or MSVC) for building packages from
  source. Lock-only and SBOM workflows do not require a C/C++ toolchain.
- Package build tools (CMake, Meson, Ninja, Autotools, or MSBuild) only when
  building packages that use those backends.

## Install from source

From the repository root:

```sh
cargo install --path crates/dorn-cli --locked
dorn --help
```

Check your detected compiler toolchains and host ABI:

```sh
dorn toolchain list
dorn abi show
dorn config
```

## Offline lockfile quickstart

To try resolution and SBOM export without a network or C/C++ compiler:

```sh
cd examples/offline
dorn lock --offline
dorn lock --offline --locked
dorn sbom --offline
```

See [examples/offline/README.md](../examples/offline/README.md).

## End-to-end C library and consumer example

To publish a C static library to a local registry, install it, verify the
receipt, link a consumer binary, and uninstall it (using only a C compiler):

```sh
cd examples/c-recipe
dorn --manifest-path libgreet/dorn.toml publish --registry app/registry

cd app
dorn install --offline
dorn install --verify
cc main.c -I.dorn/prefix/include .dorn/prefix/lib/libgreet.a -o app
./app
dorn uninstall example/greet
```

See [examples/c-recipe/README.md](../examples/c-recipe/README.md).

## Git registry quickstart

To create a local signed SHA-256 Git registry (`git-index/v1`), lock an
unqualified dependency via `[registries.default]`, replay the lock offline, and
export a CycloneDX 1.5 SBOM with SHA-512 and license metadata, follow
[examples/git-registry/README.md](../examples/git-registry/README.md).

## Starting a new project

Create a minimal `dorn.toml` in a new or existing directory:

```sh
dorn init .
```

To use the default `dorn-project/registry` Git registry, add:

```toml
[registries.default]
protocol = "git"
```

Then add your `[dependencies]` entries and run `dorn lock` or `dorn install`.
Commit both `dorn.toml` and `dorn.lock` to version control. See
[Registries and binary caches](registries.md) for mirror URLs, `trusted-keys`,
and local/HTTPS registries.

## Shell completions

Generate completion scripts for `bash`, `zsh`, `fish`, `powershell`, or
`elvish`:

```sh
dorn completions bash > ~/.local/share/bash-completion/completions/dorn
```

## Next steps

- [Core concepts](concepts.md)
- [Manifest and lockfile reference](manifest-and-lock.md)
- [Configuration and environment](configuration.md)
- [Registries and binary caches](registries.md)
- [Migrating from Conan or vcpkg](migration.md)
- [Troubleshooting](troubleshooting.md)
- [Security and threat model](security.md)
