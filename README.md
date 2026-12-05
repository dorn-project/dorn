# Dorn

Dorn is a deterministic, source- and target-aware package manager for C and
C++, written in Rust. It locks dependencies across targets, reuses compatible
binary artifacts when available, and builds from verified sources when needed.
It orchestrates existing build systems rather than replacing them.

## Features

- Declarative `dorn.toml` manifests, workspaces, and a single `dorn.lock` with
  package sources, versions, checksums, and per-target dependency graphs.
- Automatic resolution that preserves compatible locked versions, with
  `--locked` to check for changes and `--offline` to avoid HTTP requests.
- Signed Git registries (`git-index/v1`, opt-in `dorn-project/registry`
  default), local registries, and sparse HTTPS registries with manifest-pinned
  signing keys. Static Conan and vcpkg imports do not execute foreign recipes.
- ABI-aware artifact selection, content-addressed storage, and signed remote
  binary caches. Installation receipts support verification and safe uninstall.
- CMake, Meson, Unix Autotools, Windows MSBuild, and Dorn recipes for source
  builds. Backend and toolchain coverage varies by platform.
- CycloneDX 1.5 SBOM export, compiler command databases where supported, and
  CMake toolchain files and presets for consumers.

## Platform support

| Natively verified host | Verified examples |
| --- | --- |
| Linux x86-64 | Build, install, and link; GCC and Clang; ELF relocation; cross-build to Linux AArch64 with a suitable sysroot. |
| Windows x64 (MSVC) | CMake and MSBuild, shared-library installation and DLL consumers; clang-cl recipe coverage on x64. |
| macOS arm64 | Apple clang, CMake/Meson/Autotools, shared-library relocation, and recipe sandboxing. |

Windows ARM64 has MSBuild cross-build coverage only, not native validation.
ReFS block cloning was verified on a VHDX, not on Dev Drive. See the
[roadmap](ROADMAP.md) for backend-specific gaps.

## Install from source

Dorn requires Rust **1.85** or newer. From the repository root:

```sh
cargo install --path crates/dorn-cli --locked
dorn --help
```

Install a target-appropriate C/C++ toolchain and the package's build tools for
source builds. The lock-only quickstart does not need them.

## Quickstart

Run these commands from the checkout:

```sh
cd examples/offline
dorn lock --offline
dorn lock --offline --locked
dorn sbom --offline
```

The [offline example](examples/offline/README.md) resolves a dependency from
the local index, writes `dorn.lock`, and exports the locked graph. Its index is
a metadata fixture; it does not ship a buildable source archive.

For a complete offline C library publish, build, install, link, verify, and
uninstall walkthrough (requiring only a C compiler), see the
[C recipe example](examples/c-recipe/README.md). For signed Git registry
(`git-index/v1`) locking, snapshot pinning, and offline replay, see the
[Git registry example](examples/git-registry/README.md).

For a new project, `dorn init` creates a manifest. After declaring a registry
and dependencies, run `dorn install`. It creates a missing lock, builds or
reuses artifacts, and installs to `.dorn/prefix` for the host target by
default. Commit the project's manifest and lock together.

## Documentation

- [Getting started](docs/getting-started.md) — installation, quickstarts, and shell completions (`dorn completions`)
- [Core concepts](docs/concepts.md) — universal locks, CAS, ABI fingerprints, build keys, and receipts
- [Manifest and lockfile reference](docs/manifest-and-lock.md) — `dorn.toml`, `dorn.lock`, and `recipe.toml`
- [Configuration and environment](docs/configuration.md) — `config.toml`, precedence, `dorn config`, and exit codes
- [Registries and binary caches](docs/registries.md) — local/sparse TOML registry v1, Git registry v1, publishing, and cache commands
- [Migrating from Conan or vcpkg](docs/migration.md) — static project and recipe import (`dorn migrate`)
- [Troubleshooting](docs/troubleshooting.md) — common errors and recovery steps
- [Security and threat model](docs/security.md) and [SECURITY.md](SECURITY.md) — trust boundaries and vulnerability reporting
- [Release packaging and checklist](dist/README.md) — local release builds, installers, key rotation, tagging, and crates.io publish order
- [Architecture](ARCHITECTURE.md) — subsystem contracts and encoding versions

