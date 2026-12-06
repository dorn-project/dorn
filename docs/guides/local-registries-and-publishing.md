---
title: Publish to a local registry
description: Package source with a Dorn recipe and install it from a registry on disk.
---

# Publish to a local registry

Use a directory registry to try a package locally or share a registry
directory with your team. `dorn publish` writes only to a local directory
registry. It doesn't publish to Git registries, including the official
Dorn registry.

You need Dorn and a [C toolchain](../getting-started/platforms.md).
You don't need a checkout of the Dorn repository.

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

Create `libgreet/include` and `libgreet/src`. Save the header as
`libgreet/include/greet.h`:

```c
#ifndef GREET_H
#define GREET_H

const char *greet_message(void);

#endif
```

Save the implementation as `libgreet/src/greet.c`:

```c
#include "greet.h"

const char *greet_message(void) {
    return "hello from Dorn";
}
```

Save the package manifest as `libgreet/dorn.toml`:

```toml
[package]
name = "example/greet"
version = "1.0.0"

[build]
backend = "recipe"
```

Save this as `libgreet/recipe.toml`. It declares a static library and
specifies where to install the public header.

```toml
recipe = 1

[package]
name = "example/greet"
version = "1.0.0"

[source]
url = "https://example.invalid/greet-1.0.0.tar.gz"
checksum = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"

[[library]]
name = "greet"
kind = "static"
sources = ["src/greet.c"]
public-include-dirs = ["include"]

[[install]]
from = "include/greet.h"
to = "include/greet.h"
```

The recipe requires a source URL and checksum. For this local workflow,
`dorn publish` packages your files and records the resulting archive's
checksum instead. Dorn doesn't download the example URL. See the
[recipe reference](../reference/recipe.md).

Before publishing, your directory should look like this:

```text
.
├── app/
│   ├── dorn.toml
│   └── registry/
│       └── config.toml
└── libgreet/
    ├── dorn.toml
    ├── include/
    │   └── greet.h
    ├── recipe.toml
    └── src/
        └── greet.c
```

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

From the directory containing both projects, run:

```sh
cd app
dorn install --offline
dorn install --verify
```

The registry and archive are both on disk, so you don't need network access.
The second command checks the installed files against their receipts.

## Use a local Git registry instead

Use a Git registry when you want consumers to lock a specific registry
revision. Initialize a SHA-256 Git repository. Use `dorn-index` to build
and verify its index, then commit the snapshot. Point the consumer's
`[registries.<alias>]` at the local repository using `protocol = "git"`,
its HTTPS identity as `url`, and its local checkout path as `index`. See the
[registry reference](../reference/registries.md) for Git registry setup.
