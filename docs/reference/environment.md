---
title: Environment variables
description: Environment settings for the CLI, recipe steps, and toolchain discovery.
---

# Environment variables

## Configuration variables

Dorn ignores empty values for the variables below. See
[User configuration](./configuration.md) for platform paths and precedence.

| Variable | Effect | CLI override |
| --- | --- | --- |
| `DORN_CONFIG` | Selects the user config file. The file must exist and be valid. | — |
| `DORN_HOME` | Overrides the user config and platform cache root. | `--cache-dir` |
| `DORN_OFFLINE` | Enables offline mode for `1`, `true`, `yes`, or `on`; disables it for `0`, `false`, `no`, or `off`. Dorn trims whitespace and ignores ASCII case. Other values cause an error when used. | `--offline` forces offline mode. |
| `NO_COLOR` | Disables color. Takes precedence over `CLICOLOR_FORCE`. | `--color` |
| `CLICOLOR_FORCE` | Forces color unless the value is exactly `0`. | `--color` |
| `XDG_CONFIG_HOME` | Linux: user config base directory when absolute. | — |
| `XDG_CACHE_HOME` | Linux: cache base directory when absolute. | `--cache-dir` |
| `HOME` | Linux fallback and macOS base for user config and cache paths. | `--cache-dir` for the cache only. |
| `APPDATA` | Windows: user config base directory. | — |
| `LOCALAPPDATA` | Windows: cache base directory. | `--cache-dir` |

## Recipe step variables

Dorn supplies these variables to processes started by a
[`[[step]]` rule](./recipe.md#steps), overriding values with the same names
from the step's `env` table.

| Variable | Value |
| --- | --- |
| `DORN_BUILD_DIR` | Package build directory. |
| `DORN_INSTALL_DIR` | Package install staging directory. |

## Toolchain discovery

Run [`dorn toolchain list`](./cli/toolchain.md) to inspect discovered
toolchains.

| Variable | Effect |
| --- | --- |
| `PATH` | Search path for compiler, build, and other executable discovery. |
| `CC`, `CXX` | Explicit C and C++ compiler executable names or paths for the environment probe. |
| `CXXFLAGS` | The Clang probe reads the last recognized `-stdlib=libc++` or `-stdlib=libstdc++` flag to identify the C++ standard library. |
| `MACOSX_DEPLOYMENT_TARGET` | Overrides the deployment target reported by the macOS SDK probe; if unset or blank, the probe uses the SDK default. |
| `DEVELOPER_DIR` | On macOS, the Apple probe forwards this to `xcrun`, and the recipe sandbox forwards it to `xcode-select`. |
| `PATHEXT` | Windows: executable extensions used when looking up tools. |
| `ProgramFiles(x86)` | Windows: base path for Visual Studio Installer discovery and the default Windows Kits location. |
| `ProgramFiles` | Windows: base path for standalone LLVM discovery. |
| `WindowsSdkDir` | Windows: overrides the Windows SDK root used by automatic MSVC discovery. |

## Build backend variables

| Variable | Effect |
| --- | --- |
| `PKG_CONFIG_PATH` | Meson and Autotools normally append these directories after dependency paths. For a cross-architecture build, Autotools omits them and Meson uses them only for build-machine lookup when `PKG_CONFIG_PATH_FOR_BUILD` is unset. |
| `PKG_CONFIG_PATH_FOR_BUILD` | Existing build-machine pkg-config paths for Meson take precedence over its cross-build fallback from `PKG_CONFIG_PATH`. |
| `LDFLAGS` | For Linux targets, Meson preserves these flags and appends its runtime library search path flag. |
