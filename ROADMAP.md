# Dorn roadmap

## Remaining implementation tasks

The Linux build/install pipeline is working. Remaining portability, adapter,
planning, remote execution, and IDE work is tracked in the unchecked rows below.

## Phase 0 — Architectural foundation

- [x] **F0** — Workspace-wide; no prerequisites. Establish the subsystem DAG,
  local primitives, CLI stubs, tests, benchmarks, and six-platform CI.
- [x] **F1** — Workspace-wide; needs F0. Refine source identity, cfg, universal locking,
  registry interoperability, recipe validation, solver/planner boundaries, and CAS and
  install integrity contracts. Adopt MIT OR Apache-2.0.

## Parallel assignment

**Ready** means only F0/F1 is required. **Any** means assignment to any agent OS,
not that native verification is optional. Crate names omit the `dorn-` prefix.
Agree on file boundaries before parallel edits within a crate; see [AGENTS.md](AGENTS.md).

### Phase 1 — Local end-to-end

| Item | Crates | Needs | Agent OS | Notes |
| --- | --- | --- | --- | --- |
| [x] **M1** Lock inputs | manifest, lockfile | F1 | Any | Fixtures cover manifest targets, cfg forks, deterministic v3 locks, and target projection. |
| [x] **R1** PubGrub baseline | resolver | F1 | Any | Resolve all requested targets with version reuse, lock preferences, and conflict reports. |
| [x] **G1** Local registry | registry | F1 | Any | Read the v1 local index and import archives using expected CAS digests. |
| [x] **T1** Environment probe | toolchain | F1 | Any | Resolve CC/CXX names and paths using the probe environment. |
| [x] **T2** GCC and upstream Clang | toolchain | F1 | Ubuntu | Discover versioned drivers and compiler targets; CLI lists candidates. |
| [x] **T3** Apple clang | toolchain | F1 | macOS | `AppleProbe` discovers the macOS SDK and tools via xcrun. Native verification: macOS arm64. |
| [x] **T4** MSVC | toolchain | F1 | Windows | Discover VC tools via vswhere and derive a build environment. Native x64 host tested; ARM64 host verification pending. |
| [x] **T5** clang-cl | toolchain | F1 | Windows | Discover MSVC-compatible clang-cl and pair it with the matching MSVC environment. Native x64 host tested; ARM64 host verification pending. |
| [x] **A1** ABI derivation | abi, toolchain | F1 | Any | Derive `AbiProfile` for known runtimes; test glibc, musl, CRT, and Darwin inputs. |
| [x] **P1** Cache root | cli | F1 | Any | Compute platform roots and subpaths with CLI and environment overrides. |
| [x] **K1** Local cache | cache | F1 | Any | Capture staging artifacts in CAS and publish canonical manifests in a no-clobber index. |
| [x] **P2** Greedy planner | planner | F1 | Any | Project the target graph and select cache hits or source builds in dependency order. |
| [x] **B1** CMake | build | F1 | Any | Configure, build and stage with per-phase logs; shared zlib fixtures verified on Windows x64 and macOS arm64. |
| [x] **B2** Meson | build | F1 | Any | Staged setup, compile, and install; pinned inih consumer verified natively on macOS arm64. macOS x86-64 and Windows validation pending. |
| [x] **B3** Source staging | build | F1 | Any | Stage verified tar.gz and ZIP archives; reject traversal, unsafe links, and collisions. |
| [x] **B4** Plan executor | build | B1, B3, K1, P2 | Any | Execute units sequentially with backend job limits, private dependency prefixes, and CAS capture. Unit parallelism deferred. |
| [x] **N1** Recipe parser fixtures | recipe | F1 | Any | v2 parsing and target tests plus the pinned LZ4 source fixture. |
| [x] **N2** Native recipe executor | build, recipe | B3 | Any | Build embedded `recipe.toml` with `backend = "recipe"`; static LZ4 verified. Declared argv steps are non-hermetic; see N6 for isolation. |
| [x] **N3** ELF compile driver | build | N2, I7 | Ubuntu | Verified PIC, shared C/C++ recipes, SONAMEs, origin-relative RUNPATH, and a relocated installed consumer on Ubuntu x86-64 with GCC 11 and Clang 14. Linux ARM64, macOS, and Windows unverified. |
| [x] **N4** Mach-O compile driver | build | N2, T3 | macOS | Apple clang architecture, SDK and deployment flags for compile and link; shared LZ4 and its installed consumer verified on macOS arm64. |
| [x] **N5** Windows compile driver | build | N2, T4 | Windows | Static libraries, DLL exports and import libraries; installed DLL consumers ran with MSVC and clang-cl on Windows x64. Native ARM64 and Linux/macOS regression checks not run. |
| [x] **I1** Destination validation | install | F1 | Any | Validate absolute prefixes, cache exclusions, collisions, and package ownership before writes. |
| [x] **I2** Copy and receipts | install | I1 | Any | Verify source blobs, materialize private copies, and record post-relocation digests. |
| [x] **I3** Hardlink | install | I2 | Any | Opt-in, read-only, non-relocated files only. Windows falls back to safe copies. |
| [x] **I4** Reflink | install | I2 | Ubuntu | Verified Linux FICLONE via rustix with fallback to Copy. |
| [x] **I5** Reflink | install | I2 | macOS | Clone with fclonefileat, verify before publication, and fall back to copy when unsupported. Natively verified on macOS arm64/APFS. |
| [x] **I6** Reflink | install | I2 | Windows | Block cloning via `reflink-copy` verified on a ReFS VHDX on Windows Server 2022; NTFS Copy fallback verified. Dev Drive unverified. |
| [x] **I7** ELF relocation | install | I2 | Ubuntu | Set origin-relative RUNPATH at build time; verify shared zlib consumer. |
| [x] **I8** Mach-O relocation | install | I2 | macOS | Use dyld-relative paths, check load commands at capture, and preserve signatures on install. Natively verified on macOS arm64. |
| [x] **I9** DLL placement | install, cli | I2 | Windows | Install DLLs in prefix `bin/` with a PATH hint; shared zlib consumer verified on x64. |
| [x] **I10** Verify/uninstall | install | I2 | Any | Detect drift; uninstall only receipt files whose digests still match. |
| [x] **C1** Lock command | cli | G1, R1 | Any | Resolve local registries; safely replace the universal lock or check it with `--locked`. |
| [x] **C2** Fetch command | cli | C1, P1 | Any | Project the selected target and fetch against locked digests. |
| [x] **C3** Build command | cli | A1, B4, C2, T1 | Any | Select the toolchain and profile, plan and execute; zlib fixture checks source build and binary cache reuse. |
| [x] **C4** Install command | cli | C3, I2 | Any | Build/cache → prefix with receipts. Static zlib consumer fixture on Linux; shared zlib consumer fixtures on macOS arm64 and Windows x64. |

