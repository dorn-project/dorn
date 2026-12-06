# Changelog

All notable changes to Dorn are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0]

First public release.

### Added

- **CLI ergonomics & diagnostics**:
  - Actionable error formatting with `error:`, chained `caused by:`, and
    context-specific `hint:` lines.
  - Global `--color <auto|always|never>` flag with TTY detection, `NO_COLOR`,
    and `CLICOLOR_FORCE`.
  - `dorn completions <bash|zsh|fish|powershell|elvish>` shell completion
    generator (works even if user config is invalid).
  - `dorn config [--json]` to inspect effective configuration, cache roots, and
    value precedence (`cli`, `env`, `config-file`, `default`).
  - User configuration file support (`DORN_CONFIG` or platform default
    `config.toml`) for `cache-dir`, `offline`, and `color` (strictly rejecting
    unknown/solver keys).
- **Security & supply chain**:
  - `SECURITY.md` vulnerability reporting policy and `docs/security.md` threat
    model.
  - `deny.toml` (`cargo-deny`) configuration covering advisories, licenses,
    bans, and sources.
- **Git registry (`git-index/v1`) & `dorn-project/registry`**:
  - SHA-256 Git registry client (`protocol = "git"`) with shallow
    blobless caching, batched metadata reads, commit and manifest digest pinning,
    metadata-only locking, offline replay, and BLAKE3, SHA-256, and SHA-512 verification.
  - Opt-in default `dorn-project/registry` configuration via
    `[registries.default]` with `protocol = "git"`.
  - Lockfile `[[registry]]` snapshot records, per-package `sha512` and
    `[package.provenance]`, and CycloneDX 1.5 SBOM `SHA-512` + license export.
  - `dorn-index` maintainer CLI (`build`, `verify`) and
    runnable local Git registry walkthrough in `examples/git-registry/`.
- **Documentation & examples**:
  - User guides under `docs/`: `getting-started.md`, `concepts.md`,
    `manifest-and-lock.md`, `configuration.md`, `registries.md`,
    `migration.md`, and `troubleshooting.md`.
  - Runnable offline C library + consumer example in `examples/c-recipe/` and
    Git registry example in `examples/git-registry/`.
- **Release packaging & installers**:
  - Prebuilt Linux, macOS, and Windows binaries for x64 and ARM64, with SHA-256
    checksums and GitHub build provenance attestations.
  - Shell and PowerShell installers that verify the downloaded archive and
    install without Rust.
  - Homebrew, Scoop, and WinGet manifests generated from the release checksums.

### Core functionality

- Declarative `dorn.toml` manifests, workspaces, and deterministic universal
  lockfiles (`version = 1`) with automatic adaptive resolution.
- Content-addressed storage (BLAKE3), ABI fingerprints (`abi-v1`),
  dependency-aware build keys (`dorn-buildkey-v1`), and local/remote signed binary
  caches (`dorn cache gc|verify|push`).
- Local and sparse HTTPS Dorn registries (`index = 1`) with checksum verification,
  local publishing (`dorn publish`), and static Conan/vcpkg
  migration (`dorn migrate`).
- Build backends for CMake, Meson, Unix Autotools, Windows MSBuild, and
  declarative Dorn recipes (`recipe = 1`) with fail-closed sandboxing on Linux
  and macOS.
- Prefix installation with relocation (ELF/Mach-O/DLL), receipts,
  `dorn install --verify`, `dorn uninstall`, CycloneDX 1.5 SBOM export
  (`dorn sbom`), and IDE/CMake preset generation (`dorn build --compile-commands`).
- Validated relative symlinks preserved in build artifacts and installs.
