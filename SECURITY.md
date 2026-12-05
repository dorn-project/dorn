# Security Policy

## Supported Versions

Dorn is preparing for its first public release (`0.1.0`). Security fixes are
applied to the latest release series on `main`.

| Version | Supported |
| --- | --- |
| `0.1.x` | Yes |
| `< 0.1.0` | No (pre-release development) |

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

Dorn enforces strict integrity and memory-safety boundaries:

- All workspace crates forbid `unsafe` Rust (`unsafe_code = "forbid"`).
- Source archives and remote binary cache objects are verified against expected
  BLAKE3 digests before publication into the content-addressed store (CAS).
- Registry indexes and remote binary cache manifests support Ed25519 signature
  verification (`verify_strict`) using manifest-pinned `trusted-keys`.
- Foreign Conan and vcpkg adapters perform static parsing only and never execute
  foreign Python or CMake scripts.
- Declarative recipe argv steps run inside an OS sandbox (`bubblewrap` on Linux,
  `sandbox-exec` on macOS) unless the user explicitly opts in via
  `--allow-unsandboxed`.

Upstream build scripts (CMake, Meson, Autotools, MSBuild) execute with the
invoking user's privileges during source builds and are explicitly in the user's
trusted computing base. See [docs/security.md](docs/security.md) for the full
threat model.