### Phase 2 — Distribution and richer planning

| Item | Crates | Needs | Agent OS | Notes |
| --- | --- | --- | --- | --- |
| [x] **G2** Sparse HTTP | registry | F1 | Any | HTTPS index v1 with ETag revalidation, offline cache, and verified archive streaming. |
| [x] **G3** Registry trust | registry, cli | G2, C2 | Any | Manifest-pinned Ed25519 index signatures and overlapping rotation keys. |
| [x] **G4** Foreign version mapping | registry | F1 | Any | Helpers for vcpkg SemVer plus numeric port-version and Conan recipe revision sources. |
| [x] **G5** Conan adapter | registry, migrate | G4 | Any | `ForeignRegistry` + `ConanCenter` map static recipes to digest-verified summaries; reviewed overlays replace patched or imperative versions. Manifest `protocol = "conan"` aliases take `index`/`overlay`; `dorn lock` pins selected archive BLAKE3 digests. Limitation: Conan `#rrev` not derived (archive digest pinned). Verified on Linux x86-64 only; Windows x86-64/ARM64, macOS x86-64/ARM64 and Linux ARM64 unverified. |
| [x] **G6** vcpkg adapter | registry, migrate | G4 | Any | `ForeignRegistry` + `VcpkgFilesystem` map static filesystem-registry ports (newest port revision per version, locked as `+port.N`; older revisions not selectable); reviewed overlays cover imperative ports. Manifest `protocol = "vcpkg"` aliases take `index`/`overlay`; offline tests cover overlays and staging literal vcpkg copyright files. Limitation: Git-tree registries unsupported. Verified on Linux x86-64 only; Windows x86-64/ARM64, macOS x86-64/ARM64 and Linux ARM64 unverified. |
| [x] **K2** Remote cache | cache, cas | K1, G3, C3 | Any | Signed HTTPS/file indexes, verified CAS import, explicit push. |
| [x] **K3** CAS GC | cas, cache | K1, C4 | Any | Mark index and archive roots, protect fresh objects, and verify CAS bytes. |
| [x] **B5** Autotools | build | B4 | Unix | Staged configure/make/install; libogg consumer verified on Linux and macOS arm64. macOS x86-64 unverified. |
| [x] **B6** MSBuild | build | B4, T4 | Windows | CLI dispatch with explicit file staging; Windows x64 lock/install and DLL consumer, plus ARM64 solution cross-build verified. Native Windows ARM64 and macOS not run. |
| [x] **N6** Recipe steps | build, cache | N2 | Any | Linux bubblewrap and macOS sandbox-exec isolate filesystem and network. Native macOS arm64 compile and isolation verified; macOS x86-64 unverified and Linux not rechecked for this change. Windows remains opt-in via `--allow-unsandboxed` and was not rechecked. |
| [x] **A2** ABI relaxation | abi, cache | A1, K1 | Any | Directional Darwin minimum, C-only exceptions and local candidate lookup without weakening keys. |
| [x] **M2** Workspaces | manifest, cli | C1 | Any | Explicit member roots share a v3 lock at the workspace root. |
| [x] **R2** Feature unification | resolver | R1 | Any | Resolve optional/default features per target and include them in build keys. Feature cfg is deferred. |
| [x] **P3** Joint solver | planner, cli | R1, P2, K1 | Any | `lock` automatically selects the resolution strategy and validates cache-aware candidates; coupling lives in the CLI. |

