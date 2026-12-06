---
title: Publish to a local registry
description: Package source with a Dorn recipe and install it from a registry on disk.
---

# Publish to a local registry

Use a directory registry to try a package locally or share a registry
directory with your team. `dorn publish` writes only to a local directory
registry. It doesn't publish to Git registries, including the official
Dorn registry.

## Create a directory registry

From an empty directory, initialize the consumer project and create its
registry directory:

```sh
dorn init app
mkdir app/registry
```

Save this as `app/registry/config.toml`:

```toml
index = 1
protocol = "dorn"
url = "https://example.invalid/"
```

The URL identifies this registry. In this example, the consumer reads the
registry from disk, not from that URL.

## Prepare and publish the package

Start with the [greet source and header](../../examples/c-recipe/libgreet)
and put them in `libgreet/src` and `libgreet/include`. In the package
manifest, identify the package as `example/greet` and select the recipe
backend:

```toml
[package]
name = "example/greet"
version = "1.0.0"

[build]
backend = "recipe"
```

Place `recipe.toml` next to `dorn.toml`. In the recipe, declare the static
library and its source files, then map the public header to its install
location. See the [complete greet recipe](../../examples/c-recipe/libgreet/recipe.toml)
and the [recipe reference](../reference/recipe.md).

Publish from the directory that contains both projects:

```sh
dorn --manifest-path libgreet/dorn.toml publish --registry app/registry
```

Keep the registry outside the package directory. Dorn writes the package
archive and updates the directory registry's index.

## Install from the registry

Add the registry and the dependency to the consumer's `app/dorn.toml`. Keep
the registry URL identical to the one in its configuration:

```toml
[registries.local]
protocol = "dorn"
url = "https://example.invalid/"
index = "registry"

[dependencies]
"example/greet" = { version = "^1", registry = "local" }
```

Run `dorn install --offline` from `app`. The registry and archive are both
on disk, so you don't need network access. Use
`dorn install --verify` to check the installed files.

## Use a local Git registry instead

Use a Git registry when you want consumers to lock a specific registry
revision. Initialize a SHA-256 Git repository. Use `dorn-index` to build
and verify its index, then commit the snapshot. Follow the
[local Git registry walkthrough](../../examples/git-registry/README.md) for
the inputs and commands. Point the consumer's `[registries.<alias>]` at the
local repository using `protocol = "git"`, its HTTPS identity as `url`, and
its local checkout path as `index`. See the
[registry reference](../reference/registries.md) for supported locations.
