---
title: Installation
description: Install a prebuilt Dorn binary or build Dorn from source.
---

# Installation

## Prebuilt binaries

Dorn provides prebuilt binaries for Linux, macOS, and Windows (x64 and ARM64).
Rust is not required. These commands need a published GitHub release.

On Linux or macOS:

```sh
curl -fsSL https://github.com/dorn-project/dorn/releases/latest/download/install.sh | sh
```

On Windows, use PowerShell:

```powershell
irm https://github.com/dorn-project/dorn/releases/latest/download/install.ps1 | iex
```

For manual installation, see the
[GitHub Releases page](https://github.com/dorn-project/dorn/releases) for the
archives and checksums.

## Build from source

With Rust 1.85 or newer, run from a checkout of the Dorn repository:

```sh
cargo build -p dorn-cli --locked
./target/debug/dorn --version
```

On Windows, the executable is `target\debug\dorn.exe`. To invoke it as
`dorn` from any project, place the executable in a directory on your PATH.

To build C or C++ packages, install a native compiler and whatever build
tools their recipes require. Lockfile and SBOM-only workflows do not need a
C or C++ compiler.

Continue to [Getting started](getting-started.md).
