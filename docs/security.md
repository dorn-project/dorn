# Dorn Security and Threat Model

This document describes Dorn's security properties, trust boundaries, supply
chain controls, and known limitations.

## 1. Assets

Dorn protects the following assets on developer and CI machines:

- **Content-Addressed Store (CAS):** immutable source archives and build
  artifacts stored under `<cache-dir>/cas/objects/`.
- **Binary Cache Index:** mappings from `dorn-buildkey-v1` keys to artifact
  manifests under `<cache-dir>/binary-cache/index-v1/`.
- **Install Prefixes:** materialized headers, libraries, and binaries plus
  per-package receipts under `<prefix>/.dorn/receipts/`.
- **Project Inputs:** `dorn.toml` manifests and deterministic `dorn.lock` v1
  lockfiles.

## 2. Trust Boundaries

| Boundary | Enforcement |
| --- | --- |
| Registry metadata (local & sparse HTTP) | Optional Ed25519 `verify_strict` over exact index bytes against manifest-pinned `trusted-keys`. Advertised keys in `config.toml` are never trusted automatically. |
| Source archive download & staging | Streamed through `LocalCas::put_reader_expect` to verify the locked BLAKE3 digest before publication. `dorn-build::staging` rejects path traversal (`..`), absolute paths, special files, collisions, and symlinks escaping the staged tree. |
| Remote binary cache | Lookup requires a detached Ed25519 signature over `dorn-remote-cache-v1\n<path>\n<index-bytes>` matching a manifest-pinned key in `[cache].trusted-keys`. Every imported manifest and file blob is digest-verified before local publication. Unsigned or untrusted entries are rejected. |
| Foreign adapters (Conan & vcpkg) | Static parsing only (`dorn-migrate`); foreign Python (`conanfile.py`) and CMake (`portfile.cmake`) recipes are never executed. Upstream SHA-256/SHA-512 pins are verified during migration/import before pinning BLAKE3 digests in `dorn.lock`. |
| Recipe argv steps | Executed inside `bubblewrap` (Linux) or `sandbox-exec` (macOS) with network and filesystem isolation. Missing sandboxes fail closed; `--allow-unsandboxed` is required to opt in explicitly. Dorn never falls back after a sandbox failure. |
| Prefix installation & uninstall | Preflight validates absolute paths, refuses cache-root overlap, and rejects file ownership conflicts. `dorn install --verify` detects post-install drift; `dorn uninstall` refuses to delete modified files. |
| Memory safety & dependencies | All workspace crates set `unsafe_code = "forbid"`. HTTPS uses `ureq` with `rustls` and `webpki-roots` (standard TLS certificate validation; no insecure bypass flags). Dependencies are audited with `cargo deny check`. |

## 3. Threats Mitigated

- **Tampered archives or mirrors:** Detected by BLAKE3 verification against
  `dorn.lock` before any bytes are published to CAS or extracted.
- **Compromised remote cache server:** Rejected unless signed by a
  manifest-pinned Ed25519 key binding the artifact manifest digest to the exact
  `dorn-buildkey-v1` path.
- **Malicious archive extraction (Zip Slip / symlink escape):** Rejected by
  `dorn-build::staging` in a sibling temporary directory before atomic rename.
- **CAS corruption or partial writes:** Objects are written to temporary files
  and renamed atomically after hashing; `dorn cache verify` rehashes all stored
  objects. Installs never mutate CAS objects (relocation operates on private
  copies only).
- **Arbitrary code execution during metadata import:** Eliminated for Conan and
  vcpkg imports by static parsing.

## 4. Threats Out of Scope / Residual Risks

- **Upstream build scripts:** CMake, Meson, Autotools, and MSBuild scripts run
  during source builds execute arbitrary commands with the user's privileges.
  Review dependencies and use signed binary caches when building untrusted code.
- **Unsigned registries:** If a manifest omits `trusted-keys` on a registry
  alias, index metadata is not signature-verified (archive checksums in
  `dorn.lock` still apply).
- **Freshness / rollback protection:** Ed25519 index signatures provide
  authenticity, not TUF-style timestamp/snapshot rollback protection. Commit
  `dorn.lock` and run `dorn lock --locked` in CI to prevent unexpected version
  changes.
- **Windows recipe argv steps:** No native OS sandbox is wired on Windows yet;
  recipe argv steps require explicit `--allow-unsandboxed` opt-in.
- **vcpkg upstream SHA-512 pins:** Stored only for source builds, not in
  `dorn.lock`; archive drift at an unchanged URL is not detected on a binary
  cache hit.

## 5. Hardening Checklist for Users

1. Commit `dorn.lock` and run `dorn lock --locked` in CI.
2. Pin `trusted-keys = ["ed25519:..."]` on every registry alias and `[cache]`
   remote that supports signing.
3. Keep `bubblewrap` installed on Linux build hosts and avoid
   `--allow-unsandboxed` in CI.
4. Periodically run `dorn cache verify` and `dorn install --verify`.
5. Run `cargo deny check` when updating Rust dependencies in Dorn itself.
