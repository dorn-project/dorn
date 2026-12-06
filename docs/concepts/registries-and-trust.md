---
title: Registries and trust
description: Understand how Dorn checks registry snapshots and remote build artifacts.
---

# Registries and trust

A registry lists available versions, their dependencies, and their source
locations. The registry you choose is an input to dependency
resolution. Choose it before you create a lockfile, and review changes to
the registry identity and source URLs when you update the lockfile.

## How registry verification works

A Git registry stores package metadata in snapshots. When Dorn locks
dependencies, it records the exact SHA-256 Git commit and the BLAKE3 digest
of the registry manifest. When it reads the locked snapshot again, it
verifies that manifest and checks package metadata, recipes, and patches
against their recorded digests.

Dorn also checks the source archive's BLAKE3 digest and any upstream
SHA-256 or SHA-512 checksum the release provides. A mirror can supply the
same verified contents. These checks protect against changes to the locked
data, but don't establish who published it or whether the publisher is
trustworthy.

## How a binary cache differs

A remote binary cache serves built artifacts, not package metadata for
resolution. Dorn checks that a cache entry matches the requested build
and that its Ed25519 signature matches a public key you chose. It also
verifies the downloaded contents. Registry digests aren't signatures, and
choosing a registry doesn't authorize a cache operator to supply binaries.

See [secure your builds](../guides/security.md) for practical trust
decisions and verification steps.
