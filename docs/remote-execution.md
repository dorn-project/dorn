# Remote execution specification (X2)

**Status:** Proposed specification. ROADMAP item **X2** remains deferred until the
open questions in Section 7 are resolved; no remote execution runtime is
implemented yet.

## Scope and relationship to existing contracts

Dorn orchestrates existing build systems (`cmake`, `meson`, `autotools`, and
`recipe`); it is not a distributed action-graph build system
([ARCHITECTURE.md](../ARCHITECTURE.md), Section 1–2). Remote execution in Dorn
dispatches whole package `BuildUnit`s (source staging, configure, build, staged
install, and artifact capture) rather than individual compiler invocations.

This specification builds directly on existing contracts:

- `dorn-cas`: BLAKE3 `Digest` content-addressed storage (`objects/<2>/<62>`)
  and `LocalCas::put_reader_expect` verification.
- `dorn-abi`: `abi-v1` canonical ABI fingerprints.
- `dorn-cache`: `dorn-buildkey-v1` dependency-aware build keys, `ArtifactManifest`
  schema 1 (`non_hermetic`, `relocation_prefixes`, sorted `ArtifactFile` list),
  and K2 `RemoteBinaryCache` pinned-key Ed25519 signing.
- `dorn-build`: `BuildUnit` execution, Linux `bubblewrap` sandboxing (N6), and
  X1 Linux cross-compilation.

---

## 1. Threat model

### Assets

- **Consumer hosts** (developer workstations and CI runners) materializing
  remotely built binaries into local prefixes.
- **Shared binary caches** (K2 `RemoteBinaryCache`) storing signed artifacts
  reused across machines.
- **Client secrets** (SSH keys, registry tokens, signing seeds, local source
  outside the build unit), which must never leave the client.
- **Worker hosts** executing builds for potentially multiple projects or tenants.

### Trust boundaries

| Actor | Trust assumption |
| --- | --- |
| **Client (orchestrator)** | Trusted locally. Holds `dorn.lock`, verified source digests, pinned registry keys, pinned cache/builder keys, and `LocalCas`. |
| **Upstream build code** | **Untrusted.** Even when archive BLAKE3 digests match `dorn.lock`, CMake/Meson/Autotools scripts and `dorn-recipe` argv steps execute arbitrary code that may attempt network exfiltration, host reads, cross-job contamination, or nondeterminism. |
| **Remote worker / scheduler** | **Untrusted for integrity** unless its result attestation is signed by a client-pinned builder key. **Untrusted for confidentiality** of client-local secrets (never send credentials or signing seeds to workers). |
| **Network and remote cache** | **Untrusted.** HTTPS is required for transport, but all integrity and authenticity checks rely on BLAKE3 digests and Ed25519 signatures, never transport security alone. |

### Threats and mitigations

| Threat | Mitigation |
| --- | --- |
| Compromised worker returning trojanized outputs | Client verifies Ed25519 execution attestation against manifest-pinned builder keys; optional multi-worker determinism checks (Section 6). |
| Key-substitution / cache poisoning (valid artifact for build A served as build B) | Domain-separated Ed25519 signature binds `build_key`, `worker_env_digest`, and `manifest_digest` (Section 4), consistent with K2. |
| Undeclared host inputs leaking into builds (host headers, PATH tools, locale, clock) | Content-addressed worker environment bundles (`worker-env-v1`, Section 2) and strict OS isolation (Section 3). |
| Cross-job contamination on reused workers | Ephemeral per-unit sandboxes with read-only input mounts and clean scratch directories torn down after each unit. |
| Exfiltration or SSRF by upstream build scripts | Default-deny network isolation during execution (no outbound internet, loopback, or cloud metadata access). |
| Resource exhaustion (fork bombs, disk/CPU/wall-clock DoS) | Worker-enforced CPU, memory, PID, disk, and timeout quotas; client-enforced artifact and log size limits. |
| Replay / rollback of old signed outputs | Same limitation as G3 and K2: Ed25519 signatures prove authenticity and input binding, not freshness or revocation. Key rotation uses overlapping pins in `dorn.toml`. |

---

## 2. Worker input declaration and content addressing

### Why `abi-v1` and `dorn-buildkey-v1` are insufficient

`BuildKey::compute` (`dorn-buildkey-v1`) hashes `package`, `source_checksum`,
`abi_fingerprint` (`abi-v1`), ordered `options`, and sorted `dependency_keys`.
`abi-v1` records compilation target, compiler family and banner version, build
profile, flags, C++ standard/stdlib, and C runtime (plus `dorn.msvc-toolset` or
Apple SDK path/version in options). It does **not** pin:

- the exact compiler binary tree and its internal headers/libraries,
- the target sysroot or OS SDK file tree,
- host build tools (`cmake`, `ninja`, `meson`, `python3`, `make`, `sh`,
  `pkg-config`), or
- the worker's execution environment (`PATH`, locale, timezone, virtual mount
  layout).

Two workers reporting identical `abi-v1` fingerprints can still fail or emit
different bytes if their patch-level headers, sysroots, or CMake versions differ.

### Worker environment descriptor (`worker-env-v1`)

Every remote build request must reference a canonical, content-addressed
`WorkerEnv` descriptor hashed with BLAKE3 (`worker_env_digest`). Following
`abi-v1` and `dorn-buildkey-v1` conventions (ADR-2, ADR-3), the descriptor is encoded
as canonical line-oriented UTF-8 text beginning with `worker-env-v1\n`, with
fixed field order, `escape_default()` values, and sorted collections (never
serde or `Debug`):

| Field | Type | Description |
| --- | --- | --- |
| `exec-target` | `Target` | Worker host triple (`<arch>-<os>[-<env>]`), distinct from the compilation `target` to support X1 cross-compilation. |
| `isolation-profile` | String | Declared isolation mechanism and version (e.g. `linux-bwrap-v1`, `linux-oci-v1`, `macos-vm-v1`, `windows-hyperv-v1`). |
| `toolchain` | `BundleRef` | Compiler driver, linker, archiver, and runtime support files, plus canonical mount root. |
| `sysroot` | Optional `BundleRef` | Target headers and system libraries (Linux cross sysroot, macOS SDK, Windows Kits + VC CRT/STL). |
| `host-tool` (repeated, sorted by name) | `(name, version, BundleRef)` | Backend tools (`cmake`, `ninja`, `meson`, `make`, `sh`, `pkg-config`, `python3`). |
| `env` (repeated, sorted by key) | `(key, value)` | Closed environment map (`PATH`, `LC_ALL=C`, `TZ=UTC`, `SOURCE_DATE_EPOCH`). No host environment inheritance. |

### `BundleRef` variants

1. **CAS tree (`cas:<blake3-hex>`)**: BLAKE3 digest of a canonical tree manifest
   (same sorted slash-relative file list and mode representation as
   `ArtifactManifest`) whose blobs live in CAS. Preferred for all redistributable
   Linux toolchains, sysroots, and host tools.
2. **Attested platform image (`image:<digest>`)**: explicit non-redistributable
   reference (e.g. an OCI image digest or signed OS/SDK image digest) for
   proprietary toolchains/SDKs that cannot be uploaded to a shared CAS (macOS
   Xcode SDK, Windows Kits / MSVC). The descriptor marks these explicitly so
   clients know the worker must pre-provision them and image provenance is part
   of worker trust.

### Relationship to `dorn-buildkey-v1`

`dorn-buildkey-v1` remains unchanged for local builds. Remote execution defines an
**execution key**:

```text
exec-key-v1 = BLAKE3(
    "exec-key-v1\n"
    "build-key=" <dorn-buildkey-v1> "\n"
    "worker-env=" <worker-env-v1-digest> "\n"
    "backend-rev=" <backend-revision> "\n"
)
```

Whether `worker_env_digest` stays separate from `dorn-buildkey-v1` (allowing verified
remote builds to populate the K2 `dorn-buildkey-v1` cache) or requires a future
build-key version is an open owner decision (Section 7, Q1).

---

## 3. Isolation requirements per OS

### Baseline invariants (all platforms)

1. **No network during execution:** Disable outbound internet, worker loopback,
   and cloud metadata endpoints (`169.254.169.254`, `fd00:ec2::254`). Sources and
   dependency artifacts are pre-staged from CAS before the sandbox starts.
2. **Read-only inputs, ephemeral outputs:** Mount source tree, private
   dependency prefixes, toolchain, sysroot, and host tools read-only. Grant write
   access only to per-unit ephemeral `DORN_BUILD_DIR`, `DORN_INSTALL_DIR`, and
   scratch `TMPDIR`/`TMP`/`TEMP` (inside `DORN_BUILD_DIR`).
3. **Canonical virtual paths and clean environment:** Clear host environment
   variables and mount inputs at fixed canonical paths (e.g. `/dorn/src`,
   `/dorn/deps/<n>`, `/dorn/build`, `/dorn/install`) so host paths do not leak
   into debug info, rpaths, or generated pkg-config/CMake files.
4. **Process and resource limits:** Run unprivileged with PID/IPC isolation and
   hard limits on wall-clock time, CPU, memory, open files, and output size.
5. **Fail-closed:** Consistent with ADR-16 / N6, if the required sandbox fails
   to initialize or is unavailable, the worker **must fail the unit** and must
   never fall back to unsandboxed execution. There is no remote equivalent of
   `--allow-unsandboxed`.