#### Adaptive solver and research

The [solver-baselines report](bench/results/solver/research/2026-12-05-linux-x86_64-solver-baselines.md)
records MILP, Clingo/ASP, RC2/weighted MaxSAT, Exact/pseudo-Boolean, Z3/SMT, and
CP-SAT under a shared objective. It also records PubGrub and Resolvo feasibility
baselines and Spack's native concretizer with synthetic reuse. The stratified
BatSat prototype did not improve on guided LNS or prove an optimum and was dropped.
The dominance presolve prototype was dropped after reducing neighborhood
size without a repeatable time, memory, or equal-budget objective gain.

Production `dorn lock` and first-time `dorn install` use one adaptive
engine without solver or budget flags. It estimates cost from model structure
and can solve independent components separately. PubGrub is an internal
fallback. Clingo remains the reference oracle.
Linux fixtures exercise family-held-out calibration and size-bounded
neighborhoods. Native Windows and macOS validation, more real graphs, feature
support in joint optimization, and dependency-sensitive cache modeling remain
open.

The 4,000-package, 5 s follow-up found tight component LP bounds, but no
comparable incumbent quality from local search. Keep the bounds as a benchmark
diagnostic. The adaptive engine's hybrid route uses miss-cost blockers;
cost-guided, warm, LP, direct strategy selection and budget experiments
remain benchmark-only.
Auto reuses the reduced exact model instead of rebuilding it after dispatch.
Adaptive locks reuse a build-order- and backend-validated Resolvo seed
as the fallback when it can honor the request; PubGrub still handles
feature, multi-target, and prior-version cases for the fallback.
The [dense-conflicts rerun](bench/results/solver/research/2026-12-05-linux-x86_64-solver-dense.md)
measures indexed required-domain propagation and skipping the integer solver
when all reduced domains are singletons.
The [short-budget rerun](bench/results/solver/research/2026-12-05-linux-x86_64-solver-short-budget.md)
measures hybrid work limits and fallback delivery at 1 and 5 s.
The [hybrid decomposition rerun](bench/results/solver/research/2026-12-05-linux-x86_64-solver-hybrid-decomposition.md)
measures partial exact solving and a larger static blocker allowance at 5 and 30 s.
The [exact refinement rerun](bench/results/solver/research/2026-12-05-linux-x86_64-solver-exact-refinement.md)
measures exact after blocker exhaustion, with the validated blocker lock
retained if the proof misses the safety cap.
The [chain rerun](bench/results/solver/research/2026-12-05-linux-x86_64-solver-path.md)
proves the 4,000-package optimum at 5 s via exact path dynamic programming.
The [exact-estimate rerun](bench/results/solver/research/2026-12-05-linux-x86_64-solver-root-lp-estimate.md)
closes the 5 s hubs gap using a reduced-model size proxy for root-LP work,
without changing the deterministic routing budget.
Wider separator DP remains experimental; the prototype did not show a win
beyond paths on this workload set.
Test warm starts with invalidated incumbents and real manifest edits; the
lock-compatible prototype improved quality but not re-lock latency or RSS.
Evaluate reducing or deferring the separate LP certification solve before
retesting LP-guided auto. The held-out portfolio trial found no quality gain
over exact/blocker dispatch, so it did not qualify for production.
A floating-point primal objective alone is not a proof of optimality.

### Phase 3 — Cross-platform workflows and ecosystem

| Item | Crates | Needs | Agent OS | Notes |
| --- | --- | --- | --- | --- |
| [x] **X1** Cross-compilation (Linux baseline) | toolchain, build | A1, B1, B2, C4 | Linux | Compiler-managed sysroots; x86-64 → AArch64 verified with zlib and LZ4. Other OSes deferred. |
| [ ] **X2** Remote execution | build, cache | B4, K2, X1 | Any | Deferred; specification drafted in [docs/remote-execution.md](docs/remote-execution.md) (pending owner decisions and implementation). |
| [x] **S1** SBOM | cli, lockfile | G3, C4 | Any | Deterministic target-specific CycloneDX 1.5 with locked provenance. |
| [x] **G7** Publish (local) | registry, cli | G3 | Any | Deterministic archives, atomic index append, and optional signatures. HTTP publishing is deferred. |
| [x] **G8** Static migration | migrate, cli | G4 | Any | Import Conan and vcpkg metadata into native manifests and reviewed local registry entries; no foreign runtime. |
| [x] **E1** IDE output | build, cli | C3, X1 | Any | Per-target compile commands, consumer flags (target, sysroot, system headers) and CMake toolchain/presets. Host installs keep `.dorn/prefix`; non-host installs and consumer settings use `.dorn/targets/<triple>/prefix`. x86-64 → AArch64 consumer preset verified on Linux with both targets installed. Windows and macOS unverified; Meson/Autotools command export deferred. |
