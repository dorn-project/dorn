---
title: Dorn documentation
description: Learn to manage C and C++ dependencies with Dorn.
---

# Dorn documentation

Dorn is a package manager for C and C++ projects. List the libraries your
project needs, and Dorn builds them or uses compatible prebuilt libraries when
available. Dorn records the versions it selects in a lockfile that you can
share with your team, so everyone builds against the same dependencies.

## First look

```sh
dorn init
```

Add this dependency to `dorn.toml`:

```toml
[dependencies]
zlib = "^1.4"
```

Then install it:

```sh
dorn install
```

## Find what you need

- **New to Dorn?** [Install Dorn](getting-started/installation.md), then follow
  the [quickstart](getting-started/quickstart.md) to install and link a library.
- **Already using Conan or vcpkg?** Follow the
  [migration guide](guides/migrating.md) to import your project.
- **Looking up a command or field?** See the [command reference](reference/cli/index.md)
  or [project manifest reference](reference/manifest.md).

You can also [learn how lockfiles work](concepts/resolution-and-lockfiles.md),
read the [package-manager benchmarks](performance/benchmarks.md), or
[troubleshoot a problem](troubleshooting.md).