6. **Non-hermetic units:** Units marked `non_hermetic = true` (e.g. `dorn-recipe`
   with declared argv steps) are rejected by remote execution by default unless
   explicitly opted in by client policy and preserved in the attestation.

### Per-OS isolation profiles

| OS (x86-64 & ARM64) | Minimum single-tenant isolation | Multi-tenant / untrusted-code isolation | Platform notes |
| --- | --- | --- | --- |
| **Linux** | User, mount, net, PID, IPC, and UTS namespaces + seccomp-bpf + cgroups v2 + `--cap-drop ALL` + `PR_SET_NO_NEW_PRIVS` (extending `crates/dorn-build/src/recipe/sandbox.rs` `bubblewrap`, or rootless OCI/crun). | MicroVM per unit (Firecracker, Cloud Hypervisor, or Kata Containers) with virtio-fs/CAS staging and no network device. | Full CAS-backed toolchains and sysroots (including X1 cross-compilers) are redistributable. |
| **macOS** | Ephemeral `Virtualization.framework` macOS VM per build unit with read-only base OS + Xcode/SDK image, no external NIC (host-staged virtio-fs or vsock only), destroyed after each unit. | Same (VM boundary per unit). | `sandbox-exec` (Seatbelt) is deprecated and cannot isolate VFS roots or resources reliably. Apple's macOS SLA restricts virtualization to Apple hardware (max 2 VMs per host). |
| **Windows** | Windows Process-isolated Container with Job Object quotas, HNS/firewall network block, read-only VC/SDK volume mounts, and ephemeral scratch volume. | Hyper-V–isolated Windows Container or ephemeral Windows VM per unit with no-network vSwitch. | Job Objects + AppContainer alone do not cleanly isolate registry/system state for CMake/MSVC. Canonicalize long paths (avoid 8.3 `%TEMP%` mismatches) and derive `INCLUDE`/`LIB`/`PATH` via `MsvcEnvironment`. |

---

## 4. Result trust and attestation

Result trust follows the K2 `RemoteBinaryCache` model
([ARCHITECTURE.md](../ARCHITECTURE.md), "Remote binary cache"): clients never
trust keys advertised by a remote endpoint; all verification keys are pinned out
of band in `dorn.toml` as `ed25519:<base64>`, with overlapping pins for rotation.

### Execution attestation (`dorn-remote-exec-v1`)

Workers hold a dedicated Ed25519 builder signing key (separate from registry
signing keys, and optionally separate from K2 cache-push keys). After capturing
`DORN_INSTALL_DIR` into an `ArtifactManifest` (schema 1), the worker produces a
canonical UTF-8 payload and signs it with standard Base64 Ed25519:

```text
dorn-remote-exec-v1
build-key=<dorn-buildkey-v1>
worker-env=<worker-env-v1-digest>
manifest-digest=<blake3-digest-of-artifact-manifest>
isolation-profile=<profile-id>
non-hermetic=<true|false>
```

Build logs (`dorn-<phase>.log`) and timing telemetry are stored as separate CAS
blobs outside the signed `ArtifactManifest` so log differences never perturb
artifact digests.

### Client verification sequence

Before publishing any remotely executed unit to `LocalBinaryCache`, the client
must:

1. Verify the Ed25519 signature over the exact attestation bytes using a key
   pinned in the client's trusted builder key list. Reject unsigned or untrusted
   results.
2. Confirm `build-key` and `worker-env` in the signed attestation match the exact
   request submitted by the client.
3. Fetch the `ArtifactManifest` and every referenced `ArtifactFile.digest` blob
   into `LocalCas` using `LocalCas::put_reader_expect` (verifying every byte
   before CAS publication).
4. Validate `ArtifactManifest` schema 1, relative paths (`validate_path`),
   ELF/Mach-O relocation invariants (ADR-18), and that `non_hermetic` matches the
   attestation and client policy.
5. Publish the local index entry (`index-v1`) last, holding the shared CAS GC
   lock (K3).

### Promotion to K2 `RemoteBinaryCache`

If a remote execution result is promoted to a K2 `RemoteBinaryCache`, the
publisher (either the worker with a K2 signing key or a separate promotion service
after quorum verification) signs the existing K2 payload unchanged:

```text
dorn-remote-cache-v1
index/<2>/<62>
<exact-index-bytes>
```

This keeps K2 cache consumers decoupled from whether an artifact was built
locally (`dorn cache push`) or remotely, while allowing stricter admission policy
(e.g. quorum checks) before shared-cache publication.

---

## 5. Cache interaction

