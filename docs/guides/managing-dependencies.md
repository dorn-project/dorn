---
title: Manage project dependencies
description: Declare version requirements, update your lockfile, and install or remove dependencies.
---

# Manage project dependencies

Declare what your project needs in `dorn.toml`. Commit the generated
`dorn.lock` so other developers and CI use the same resolved versions.

## Add a dependency

Add the package name and a version requirement to `[dependencies]`. For
example, if you use the [official registry](../getting-started/quickstart.md):

```toml
[dependencies]
zlib = "=1.4.0"
```

The leading equals sign pins the exact version. Use a range such as
`"^1.4.0"` to allow compatible versions instead.

To use a dependency only on Linux, put it in a target-specific table. Use a
`cfg(...)` expression in the table name, not a target triple:

```toml
[target.'cfg(target_os = "linux")'.dependencies]
miniz = "^3.1"
```

In a workspace, edit each member's `dorn.toml` for that member's dependencies.
The workspace shares one lockfile at its root. See the
[manifest reference](../reference/manifest.md) for other dependency settings.

## Update the lockfile

After changing the manifest, run:

```sh
dorn lock
```

Dorn prefers versions already in the lockfile when they still satisfy your
requirements. To select a specific newer version, update its requirement
before you run `dorn lock`. Review the changed package versions and sources
in `dorn.lock`. Don't edit it by hand. See the
[lockfile reference](../reference/lockfile.md) for the fields.

## Build or install dependencies

Run `dorn build` to build locked dependencies or reuse compatible artifacts
without installing files into your project. To make the files available to
your project, run `dorn install`. For the host target, the default
destination is `.dorn/prefix`.

To remove a package you no longer need, remove its declaration, run
`dorn lock`, and then uninstall the previously installed files. For example,
from the same project and using the same install prefix:

```sh
dorn uninstall zlib
```

Dorn removes unmodified files owned by the package. It leaves modified files
in place.

## Enforce the lockfile in CI

Check the lockfile before installing dependencies:

```sh
dorn lock --locked
dorn install
```

Run the install step only if the check succeeds. The check fails if the
lockfile is missing or would change.
