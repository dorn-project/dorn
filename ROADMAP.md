# Boba roadmap

## Remaining implementation tasks

- Wire a native local install from target-aware resolution through an ABI-keyed cache,
  source builds, and verified prefix materialization.
- Add sparse registry and remote cache trust, CAS maintenance, more backends, and
  richer resolution.
- Add cross-compilation, remote execution, provenance, publishing, and IDE output.

Items are scoped to one agent. **Needs** lists prerequisite IDs; a dash means none.
Platform notes describe the intended implementation or test coverage, not current support.
See [AGENTS.md](AGENTS.md) for claiming and closing an item.

## Phase 0 — Architectural foundation

- [x] **F0** — All crates; needs: —. Define the subsystem DAG and contracts, implement
  local primitives, scaffold CLI and stubs, and add tests, benchmarks, and the CI matrix.
  Platforms: Windows/Linux/macOS on x86-64 and ARM64 in CI; Ubuntu local checks, Windows
  x86-64 GNU cross-build.

## Phase 1 — Local end-to-end on one machine

### Resolution and inputs

- [ ] **M1** — `boba-manifest`; needs F0. Define and evaluate cfg expressions for target
  dependencies; test malformed conditions and explicit targets for all three OSes.
- [ ] **L1** — `boba-lockfile`; needs F0. Define structured edges that identify full
  package identity and can represent target branches; version the format and test
  deterministic output independent of the host.
- [ ] **R1** — `boba-resolver`; needs M1, L1. Implement deterministic version selection
  and conflict diagnostics using the `pubgrub` crate and `MemoryRegistry` tests. Exercise
  prior locks and explicit targets; keep ABI selection out of the solver.
- [ ] **G1** — `boba-registry`; needs F0. Define and implement local fixture-backed
  registry input so local integration can resolve and fetch without HTTP; exercise native
  paths and validate source checksums before importing blobs.

### Toolchain and ABI

- [ ] **T1** — `boba-toolchain`; needs F0. Implement `EnvProbe` for CC/CXX; resolve
  explicit paths and commands with platform-aware executable lookup, including Windows.
- [ ] **T2** — `boba-toolchain`; needs F0. Implement `GccProbe`; read version and target
  on Linux and MinGW Windows, with explicit unsupported behavior where applicable.
- [ ] **T3** — `boba-toolchain`; needs F0. Implement `ClangProbe`; distinguish upstream
  Clang from AppleClang and clang-cl. Cover Linux, macOS, and Windows drivers.
- [ ] **T4** — `boba-toolchain`; needs F0. Implement `AppleProbe` using xcrun for
  AppleClang and SDK discovery on macOS x86-64/ARM64.
- [ ] **T5** — `boba-toolchain`; needs F0. Implement `MsvcProbe` using vswhere and
  Visual Studio tool selection on Windows x86-64/ARM64.
- [ ] **T6** — `boba-toolchain`; needs T5. Add a dedicated clang-cl probe and account
  for Windows MSVC-compatible environment and targets.
- [ ] **A1** — `boba-abi`, `boba-toolchain`; needs T1. Derive `AbiProfile` from
  `Toolchain` plus measured or explicit build inputs. Cover Linux libc/stdlib, Windows
  CRT mode, and macOS deployment target; distinguish unknown from known settings.

### Build and cache

- [ ] **P1** — `boba-cli`; needs F0. Resolve the per-user cache root and configuration
  overrides; implement XDG, macOS user caches, and Windows Local AppData with injectable
  environment inputs.
- [ ] **K1** — `boba-cache`; needs F0. Implement the local `BinaryCache` index with
  atomic publication, corruption handling, and miss/error separation; cover Windows
  no-clobber and file-sharing behavior. Consume the caller-supplied root.
- [ ] **B1** — `boba-build`; needs F0. Implement `CMakeBackend` staged phases and
  test generators, configurations, and spaced paths on Windows/Linux/macOS.
- [ ] **B2** — `boba-build`; needs F0. Implement `MesonBackend` staged phases; test
  executable lookup, install staging, and process error propagation across the three OSes.
- [ ] **B3** — `boba-build`; needs G1. Stage registry sources from CAS and define
  supported archive input; test unsafe paths, links, and case collisions without relying
  on a system archive tool.
- [ ] **B4** — `boba-build`; needs A1, B1, B3, K1. Implement the build executor with
  bounded parallel jobs, dependency readiness, cache hit/fallback, and artifact capture
  into CAS. Test with a fake backend/cache as well as a native CMake smoke fixture.

### Installation

- [ ] **I1** — `boba-install`, `boba-cache`; needs F0. Establish package ownership
  for receipts and validate prefix-relative destinations and conflicts, including Windows
  drive paths, reserved names, case collisions, and macOS case-insensitive volumes.
