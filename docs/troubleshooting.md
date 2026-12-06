---
title: Troubleshooting
description: Diagnose configuration, registry, build, cache, and installation failures.
---

# Troubleshooting

Dorn prints actionable diagnostics with `error:`, optional `caused by:` lines,
and a `hint:` when a recovery step is known.

## `dorn.lock` is missing or out of date

- **Symptom:** `missing lockfile` or `--locked` reports lock drift.
- **Fix:** Run `dorn lock` to generate or update `dorn.lock`, or `dorn install`
  to lock and install in one step. In CI, keep `--locked` so drift fails fast.

## Invalid configuration or unknown key

- **Symptom:** `invalid configuration in ...: unknown field ...`
- **Fix:** Check `dorn config` to see which config file is loaded. Only
  `cache-dir`, `offline`, and `color` are valid keys. Solver strategy keys are
  not supported (resolution is automatic).

## Offline mode cannot fetch metadata or archives

- **Symptom:** Failure during `lock`, `fetch`, `build`, or `install` with
  `--offline` (or `DORN_OFFLINE=1` / `offline = true` in `config.toml`).
- **Fix:** Warm the cache once without `--offline`, or point the registry at a
  local directory index. Check `dorn config` to confirm whether offline mode is
  enabled by environment or config file.

## Local registry path rejected (`..` in `index`)

- **Symptom:** `invalid manifest: registry '...' index: invalid source ID`
- **Fix:** Project-relative `index` paths must stay inside the project
  directory without `..`. Place the local registry under the project directory
  (e.g. `index = "registry"`) or use a `file:///absolute/path` URL.

## No suitable toolchain found

- **Symptom:** Build or planning fails to find a compiler for the target.
- **Fix:** Run `dorn toolchain list` and `dorn abi show` to inspect what Dorn
  detected. Ensure your C/C++ compiler (`gcc`, `clang`, or MSVC) and required
  build tool (`cmake`, `meson`, `ninja`) are installed and on `PATH`.

## Recipe sandbox unavailable

- **Symptom:** A `recipe` package with custom `argv` steps fails because the
  sandbox (`bwrap` on Linux, `sandbox-exec` on macOS) is unavailable.
- **Fix:** Install `bubblewrap` (`bwrap`) on Linux, or explicitly opt in with
  `--allow-unsandboxed` only if you trust the recipe's commands. Dorn never
  silently falls back after a sandbox failure.

## Registry integrity failure

- **Symptom:** A manifest, shard, or archive digest does not match.
- **Fix:** Verify the configured registry or mirror and the exact commit in
  `dorn.lock`. Check the locked archive URL and upstream checksum. Do not
  replace a digest to silence a mismatch without investigating.

## Install conflict or verification failure

- **Symptom:** `dorn install` refuses to overwrite a file owned by another
  package, or `dorn install --verify` reports missing/modified files.
- **Fix:** Uninstall the conflicting package with `dorn uninstall <package>`
  first. For modified files, inspect the changes or reinstall into a clean
  prefix (`--prefix <dir>`).

## CAS integrity check fails

- **Symptom:** `dorn cache verify` reports a corrupt object.
- **Fix:** Remove the corrupt object or cache directory and re-fetch/rebuild
  from verified sources.
