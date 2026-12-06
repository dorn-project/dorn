# Security Policy

## Supported Versions

Security fixes are applied to the latest release series.

| Version | Supported |
| --- | --- |
| `0.1.x` | Yes |
| `< 0.1.0` | No |

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Report vulnerabilities privately through GitHub Security Advisories:

- <https://github.com/dorn-project/dorn/security/advisories/new>

Include:

- A description of the vulnerability and affected component (CLI, registry
  client, CAS, build staging, installer, or packaging).
- Steps to reproduce or a minimal proof of concept.
- Affected Dorn version, host OS, and architecture.
- Any suggested mitigation or patch.

### Response Timeline

- **Acknowledgement:** within 3 business days.
- **Triage and severity assessment:** within 7 business days.
- **Fix and coordinated disclosure:** as soon as a verified fix is ready, with
  credit to the reporter unless anonymity is requested.

## Scope and Trust Model

For advice on choosing trusted sources and verifying installed files, see
[Use Dorn securely](docs/guides/security.md).

This document describes Dorn's security properties, trust boundaries, supply
chain controls, and known limitations.

### Assets

Dorn protects the following assets on developer and CI machines:

- **Content-Addressed Store (CAS):** immutable source archives and build
  artifacts stored under `<cache-dir>/cas/objects/`.
- **Binary Cache Index:** mappings from `dorn-buildkey-v1` keys to artifact
  manifests under `<cache-dir>/binary-cache/index-v1/`.
- **Install Prefixes:** materialized headers, libraries, and binaries plus
  per-package receipts under `<prefix>/.dorn/receipts/`.
- **Project Inputs:** `dorn.toml` manifests and deterministic `dorn.lock` v1
  lockfiles.

### Trust Boundaries

| Boundary | Enforcement |
| --- | --- |
| Registry metadata | Git locks pin the exact commit and canonical manifest BLAKE3 digest; the manifest pins each package shard and release metadata pins recipes and patches. Local/sparse registry clients rely on the configured index for metadata. |
| Source archive download & staging | Streamed through `LocalCas::put_reader_expect` to verify the locked BLAKE3 digest before publication. `dorn-build::staging` rejects path traversal (`..`), absolute paths, special files, collisions, and symlinks escaping the staged tree. |
| Remote binary cache | Lookup requires a detached Ed25519 signature over `dorn-remote-cache-v1\n<path>\n<index-bytes>` matching a manifest-pinned key in `[cache].trusted-keys`. Every imported manifest and file blob is digest-verified before local publication. Unsigned or untrusted entries are rejected. |
| Foreign adapters (Conan & vcpkg) | Static parsing only (`dorn-migrate`); foreign Python (`conanfile.py`) and CMake (`portfile.cmake`) recipes are never executed. Upstream SHA-256/SHA-512 pins are verified during migration/import before pinning BLAKE3 digests in `dorn.lock`. |
| Recipe argv steps | Executed inside `bubblewrap` (Linux) or `sandbox-exec` (macOS) with network and filesystem isolation. Missing sandboxes fail closed; `--allow-unsandboxed` is required to opt in explicitly. Dorn never falls back after a sandbox failure. |
| Prefix installation & uninstall | Preflight validates absolute paths, refuses cache-root overlap, and rejects file ownership conflicts. `dorn install --verify` detects post-install drift; `dorn uninstall` refuses to delete modified files. |
| Memory safety & dependencies | All workspace crates set `unsafe_code = "forbid"`. HTTPS uses `ureq` with `rustls` and `webpki-roots` (standard TLS certificate validation; no insecure bypass flags). Dependencies are audited with `cargo deny check`. |

### Threats Mitigated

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

### Threats Out of Scope / Residual Risks

- **Upstream build scripts:** CMake, Meson, Autotools, and MSBuild scripts run
  during source builds execute arbitrary commands with the user's privileges.
  Review dependencies and use signed binary caches when building untrusted code.
- **Registry origins:** A new resolution trusts its configured registry source.
  Content digests and Git revisions do not establish publisher identity or
  freshness. Commit `dorn.lock` and run `dorn lock --locked` in CI.
- **Windows recipe argv steps:** No native OS sandbox is wired on Windows yet;
  recipe argv steps require explicit `--allow-unsandboxed` opt-in.
- **vcpkg upstream SHA-512 pins:** Stored only for source builds, not in
  `dorn.lock`; archive drift at an unchanged URL is not detected on a binary
  cache hit.
