# Security policy

This policy explains how to report a vulnerability and what security guarantees
Dorn provides. For help choosing trusted sources and verifying installed files,
see [Secure your builds](docs/guides/security.md).

## Supported versions

Security fixes are applied to the latest release series.

| Version | Supported |
| --- | --- |
| `0.1.x` | Yes |
| `< 0.1.0` | No |

## Report a vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Report vulnerabilities privately through GitHub Security Advisories:

- <https://github.com/dorn-project/dorn/security/advisories/new>

Include:

- A description of the vulnerability and the affected component, such as the
  registry client, cache, build process, or installer.
- Steps to reproduce or a minimal proof of concept.
- Affected Dorn version, host OS, and architecture.
- Any suggested mitigation or patch.

### Response timeline

- **Acknowledgement:** within 3 business days.
- **Triage and severity assessment:** within 7 business days.
- **Fix and coordinated disclosure:** as soon as a verified fix is ready, with
  credit to the reporter unless anonymity is requested.

## Scope and trust model

### Assets

Dorn protects the following assets on developer and CI machines:

- **Local cache:** immutable source archives and build artifacts, plus the
  index that maps build keys to artifact manifests.
- **Install prefixes:** installed headers, libraries, and binaries, plus
  receipts that identify the files each package owns.
- **Project inputs:** `dorn.toml` manifests and `dorn.lock` lockfiles.

### Trust boundaries

| Boundary | Enforcement |
| --- | --- |
| Registry metadata | Git locks pin the exact commit and canonical manifest BLAKE3 digest; the manifest pins each package shard and release metadata pins recipes and patches. Local/sparse registry clients rely on the configured index for metadata. |
| Source archive download and extraction | Dorn verifies the archive against the locked BLAKE3 digest before caching it. Extraction rejects path traversal, absolute paths, special files, path collisions, and symlinks that would escape the extraction directory. |
| Remote binary cache | Dorn checks that a trusted Ed25519 key in `[cache].trusted-keys` signed the entry for the requested build key. It checks the digest of each artifact manifest and file before adding it to the local cache. |
| Conan and vcpkg imports | Dorn parses foreign metadata without executing Python or CMake recipes. When you use `--fetch` to import a recipe, Dorn verifies the upstream checksum before recording a BLAKE3 digest. |
| Recipe argv steps | Executed inside `bubblewrap` (Linux) or `sandbox-exec` (macOS) with network and filesystem isolation. Missing sandboxes fail closed; `--allow-unsandboxed` is required to opt in explicitly. Dorn never falls back after a sandbox failure. |
| Prefix installation & uninstall | Preflight validates absolute paths, refuses cache-root overlap, and rejects file ownership conflicts. `dorn install --verify` detects post-install drift; `dorn uninstall` refuses to delete modified files. |
| HTTPS connections | Dorn uses standard TLS certificate validation. It doesn't offer a flag to bypass certificate checks. |

### Threats Dorn mitigates

- **Tampered archives or mirrors:** Detected by BLAKE3 verification against
  `dorn.lock` before Dorn caches or extracts an archive.
- **Compromised remote cache server:** A server can't substitute an artifact
  unless it has a valid signature binding that artifact manifest to the
  requested build key.
- **Malicious archive extraction:** Dorn validates extraction paths in a
  temporary directory before moving the extracted files into place.
- **Local cache corruption or partial writes:** Dorn hashes the contents
  before moving a complete file into the cache. Run `dorn cache verify` to
  recheck cached contents. Dorn adjusts installation paths only in private
  copies, not in the cache.
- **Arbitrary code execution during metadata import:** Eliminated for Conan and
  vcpkg imports by static parsing.

### Threats out of scope and residual risks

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
