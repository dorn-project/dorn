---
title: Work offline
description: Prepare a cache for locked dependencies and build without contacting a registry.
---

# Work offline

Lock your project and fetch its sources while you have a connection. Then
use the same lockfile and cache on the machine that builds offline.

## Prepare the cache

From an already configured project, run the following while connected. This
example uses a dedicated cache directory so you can transfer it as a unit:

```sh
dorn --cache-dir "$PWD/dorn-cache" lock
dorn --cache-dir "$PWD/dorn-cache" fetch
```

If you don't use `--cache-dir`, run `dorn config` and look for the
`cache-dir:` line. It shows the effective cache location and where the
setting came from. See the
[configuration reference](../reference/configuration.md) for defaults and
overrides.

`dorn lock` resolves your dependencies. `dorn fetch` downloads the archives
and gets the registry data needed to build. Fetch defaults to the current
host target. If the offline machine uses another target, make sure your
manifest covers that target and pass `--target` with its triple to
`dorn fetch`. Repeat for each target you need.

## Build without a connection

For an air-gapped machine, transfer the project, including `dorn.toml` and
`dorn.lock`, and the entire `dorn-cache` directory. Include any local
registries and path dependencies the project uses. Make sure the
destination has the [compiler and build tools](../getting-started/platforms.md)
the packages require. Fetching sources doesn't install those tools.

> **Important:** preserve the absolute path of any local Git registry on
> the destination machine.
> Dorn uses the resolved registry location to look up the cached snapshot.

In the project directory on the offline machine, run:

```sh
dorn --cache-dir "$PWD/dorn-cache" lock --offline --locked
dorn --cache-dir "$PWD/dorn-cache" install --offline
```

If you only want to build artifacts without installing them, use
`dorn --cache-dir "$PWD/dorn-cache" build --offline` instead of the install
command. If you need to regenerate the lockfile without a connection, run
`dorn --cache-dir "$PWD/dorn-cache" lock --offline`. That operation can
resolve only against registry metadata already available offline.

## Default to offline mode

Add `offline = true` to your user configuration file, or set the
`DORN_OFFLINE` environment variable to `1` for the environment where you
run Dorn. Turn off that setting before you prepare a cache while connected.

If Dorn reports a missing archive or registry snapshot, return to a
connected machine and [prepare the cache](#prepare-the-cache) for the exact
lockfile and target you intend to use.
