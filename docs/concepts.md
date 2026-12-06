---
title: Core concepts
description: Universal locks, content-addressed storage, ABI fingerprints, and package installation.
---

# Core concepts

Dorn separates **version resolution**, **target planning**, **source building**,
and **prefix installation** into distinct, verifiable steps.

## 1. Universal lock, target projection

`dorn lock` resolves a `dorn.toml` manifest (or workspace) into a single
`dorn.lock` (format v1) covering every declared target in `targets = [...]`.
When you run `dorn fetch`, `dorn build`, `dorn install`, or `dorn sbom`, Dorn
projects the universal lock onto one target triple (the host by default, or
`--target <triple>`).

Resolution is handled by one automatic adaptive engine. There are no
user-facing solver strategy flags, config keys, or environment variables.
Re-running `dorn lock` preserves compatible locked versions; `dorn lock --locked`
fails if the lockfile does not match `dorn.toml`.

## 2. Content-addressed storage (CAS)

Fetched source archives and built artifact blobs are stored in a local
content-addressed store keyed by BLAKE3 digest (`objects/<2>/<62>`). Before a
blob is published into CAS, its digest is verified against the expected digest
from the lockfile or manifest. Installations never mutate CAS objects.

Use `dorn cache verify` to rehash CAS objects and `dorn cache gc [--dry-run]`
to reclaim unreferenced blobs older than one hour.

## 3. ABI fingerprints and build keys

For a given target, Dorn probes available compilers (`dorn toolchain list`) and
derives an explicit ABI fingerprint (`abi-v1`) covering OS, architecture,
compiler family, standard library, and minimum OS/deployment version.

Each package's build key (`dorn-buildkey-v1`) hashes its resolved identity, source
digest, build backend and options, target ABI, and the build keys of its
dependencies. If a compatible artifact already exists in the local binary cache
(or a configured, trusted remote binary cache), Dorn reuses it without
rebuilding.

## 4. Build backends

Dorn orchestrates existing build systems rather than replacing them:

- **CMake**, **Meson**, **Unix Autotools**, and **Windows MSBuild**
- **Dorn recipes (`recipe = 1`)** for declarative static/shared library and
  executable builds without an external build system. Recipe `argv` steps run
  under a sandbox where supported and fail closed unless `--allow-unsandboxed`
  is explicitly passed.

## 5. Materialization and receipts

`dorn install` materializes package files from CAS into an install prefix
(`.dorn/prefix` by default, or `--prefix <dir>`), relocating private outputs
only. Each installed package writes a receipt under
`<prefix>/.dorn/receipts/`.

- `dorn install --verify` checks every installed file against its receipt
  without resolving or building.
- `dorn uninstall <package>` removes unmodified files owned by that package's
  receipts and refuses to delete locally modified files.
