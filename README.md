<h1 align="center"><img src="assets/dorn-wordmark.svg" alt="Dorn" width="280"></h1>

<p align="center">A fast, deterministic package manager for C and C++.</p>

[![CI](https://github.com/dorn-project/dorn/actions/workflows/ci.yml/badge.svg)](https://github.com/dorn-project/dorn/actions/workflows/ci.yml)
[![License: MIT or Apache-2.0](https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-blue)](#license)
[![Release](https://img.shields.io/github/v/release/dorn-project/dorn?include_prereleases)](https://github.com/dorn-project/dorn/releases)
[![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20macOS%20%7C%20Windows-informational)](#platform-support)

[Website](https://dorn-project.github.io/) · [Documentation](https://dorn-project.github.io/docs/) · [Package-manager benchmarks](docs/performance/benchmarks.md) · [Registry](https://github.com/dorn-project/registry)

## Overview

Dorn resolves dependencies for multiple targets in one lockfile. It installs
compatible binaries when available and otherwise builds from verified source
with the package's existing build system.

## Performance

![Production CLI comparison: median resolution, cold build, and binary reuse times for Dorn, Conan, vcpkg, and Spack](bench/charts/overview.svg)

On Linux x86-64, Dorn took **0.147 s** to resolve a 64-package lower-only
graph, **4.168 s** to cold-build zlib, fmt, and LZ4, and **0.010 s** to reuse
cached binaries. These are medians; build and cache phases differ by tool.
See the [package-manager benchmarks](docs/performance/benchmarks.md) for workloads, results,
and reproduction instructions.

## Features

- **Optimized dependency resolution:** Resolve dependencies quickly while
  looking for versions that cut rebuild costs and let you reuse more compatible
  binaries. If the solver runs out of time before proving optimality, it uses
  the best valid solution it found.
- Commit one lockfile for reproducible dependencies across target platforms.
- Pin Git registry revisions and replay installs offline once inputs are cached.
- Reuse ABI-compatible binaries without recompiling dependencies.
- Build with CMake, Meson, Autotools, MSBuild, or declarative Dorn recipes.
- Verify installed files and uninstall without removing files you modified.
- Export a CycloneDX SBOM or generate CMake consumer settings.
- Import supported Conan and vcpkg metadata without executing foreign recipes.

## Installation

Before 0.1.0 is published, build from a checkout with Rust 1.85 or newer:

```sh
cargo install --path crates/dorn-cli --locked
dorn --help
```

Building packages from source also needs a C/C++ toolchain and the package's
build tools.

The following GitHub Release installers will work after 0.1.0 is published.
On Linux or macOS:

```sh
curl -fsSL https://github.com/dorn-project/dorn/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/dorn-project/dorn/releases/latest/download/install.ps1 | iex
```

## Quick Start

Build and consume a small C library offline on Linux or macOS with `cc`.
The [example](examples/c-recipe/README.md) includes the library source, its build
recipe, and a consumer. The consumer's `app/dorn.toml` declares the dependency:

```toml
[package]
name = "example/app"
version = "0.1.0"

[registries.local]
protocol = "dorn"
url = "https://example.invalid/"
index = "registry"

[dependencies]
"example/greet" = { version = "^1", registry = "local" }
```

From the checkout, publish to the example's local registry and install. Dorn
creates the lockfile and builds the library if no compatible artifact exists.

```sh
cd examples/c-recipe
dorn --manifest-path libgreet/dorn.toml publish --registry app/registry
cd app
dorn install --offline
cc main.c -I.dorn/prefix/include .dorn/prefix/lib/libgreet.a -o app
./app
# hello from dorn
```

## Platform Support

| Platform | Native support highlights |
| --- | --- |
| Linux x86-64 | GCC and Clang, CMake, Meson and Autotools; AArch64 cross-builds |
| macOS ARM64 | Apple Clang, CMake, Meson and Autotools; shared-library relocation |
| Windows x86-64 | MSVC and clang-cl, CMake and MSBuild; DLL consumers |

See [platforms and toolchains](docs/getting-started/platforms.md) for platform guidance.

## Documentation

- [Installation](docs/getting-started/installation.md) · [Quickstart](docs/getting-started/quickstart.md) · [Troubleshooting](docs/troubleshooting.md)
- [Command reference](docs/reference/cli/index.md) · [Manifest](docs/reference/manifest.md) · [Lockfile](docs/reference/lockfile.md) · [Configuration](docs/reference/configuration.md)
- [Registries](docs/reference/registries.md) · [Binary caches](docs/guides/binary-caches.md) · [Migration](docs/guides/migrating.md)
- [Dependency resolution](docs/concepts/resolution-and-lockfiles.md) · [Security](docs/guides/security.md) · [Architecture](ARCHITECTURE.md)
- [Package-manager benchmarks](docs/performance/benchmarks.md) · [Solver benchmarks](docs/performance/solver.md)
- [Release packaging](dist/README.md)

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for development, testing, and crate responsibilities.

## License

Dorn is available under either the [MIT License](LICENSE-MIT) or
[Apache License 2.0](LICENSE-APACHE), at your option.
