---
title: Dependency resolution and lockfiles
description: Understand how one lockfile covers multiple targets.
---

# Dependency resolution and lockfiles

Your manifest describes which packages your project needs and which versions
it can use. Dorn resolves those requirements together with the requirements
of their dependencies. The lockfile records the resulting selections so
another machine doesn't have to choose versions again.

## One lockfile for multiple targets

Dorn resolves dependencies for all the targets your project declares and
records them in one `dorn.lock`. This makes it possible to review changes for
multiple platforms in one place. It doesn't mean every platform needs the
same packages. A dependency declared for Windows, for example, can be in the
lockfile even though Dorn doesn't install it on Linux.

## Use the part that applies to your target

When you fetch, build, or install, Dorn selects the part of the locked graph
for the host target by default. You can select a different target if it's
covered by the lockfile. Selecting a target doesn't resolve dependencies
again. It follows the packages and relationships already in the lockfile
for that target.

A lockfile keeps the dependency selections consistent. To build the chosen
packages, you still need a compatible [toolchain and build tools](../getting-started/platforms.md).
See [manage project dependencies](../guides/managing-dependencies.md) for
updating and checking a lockfile.
