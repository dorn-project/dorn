---
title: Platforms and toolchains
description: Choose a compiler and install the build tools your dependencies need.
---

# Platforms and toolchains

Dorn targets x64 and ARM64 on Linux, macOS, and Windows. The Windows 0.1.0
release binary is x64 only. Build Dorn from source for a native ARM64
executable. See [installation](installation.md) for release availability.

## Set up your host

| Host | Compilers Dorn detects | What to install |
| --- | --- | --- |
| Linux | GCC and Clang | Install a C and C++ toolchain and the system's development headers. |
| macOS | Apple Clang and Clang | Install the Xcode Command Line Tools or Xcode for the macOS SDK. |
| Windows | Microsoft Visual C++ (MSVC) and Clang in `clang-cl` mode | Install Visual Studio or its Build Tools with the C++ tools and the Windows SDK. If you build with `clang-cl` and CMake, install Ninja and add it to your `PATH`. |

If you use the official registry or another Git registry, put Git with
SHA-256 repository support on your `PATH`. Install the build system your
dependency uses:

- For **CMake**, install CMake and the build tool for your generator.
- For **Meson**, install Meson and Ninja.
- For **Autotools** on Linux or macOS, install Make and any Autotools programs
  the package needs.
- For **MSBuild** on Windows, install MSBuild and the MSVC toolset.
- For **Dorn recipes**, install the compiler and any other programs the recipe runs.

Packages can need more tools than their build system alone. Check the
package's requirements before building.

## Check your toolchain

List the compilers Dorn can find and print the host target Dorn uses by
default:

```sh
dorn toolchain list
dorn abi show
```

Check that the compiler list includes your intended target. If it doesn't,
see [troubleshooting toolchains](../troubleshooting.md#toolchains-and-compilers).

## Check package compatibility

CMake and Meson packages can build on Linux, macOS, and Windows. Use
Autotools on Linux or macOS and MSBuild on Windows. A package can still
require a particular compiler or support only some targets.

Check the package's recipe or upstream build instructions for its build
system and platform requirements. After adding the dependency, run
`dorn lock` and `dorn build` on the target machine to check that Dorn can
produce or reuse a compatible build.

You can import supported Conan and vcpkg metadata, but imports don't execute
foreign recipes. Review the [migration guide](../guides/migrating.md) before
bringing an existing project over.
