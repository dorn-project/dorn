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
- **Documentation & examples**:
  - User guides under `docs/`: `getting-started.md`, `concepts.md`,
    `manifest-and-lock.md`, `configuration.md`, `registries.md`,
    `migration.md`, and `troubleshooting.md`.
  - Runnable offline C library + consumer example in `examples/c-recipe/`.
- **Release packaging & installers**:
  - `.github/workflows/release.yml` for Linux (`x86_64`, `aarch64`), macOS
    (`arm64`, `x86_64`), and Windows (`x64`) with `SHA256SUMS.txt` and build
    provenance attestation.
  - Local reproducible release builder (`dist/build-release.sh`).
  - SHA-256-verified installers (`install.sh`, `install.ps1`) and Homebrew,
    Scoop, and Winget manifest templates under `dist/packaging/`.

### Changed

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
