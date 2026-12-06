---
title: Installation
description: Build Dorn from source now or use an installer after the 0.1.0 release.
---

# Installation

Dorn 0.1.0 isn't published yet. Build Dorn from source to start using it now.

## Build from source

Install Git with SHA-256 repository support, Rust 1.85 or later with Cargo,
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

You also need a C or C++ compiler and the build tools your dependencies use.
See [platforms and toolchains](platforms.md) before you build packages.

## Install after the 0.1.0 release

After the Dorn project publishes 0.1.0, get a prebuilt binary from
[GitHub Releases](https://github.com/dorn-project/dorn/releases).
The release includes x64 and ARM64 binaries for Linux, macOS, and Windows.
On macOS, choose x64 for Intel or ARM64 for Apple silicon. You don't need
Rust to use a prebuilt binary.

Once the release includes the installer scripts, run the following on Linux
or macOS:

```sh
curl -fsSL https://github.com/dorn-project/dorn/releases/latest/download/install.sh | sh
```

On Windows, use PowerShell:

```powershell
irm https://github.com/dorn-project/dorn/releases/latest/download/install.ps1 | iex
```

Add the bin directory printed by the installer to your `PATH`, then run
`dorn --version`.

For crates.io, the `dorn-project/homebrew-tap` Homebrew tap, Scoop, and
WinGet, wait until the Dorn project publishes the package to that channel.

## Shell completions

Generate a completion script for Bash, Zsh, Fish, PowerShell, or Elvish. For
example, to generate the Bash script:

```sh
dorn completions bash > dorn.bash
```

Load the script using your shell's completion setup. Then
[build your first project with Dorn](quickstart.md).
