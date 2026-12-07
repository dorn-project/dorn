<h1 align="center"><img src="assets/dorn-wordmark.svg" alt="Dorn" width="280"></h1>

<p align="center">A fast, deterministic package manager for C and C++.</p>

[![CI](https://github.com/dorn-project/dorn/actions/workflows/ci.yml/badge.svg)](https://github.com/dorn-project/dorn/actions/workflows/ci.yml)
[![License: MIT or Apache-2.0](https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-blue)](#license)
[![Release](https://img.shields.io/github/v/release/dorn-project/dorn)](https://github.com/dorn-project/dorn/releases/latest)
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

Dorn is available on [GitHub Releases](https://github.com/dorn-project/dorn/releases/latest)
as prebuilt x64 and ARM64 binaries for Linux, macOS, and Windows. You don't
need Rust to install a binary.

On Linux or macOS:

```sh
curl -fsSL https://github.com/dorn-project/dorn/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/dorn-project/dorn/releases/latest/download/install.ps1 | iex
```

You can also install with Homebrew:

```sh
brew install dorn-project/tap/dorn
```

See the [installation guide](docs/getting-started/installation.md) for Scoop,
manual downloads, and building Dorn from source.

## Quick start

From your own C or C++ project directory, initialize Dorn:

```sh
dorn init
```

Add zlib to the dependencies in `dorn.toml`:

```toml
[dependencies]
zlib = "^1.4"
```

Install the dependency from the official registry:

```sh
dorn install
```

Dorn records the resolved version in `dorn.lock` and installs the headers
and library in `.dorn/prefix`. For example:

```text
installed zlib 1.4.0+dorn.1 -> /home/you/hello-zlib/.dorn/prefix
```

Follow the [quickstart](docs/getting-started/quickstart.md)
to link zlib from that prefix with CMake or a compiler command.

## Platform support

| Platform | Release architectures | Toolchain and build system highlights |
| --- | --- | --- |
| Linux | x64 and ARM64 | GCC and Clang, CMake, Meson, and Autotools |
| macOS | x64 (Intel) and ARM64 (Apple silicon) | Apple Clang, CMake, Meson, and Autotools |
| Windows | x64 and ARM64 | MSVC and clang-cl, CMake, and MSBuild |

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