1. **Read-before-execute order:** For each `BuildUnit`, the planner checks:
   1. `LocalBinaryCache` (exact `BuildKey`, then local ABI-relaxed candidates per
      ADR-3 / A2),
   2. K2 `RemoteBinaryCache` (exact `BuildKey` only, verified by pinned keys),
   3. Remote execution (only on a miss in both).
2. **CAS deduplication and GC safety:** Before dispatching a unit, the client
   checks which source and dependency CAS digests are missing from the remote CAS
   and uploads only missing blobs. Client downloads run under the shared CAS GC
   lock so concurrent `dorn cache gc` cannot sweep in-flight blobs.
3. **No-clobber immutability:** Remote workers and promotion services must upload
   blobs before index/signature files and use conditional writes
   (`If-None-Match: *` on HTTPS), refusing to overwrite differing manifests for
   an existing `BuildKey` (preserving K2 and `Error::Conflict`).
4. **`non_hermetic` segregation:** Artifacts with `non_hermetic = true` must not
   be published to a shared K2 remote cache by default.
5. **Exact-key and `--offline` discipline:** Remote execution and remote cache
   lookups are exact-key only (ABI relaxation remains local-only). `--offline`
   forbids remote execution unconditionally.

---

## 6. Determinism checks

C and C++ builds frequently embed nondeterministic data (timestamps in
`__DATE__`/`__TIME__`, `ar` mtimes, build-directory paths in `__FILE__`/DWARF/PDB,
PE timestamps, Mach-O UUIDs, or parallel codegen ordering). Nondeterminism both
breaks cross-worker verification and triggers no-clobber `Error::Conflict` errors
when multiple builders target the same `BuildKey`.

### Worker-side normalization

- Fixed virtual mount paths (`/dorn/src`, `/dorn/build`, `/dorn/install`).
- Deterministic environment: `SOURCE_DATE_EPOCH=0`, `LC_ALL=C`, `TZ=UTC`,
  `ZERO_AR_DATE=1` (macOS), deterministic archive flags (`ar D` on GNU binutils).
- Compiler/linker flags where supported by the toolchain:
  - GCC/Clang: `-ffile-prefix-map=<build>=.`, `-fdebug-prefix-map=<build>=.`,
    `-Wl,--build-id=none` (or content-hashed build IDs on ELF).
  - MSVC/clang-cl: `/Brepro`, `/experimental:deterministic`, `/pathmap`.

### Verification modes

- **Spot-check / audit mode (`--verify-determinism`):** Build a unit twice on
  independent workers (or once locally and once remotely) with identical
  `(build_key, worker_env_digest)` and require byte-identical `ArtifactManifest`
  digests.
- **M-of-N quorum promotion (high-assurance):** Dispatch the same unit to 2+
  independent workers (distinct keys/operators) and promote to K2
  `RemoteBinaryCache` only when all signed attestations agree on
  `manifest-digest`.
- **Mismatch handling:** On any manifest digest mismatch for the same
  `(build_key, worker_env_digest)`, fail closed: do not publish to K2, surface
  the differing `ArtifactFile` paths and digests for diagnosis, and mark the
  package/backend for investigation.
- **Explicit opt-out:** Packages with irreducible upstream nondeterminism must
  opt out of quorum checks explicitly and either stay local-only or pin a single
  trusted builder key.

---

## 7. Open questions for the owner

The following decisions are needed before implementing X2:

1. **Keying model:** Should `worker_env_digest`
   remain in a separate `exec-key-v1` (so verified remote builds can populate the
   existing `dorn-buildkey-v1` K2 cache for local builds), or be folded into a future
   build-key version (strictly isolating local and remote cache entries unless local
   builds also declare a `worker-env-v1`)?
2. **Worker protocol:** Should Dorn define a minimal Dorn-native HTTPS + CAS
   worker protocol (matching K2's dependency-light HTTP model), or adopt Bazel's
   Remote Execution API (REAPI v2 over gRPC/protobuf)?
3. **Platform rollout and proprietary SDKs:** Should X2 start Linux-only
   (matching X1 cross-compilation, where toolchains and sysroots are freely
   CAS-addressable), or include macOS/Windows `image:<digest>` workers in the
   first milestone?
4. **Trust and K2 promotion policy:** Is a single client-pinned builder key
   sufficient to accept results and publish to K2, or should M-of-N quorum
   attestation be required before promoting remote builds to a shared cache?
5. **Allowed backends on remote workers:** Should remote execution support all
   sandboxed backends (`cmake`, `meson`, `autotools`, `recipe`) from the start,
   or restrict initial remote builds to `recipe` (without argv steps) and
   CMake/Meson?
6. **Determinism mismatch policy:** During initial rollout, should a determinism
   check mismatch fail the build hard or warn and skip shared K2 cache
   publication?
