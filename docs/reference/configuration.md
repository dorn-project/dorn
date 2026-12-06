---
title: User configuration
description: User config file locations, supported keys, and effective settings.
---

# User configuration

Dorn reads an optional per-user `config.toml` for CLI defaults. Project
[registry](./registries.md) and [binary cache](./binary-cache.md) settings
belong in [`dorn.toml`](./manifest.md).

## Config file location

A nonempty [`DORN_CONFIG`](./environment.md#configuration-variables)
selects the file directly. Otherwise Dorn uses the platform path below.
On Linux it uses the XDG directory only if its value is absolute.

| Platform | Config file | Cache root default |
| --- | --- | --- |
| Linux | `$XDG_CONFIG_HOME/dorn/config.toml` or `$HOME/.config/dorn/config.toml` | `$XDG_CACHE_HOME/dorn` or `$HOME/.cache/dorn` |
| macOS | `$HOME/Library/Application Support/dorn/config.toml` | `$HOME/Library/Caches/dorn` |
| Windows | `%APPDATA%\dorn\config.toml` | `%LOCALAPPDATA%\dorn` |

Dorn ignores a missing platform config file. A missing explicit file,
other read errors, and invalid TOML cause an error. If no platform base
directory is available, Dorn cannot derive the corresponding default path.

## Supported keys

All keys are optional. Dorn rejects unknown keys.

```toml
cache-dir = "/home/alex/dorn-cache"
offline = false
color = "auto"
```

| Key | Type | Meaning |
| --- | --- | --- |
| `cache-dir` | Path string | Location of the per-user cache. |
| `offline` | Boolean | Use offline mode when no higher-priority setting overrides it. |
| `color` | String | Diagnostic color: `"auto"`, `"always"`, or `"never"`. |

## Precedence

Dorn checks each setting from left to right:
[CLI option](./cli/index.md#global-options), then
[environment](./environment.md#configuration-variables), then the config
key, then the built-in default.

| Setting | CLI option | Environment | Config key | Built-in default |
| --- | --- | --- | --- | --- |
| Cache root | `--cache-dir <PATH>` | `DORN_HOME` | `cache-dir` | Platform cache root |
| Offline | `--offline` | `DORN_OFFLINE` | `offline` | `false` |
| Color | `--color <WHEN>` | Nonempty `NO_COLOR`, then nonempty `CLICOLOR_FORCE` other than `0` | `color` | `auto` (color if stderr is a terminal) |

## Cache directory layout

| Directory under the cache root | Contents |
| --- | --- |
| `cas/` | BLAKE3-addressed objects, including downloaded sources and cached artifacts. |
| `binary-cache/` | Local binary cache index. |
| `build/` | Package build working directories. |
| `staging/` | Staged package sources. |
| `registry/` | Cached registry data, including Git repositories and foreign adapter data. |
| `roots/` | Records of locked source digests used by cache garbage collection. |

## Inspecting effective settings

Run [`dorn config`](./cli/config.md) for text output or
`dorn config --json` for a JSON object:

| Field | Type | Meaning |
| --- | --- | --- |
| `version`, `host` | String | Dorn version and host target triple. |
| `config_path` | String or `null` | Selected config path, even if the implicit file is missing; `null` if unresolved. |
| `config_loaded` | Boolean | Whether Dorn loaded the config file. |
| `cache_root`, `cas_dir`, `binary_cache_dir` | String or `null` | Effective cache root and two derived paths; `null` if unresolved. |
| `offline` | Boolean | Effective offline setting. |
| `color` | String | Effective diagnostic color mode. |
| `cache_source`, `offline_source`, `color_source` | String | `"cli"`, `"env"`, `"config-file"`, or `"default"`. |

```json
{
  "version": "0.1.0",
  "host": "x86_64-linux-gnu",
  "config_path": "/home/alex/.config/dorn/config.toml",
  "config_loaded": true,
  "cache_root": "/home/alex/dorn-cache",
  "cache_source": "config-file",
  "cas_dir": "/home/alex/dorn-cache/cas",
  "binary_cache_dir": "/home/alex/dorn-cache/binary-cache",
  "offline": false,
  "offline_source": "config-file",
  "color": "auto",
  "color_source": "config-file"
}
```
