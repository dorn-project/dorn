# Changelog

All notable changes to Dorn are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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
  - Signed SHA-256 Git registry client (`protocol = "git"`) with shallow
    blobless caching, Ed25519 snapshot verification, monotonic rollback
    protection, metadata-only locking, offline replay, and BLAKE3 + SHA-256 +
    SHA-512 verification.
  - Opt-in default `dorn-project/registry` configuration via
    `[registries.default]` with `protocol = "git"` and compiled-in trust root.
  - Lockfile `[[registry]]` snapshot records, per-package `sha512` and
    `[package.provenance]`, and CycloneDX 1.5 SBOM `SHA-512` + license export.
  - `dorn-index` maintainer CLI (`keygen`, `build`, `sign`, `verify`) and
    runnable local Git registry walkthrough in `examples/git-registry/`.
- **Documentation & examples**:
  - User guides under `docs/`: `getting-started.md`, `concepts.md`,
    `manifest-and-lock.md`, `configuration.md`, `registries.md`,
    `migration.md`, and `troubleshooting.md`.
  - Runnable offline C library + consumer example in `examples/c-recipe/` and
    Git registry example in `examples/git-registry/`.
- **Release packaging & installers**:
  - `.github/workflows/release.yml` for Linux (`x86_64`, `aarch64`), macOS
    (`arm64`, `x86_64`), and Windows (`x64`) with `SHA256SUMS.txt` and build
    provenance attestation.
  - Local reproducible release builder (`dist/build-release.sh`).
  - SHA-256-verified installers (`install.sh`, `install.ps1`) and Homebrew,
    Scoop, and Winget manifest templates under `dist/packaging/`.

### Changed

- Upgraded `ed25519-dalek` to `3.0.0` (`curve25519-dalek 5.1.0`) and removed
  the `time` crate in favor of a `std::time::SystemTime` RFC 3339 formatter,
  clearing the `curve25519-dalek` and `time` advisory ignores in `deny.toml`.
- Reset all internally owned Dorn format versions to v1 (`dorn.lock` v1,
  `recipe.toml` v1, `git-index/v1`, `abi-v1`, `buildkey-v1`).
- Prepared workspace version `0.1.0` and updated crate repository/homepage
  metadata to `https://github.com/dorn-project/dorn` (still `publish = false`
  until the coordinator authorizes publication).

## [0.1.0] — Pre-release baseline

Initial feature set established across Phases 0–3:

- Declarative `dorn.toml` manifests, workspaces, and deterministic universal
  lockfiles (`version = 1`) with automatic adaptive resolution.
- Content-addressed storage (BLAKE3), ABI fingerprints (`abi-v1`),
  dependency-aware build keys (`dorn-buildkey-v1`), and local/remote signed binary
  caches (`dorn cache gc|verify|push`).
- Local and sparse HTTPS Dorn registries (`index = 1`) with manifest-pinned
  Ed25519 signatures, local publishing (`dorn publish`), and static Conan/vcpkg
  migration (`dorn migrate`).
- Build backends for CMake, Meson, Unix Autotools, Windows MSBuild, and
  declarative Dorn recipes (`recipe = 1`) with fail-closed sandboxing on Linux
  and macOS.
- Prefix installation with relocation (ELF/Mach-O/DLL), receipts,
  `dorn install --verify`, `dorn uninstall`, CycloneDX 1.5 SBOM export
  (`dorn sbom`), and IDE/CMake preset generation (`dorn build --compile-commands`).