## Architecture

Dorn resolves the manifest to a universal lock, projects it to a target, then
plans against that target's toolchain, ABI, and cache. Cache misses fetch and
verify locked source bytes before building. The installer materializes the
resulting artifacts and records receipts. See [ARCHITECTURE.md](ARCHITECTURE.md)
for contracts, encoding versions, and command behavior.

| Crates | Responsibility |
| --- | --- |
| `dorn-cli` | CLI dispatch and workflow orchestration |
| `dorn-core`, `dorn-manifest`, `dorn-lockfile`, `dorn-recipe` | Identities, targets, project inputs, locks, and recipe schemas |
| `dorn-registry`, `dorn-migrate`, `dorn-resolver` | Registry access, static imports, and version selection |
| `dorn-planner`, `dorn-toolchain`, `dorn-abi` | Build planning, toolchain discovery, and ABI compatibility |
| `dorn-build`, `dorn-install` | Source builds, artifact staging, prefix installation, and receipts |
| `dorn-cache`, `dorn-cas` | Build keys, artifact indexing, and content-addressed storage |

## Benchmark highlights

Published measurements are **Linux x86-64 only** and were recorded under the
former name, Boba. The [benchmark hub](bench/README.md) has reproduction
commands, methodology, and raw results.

**Solver.** The [final report](bench/results/solver/2026-12-05-linux-x86_64-solver-final.md)
shows the five-second compile-miss gap above the proven optimum, not the full
lexicographic objective. A dash means no safe gap could be calculated (no
incumbent or no proof). The adaptive column was measured in the research
harness, not during a full CLI install.

| Graph | PubGrub | Resolvo | Exact | Hybrid | Adaptive | Clingo | RC2 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| chain-4000 | 137795 | 86902 | 0 | 2537 | 0 | — | — |
| diamonds-4000 | 139982 | 88248 | 0 | 1005 | 0 | — | — |
| hubs-4000 | 131571 | 91530 | 0 | 1739 | 0 | — | — |
| modular-4000 | 135367 | 79982 | — | 33092 | 0 | — | — |
| conflicts-4000 | 74450 | 0 | 0 | 0 | 0 | — | — |

**Package managers.** The [comparison report](bench/results/compare/2026-12-05-linux-x86_64.md)
reports wall time in seconds as median [min, max] over five repeats. Resolution
below is for the large, lower-only graph (64 packages × 8 versions); build and
reuse measure real libraries. Build phases are not identical across tools.

| Tool | Resolve (s) | Cold build (s) | Binary reuse (s) |
| --- | --- | --- | --- |
| Dorn | 0.014 [0.013, 0.018] | 9.384 [9.247, 9.849] | 0.028 [0.028, 0.037] |
| Conan | 1.200 [1.199, 1.234] | 11.811 [10.846, 13.131] | 0.340 [0.330, 0.442] |
| vcpkg | 11.326 [11.129, 11.776] | 14.175 [13.942, 14.506] | 1.690 [1.678, 1.765] |
| Spack | 24.194 [22.078, 24.595] | 30.530 [29.701, 35.211] | 1.406 [1.383, 1.466] |

## Known limitations

- [Remote execution](docs/remote-execution.md) is specification-only. Remote
  binary caching is implemented; publishing packages is local-only.
- The default `dorn-project/registry` Git registry is opt-in via
  `[registries.default]` with `protocol = "git"` (using the staging signing key
  until the first public release). Building Git registry releases that require
  recipe or patch sidecars, or `strip_components != 1`, fails explicitly until
  sidecar staging lands.
- Static adapters accept a subset of Conan and vcpkg recipes; unsupported
  versions may require reviewed overlays. vcpkg Git-tree registries are not
  supported, and its upstream SHA-512 pins are not stored in the lock:
  archive drift at an unchanged URL is not detected on a binary cache hit.
- Upstream build scripts are trusted. Dorn recipe argv steps use a sandbox
  where supported and require explicit opt-in otherwise.
- The pre-release rename deliberately invalidated pre-rename locks, caches,
  and signatures. Re-create them with Dorn.

See [CONTRIBUTING.md](CONTRIBUTING.md) for development and validation.

## License

Licensed under either the [MIT License](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE), at your option.
