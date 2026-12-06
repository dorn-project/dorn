---
title: Builds and caching
description: Understand when Dorn builds from source, reuses artifacts, and installs files.
---

# Builds and caching

Dorn builds dependencies separately from your project. It stages verified
source and passes the selected compiler and build settings to the package's
build system. This keeps build files and intermediate outputs out of your
project's source directory. It isn't a security sandbox for upstream build
scripts. See [secure your builds](../guides/security.md) before running
untrusted build code.

## Why the toolchain matters

Two builds of the same release can produce incompatible libraries. The
target, compiler, standard library, and build settings affect how the
result links with other packages. Dorn identifies a build using its source,
configuration, compatibility settings, and dependency builds. It reuses a
cached artifact only for a matching build.

## Why builds can reuse cached files

Dorn stores source archives and built files by a digest of their contents.
Dorn stores identical contents once and can verify that the stored bytes
still match their digest. The lockfile and build settings let you
repeat the same dependency selections and reuse compatible results. They
don't make every upstream build produce identical bytes.

## What installation changes

An install prefix is a directory that holds the headers, libraries, and
other files your project can use. For regular files, `dorn install` tries
a copy-on-write clone (reflink) and falls back to a regular copy if the
filesystem doesn't support cloning. It never hardlinks installed files
to the cache. Files that need path relocation always get a private copy,
which may be a reflink. On Unix, Dorn recreates symlinks within the install
prefix.
On Windows, it copies the contents those links point to. Dorn records which
files each package installed and what their contents should be. It uses those records,
called receipts, to verify an installation and leave locally modified files
in place when you uninstall a package.
