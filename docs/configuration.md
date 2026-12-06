---
title: Configuration and environment
description: User configuration, environment variables, and their precedence.
---

# Configuration and environment

Dorn supports an optional per-user TOML configuration file for CLI defaults
(cache location, offline mode, and diagnostic color).

Resolution is always automatic: **there are no solver strategy or tuning
settings** in the CLI, environment, or config file. Unknown keys (including
solver keys) are rejected with an error.

## Config file location

Dorn checks the first applicable path:

1. `DORN_CONFIG` environment variable (if set, the file must exist and parse).
2. Platform default (ignored if absent):
   - **Linux:** `$XDG_CONFIG_HOME/dorn/config.toml` (if `$XDG_CONFIG_HOME` is
     absolute), otherwise `$HOME/.config/dorn/config.toml`
   - **macOS:** `$HOME/Library/Application Support/dorn/config.toml`
   - **Windows:** `%APPDATA%\dorn\config.toml`

## Supported keys

```toml
# Override the default per-user cache root (same effect as DORN_HOME)
cache-dir = "/path/to/dorn-cache"

# Default to offline mode (avoid HTTP requests)
offline = false

# Diagnostic color mode: "auto" | "always" | "never"
color = "auto"
```

## Precedence

For every setting, higher-priority sources override lower-priority ones:

**CLI flag > environment variable > config file > built-in default**

| Setting | CLI flag | Environment variable | Config key | Default |
| --- | --- | --- | --- | --- |
| Cache directory | `--cache-dir <dir>` | `DORN_HOME` | `cache-dir` | Platform cache dir |
| Offline mode | `--offline` | `DORN_OFFLINE` (`1`/`0`/`true`/`false`/`yes`/`no`) | `offline` | `false` |
| Diagnostic color | `--color <auto\|always\|never>` | `NO_COLOR` (disables), `CLICOLOR_FORCE` (enables) | `color` | `auto` (TTY-aware) |

Default cache directory when neither CLI, `DORN_HOME`, nor `cache-dir` is set:

- **Linux:** `$XDG_CACHE_HOME/dorn` (fallback `~/.cache/dorn`)
- **macOS:** `~/Library/Caches/dorn`
- **Windows:** `%LOCALAPPDATA%\dorn`

## Inspecting effective configuration

Run `dorn config` to see resolved paths, effective values, and where each value
came from (`cli`, `env`, `config-file`, or `default`):

```sh
dorn config
dorn config --json
```

## Exit codes

| Code | Meaning |
| ---: | --- |
| `0` | Success |
| `1` | Error (invalid arguments, config, I/O, resolution, build, or verification failure) |
| `2` | Unimplemented command |
