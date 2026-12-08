---
title: Installation
description: Install a prebuilt Dorn binary or build Dorn from source.
---

# Installation

Dorn is available for Linux, macOS, and Windows on x64 and ARM64. You
don't need Rust to install a prebuilt binary.

## Installer scripts

On Linux or macOS:

```sh
curl -fsSL https://github.com/dorn-project/dorn/releases/latest/download/install.sh | sh
```

On Windows, use PowerShell:

```powershell
irm https://github.com/dorn-project/dorn/releases/latest/download/install.ps1 | iex
```

Add the bin directory printed by the installer to your `PATH`, then run
`dorn --version`.

## Homebrew

```sh
brew install dorn-project/tap/dorn
```

## Scoop

Install directly from the release manifest; Dorn isn't listed in a Scoop bucket.

```powershell
scoop install https://github.com/dorn-project/dorn/releases/latest/download/dorn.json
```

Dorn isn't available through crates.io or WinGet yet.

## Manual download

Download the archive for your system and `SHA256SUMS.txt` from the
[latest GitHub release](https://github.com/dorn-project/dorn/releases/latest).
On macOS, choose x64 for Intel or ARM64 for Apple silicon. Verify the
archive against the checksum, extract it, and put `dorn` (or `dorn.exe`)
on your `PATH`.

## Build from source

Install Git with SHA-256 repository support, Rust 1.100 or later with Cargo,
and the linker for your platform. Then clone the repository and install Dorn
from the checkout:

```sh
git clone https://github.com/dorn-project/dorn.git
cd dorn
cargo install --path crates/dorn-cli --locked
```

Verify that your shell can find Dorn:

```sh
dorn --version
```

If your shell can't find Dorn, add Cargo's bin directory to your `PATH`.
The default is `$HOME/.cargo/bin` on Linux and macOS and
`%USERPROFILE%\.cargo\bin` on Windows. If you set `CARGO_HOME`, use its
`bin` subdirectory instead.

- On **Linux and macOS**, add the following line to your Bash or Zsh
  startup file, then open a new terminal:

  ```sh
  export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
  ```

- On **Windows**, add the Cargo bin directory to your user `Path` in
  **Environment Variables**, then open a new PowerShell window.

## Build dependencies

To build packages from source, you need a C or C++ compiler and the build
tools your dependencies use. See [platforms and toolchains](platforms.md).

## Shell completions

Generate a completion script for Bash, Zsh, Fish, PowerShell, or Elvish. For
example, to generate the Bash script:

```sh
dorn completions bash > dorn.bash
```

Load the script using your shell's completion setup. Then
[build your first project with Dorn](quickstart.md).