- [ ] **I2** — `boba-install`; needs I1. Implement Copy with verified bytes and
  executable handling where meaningful; test on Windows/Linux/macOS.
- [ ] **I3** — `boba-install`; needs I2. Implement Hardlink where same-volume and
  immutability requirements are met; test unsupported and cross-volume fallback.
- [ ] **I4** — `boba-install`; needs I3. Implement Linux Reflink where supported by
  the filesystem and preserve the fallback to Hardlink/Copy.
- [ ] **I5** — `boba-install`; needs I3. Implement macOS clone/Reflink where
  supported and preserve the same fallback order.
- [ ] **I6** — `boba-install`; needs I3. Implement or explicitly mark unsupported
  Windows Reflink for relevant filesystems; verify fallback without requiring symlinks.
- [ ] **I7** — `boba-install`; needs I2. Implement ELF RUNPATH relocation on Linux
  without modifying a CAS-backed hardlink.
- [ ] **I8** — `boba-install`; needs I2. Implement Mach-O install_name/rpath handling
  on macOS; account for signatures and preserve the original CAS data.
- [ ] **I9** — `boba-install`; needs I2. Place required Windows DLLs next to
  executables and detect name conflicts without symlink privileges.

### CLI wiring

- [ ] **C1** — `boba-cli`; needs G1, R1. Wire lock to manifest/registry resolution and
  safe lockfile replacement; exercise both explicit and host target selection.
- [ ] **C2** — `boba-cli`; needs C1, P1. Wire fetch to locked sources and local CAS;
  exercise a fresh cache and repeated fetch on native paths.
- [ ] **C3** — `boba-cli`; needs B4, C2. Wire build to toolchain selection and the
  executor; demonstrate a native build, its failure reporting, and a repeat cache hit.
- [ ] **C4** — `boba-cli`; needs C3, I3, I7, I8, I9. Wire install to prefix
  materialization and receipts; verify the sequence on one native runner and add native
  smoke checks for the other OSes as their fixtures become available.

## Phase 2 — Network distribution and richer resolution

- [ ] **G2** — `boba-registry`; needs G1, R1. Specify sparse HTTP index layout and
  implement `SparseHttpRegistry` metadata/source transport against a local HTTP fixture.
  Use identical index bytes across OSes; do not enable unverified production fetching.
- [ ] **G3** — `boba-registry`, `boba-cli`; needs G2, C2. Define registry trust and
  verify index signatures, source checksums, and key rotation/failures before enabling
  production fetch; use cross-platform verification vectors.
- [ ] **K2** — `boba-cache`, `boba-cas`; needs K1, G3, C3. Add remote binary cache
  with HTTP/S3 transport and verified CAS ingestion. Distinguish offline, miss, and
  corruption on every OS.
- [ ] **K3** — `boba-cas`, `boba-cache`; needs K1, C4. Add CAS garbage collection
  based on live references, accounting for in-flight writes and Windows file sharing.
- [ ] **B5** — `boba-build`; needs B4. Implement `AutotoolsBackend` for Linux and
  macOS; document and test any supported Windows shell/tool environment.
- [ ] **B6** — `boba-build`; needs B4, T5. Implement `MsBuildBackend` for Windows
  x86-64/ARM64 with explicit configuration and toolchain paths.
- [ ] **A2** — `boba-abi`, `boba-cache`; needs A1, K1. Define directional ABI
  relaxations (e.g. glibc minimum and Darwin deployment version) and how to look up
  candidates without weakening exact build keys. Keep unsupported cases conservative.
- [ ] **M2** — `boba-manifest`, `boba-cli`; needs C1. Specify and implement
  workspaces with deterministic member selection and shared locking; test native path
  semantics.
- [ ] **R2** — `boba-resolver`; needs R1. Implement feature unification, optional and
  default features, with target-split regression tests.

## Phase 3 — Cross-platform workflows and ecosystem

- [ ] **X1** — `boba-toolchain`, `boba-build`; needs A1, B1, B2, C4. Add host/target
  separation in orchestration, cross-toolchains and sysroots; cover x86-64 ↔ ARM64 and
  document supported host/target pairs.
- [ ] **X2** — `boba-build`, `boba-cache`; needs B4, K2, X1. Define hermetic remote
  execution inputs and worker compatibility; prototype one worker platform without making
  remote execution mandatory.
- [ ] **S1** — `boba-cli`, `boba-lockfile`; needs G3, C4. Export an SBOM from
  resolved package identities and source provenance with platform-independent output.
- [ ] **G4** — `boba-registry`, `boba-cli`; needs G3. Define authenticated publishing
  and signing against a registry protocol; test with a local server on native paths. Do
  not build a hosting service into Boba.
- [ ] **E1** — `boba-build`, `boba-cli`; needs C3, X1. Export
  `compile_commands.json` for IDE integration with host/target-aware executable paths.
