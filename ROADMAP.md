# Boba roadmap

## Remaining implementation tasks

- Wire native install: universal solve, target projection, planning, cached or staged
  builds, and verified prefix materialization.
- Add registry adapters and trust, remote cache and CAS maintenance, and richer planning.
- Add cross-compilation, remote execution, provenance, publishing, and IDE output.

## Phase 0 — Architectural foundation

- [x] **F0** — Workspace-wide; no prerequisites. Establish the subsystem DAG,
  local primitives, CLI stubs, tests, benchmarks, and six-platform CI.
- [x] **F1** — Workspace-wide; needs F0. Refine source identity, cfg, universal locking,
  registry interoperability, recipe validation, solver/planner boundaries, and CAS and
  install integrity contracts. Adopt MIT OR Apache-2.0.

## Parallel assignment

**Ready** means only F0/F1 is required. **Any** means assignment to any agent OS,
not that native verification is optional. Crate names omit the `boba-` prefix.
Agree on file boundaries before parallel edits within a crate; see [AGENTS.md](AGENTS.md).

### Phase 1 — Local end-to-end

| Item | Crates | Needs | Agent OS | Notes |
| --- | --- | --- | --- | --- |
| [ ] **M1** Lock inputs | manifest, lockfile | F1 | Any | **Ready.** Integration fixtures for manifest targets, cfg forks, and deterministic v2 projection. |
| [x] **R1** PubGrub baseline | resolver | F1 | Any | Resolve all requested targets with version reuse, lock preferences, and conflict reports. |
| [x] **G1** Local registry | registry | F1 | Any | Read the v1 local index and import archives using expected CAS digests. |
| [x] **T1** Environment probe | toolchain | F1 | Any | Resolve CC/CXX names and paths using the probe environment. |
| [x] **T2** GCC and upstream Clang | toolchain | F1 | Ubuntu | Discover versioned drivers and compiler targets; CLI lists candidates. |
| [ ] **T3** Apple clang | toolchain | F1 | macOS | **Ready.** Implement `AppleProbe` with xcrun and SDK discovery. |
| [x] **T4** MSVC | toolchain | F1 | Windows | Discover VC tools via vswhere and derive a build environment. Native x64 host tested locally; ARM64 host covered by the `windows-11-arm` CI runner. |
| [x] **T5** clang-cl | toolchain | F1 | Windows | Discover MSVC-compatible clang-cl and pair it with the matching MSVC environment. Native x64 host tested locally; ARM64 host covered by the `windows-11-arm` CI runner. |
| [x] **A1** ABI derivation | abi, toolchain | F1 | Any | Derive `AbiProfile` for known runtimes; test glibc, musl, CRT, and Darwin inputs. |
| [x] **P1** Cache root | cli | F1 | Any | Compute platform roots and subpaths with CLI and environment overrides. |
| [x] **K1** Local cache | cache | F1 | Any | Capture staging artifacts in CAS and publish canonical manifests in a no-clobber index. |
| [x] **P2** Greedy planner | planner | F1 | Any | Project the target graph and select cache hits or source builds in dependency order. |
| [x] **B1** CMake | build | F1 | Any | Configure, build and stage with per-phase logs; Windows fixture awaits native MSVC detection. |
| [x] **B2** Meson | build | F1 | Any | Staged setup, compile, and install; pinned inih consumer fixture. Native macOS and Windows validation pending. |
| [x] **B3** Source staging | build | F1 | Any | Stage verified tar.gz and ZIP archives; reject traversal, unsafe links, and collisions. |
| [x] **B4** Plan executor | build | B1, B3, K1, P2 | Any | Execute units sequentially with backend job limits, private dependency prefixes, and CAS capture. Unit parallelism deferred. |
| [x] **N1** Recipe parser fixtures | recipe | F1 | Any | v1 parsing and target tests plus the pinned LZ4 source fixture. |
| [x] **N2** Native recipe executor | build, recipe | B3 | Any | Build embedded `recipe.toml` with `backend = "recipe"`; static LZ4 verified. Declared argv steps are non-hermetic; sandboxing remains N6. |
| [ ] **N3** ELF compile driver | build | N2 | Ubuntu | GNU flags implemented; extend native validation beyond the static LZ4 fixture. |
| [ ] **N4** Mach-O compile driver | build | N2, T3 | macOS | Apple clang flags, SDK, and deployment target. |
| [ ] **N5** Windows compile driver | build | N2, T4 | Windows | MSVC/clang-cl flags, libraries, and exports. |
| [x] **I1** Destination validation | install | F1 | Any | Validate absolute prefixes, cache exclusions, collisions, and package ownership before writes. |
| [x] **I2** Copy and receipts | install | I1 | Any | Verify source blobs, materialize private copies, and record post-relocation digests. |
| [x] **I3** Hardlink | install | I2 | Any | Opt-in, read-only, non-relocated files only. Windows falls back to safe copies. |
| [x] **I4** Reflink | install | I2 | Ubuntu | Verified Linux FICLONE via rustix with fallback to Copy. |
| [ ] **I5** Reflink | install | I2 | macOS | Use clonefile; fall back to Copy by default. |
| [x] **I6** Reflink | install | I2 | Windows | ReFS/Dev Drive block clone via `reflink-copy`, with verified Copy fallback. NTFS fallback verified; ReFS execution unverified. |
| [x] **I7** ELF relocation | install | I2 | Ubuntu | Set origin-relative RUNPATH at build time; verify shared zlib consumer. |
| [ ] **I8** Mach-O relocation | install | I2 | macOS | Rewrite install names/rpaths on private files; account for signing. |
| [x] **I9** DLL placement | install, cli | I2 | Windows | Install DLLs in prefix `bin/` with a PATH hint; shared zlib consumer verified on x64. |
| [x] **I10** Verify/uninstall | install | I2 | Any | Detect drift; uninstall only receipt files whose digests still match. |
| [x] **C1** Lock command | cli | G1, R1 | Any | Resolve local registries; safely replace the universal lock or check it with `--locked`. |
| [x] **C2** Fetch command | cli | C1, P1 | Any | Project the selected target and fetch against locked digests. |
| [x] **C3** Build command | cli | A1, B4, C2, T1 | Any | Select the toolchain and profile, plan and execute; zlib fixture checks source build and binary cache reuse. |
| [x] **C4** Install command | cli | C3, I2 | Any | Build/cache → prefix with receipts. Linux static zlib consumer fixture; native macOS and Windows e2e still to verify. |

### Phase 2 — Distribution and richer planning

| Item | Crates | Needs | Agent OS | Notes |
| --- | --- | --- | --- | --- |
| [x] **G2** Sparse HTTP | registry | F1 | Any | HTTPS index v1 with ETag revalidation, offline cache, and verified archive streaming. |
| [x] **G3** Registry trust | registry, cli | G2, C2 | Any | Manifest-pinned Ed25519 index signatures and overlapping rotation keys. |
| [x] **G4** Foreign version mapping | registry | F1 | Any | Helpers for vcpkg SemVer plus numeric port-version and Conan recipe revision sources. |
| [ ] **G5** Conan adapter | registry | G4 | Any | `conanfile.py` is imperative; defer recipe execution and approval policy. |
| [ ] **G6** vcpkg adapter | registry | G4 | Any | SemVer versions DB and `vcpkg.json` mapping exists. Use CMake for plain upstream projects; imperative `portfile.cmake` ports need recipe overlays. |
| [x] **K2** Remote cache | cache, cas | K1, G3, C3 | Any | Signed HTTPS/file indexes, verified CAS import, explicit push. |
| [x] **K3** CAS GC | cas, cache | K1, C4 | Any | Mark index and archive roots, protect fresh objects, and verify CAS bytes. |
| [x] **B5** Autotools | build | B4 | Unix | Staged configure/make/install; Linux libogg consumer verified, macOS unverified. |
| [ ] **B6** MSBuild | build | B4, T4 | Windows | Deferred: project builds have no standard install target. Define explicit artifact/header staging and verify x64 and ARM64 configurations. |
| [ ] **N6** Recipe steps | build, cache | N2 | Any | Declared argv steps run with filtered environment and non-hermetic metadata; isolate filesystem and network access. |
| [x] **A2** ABI relaxation | abi, cache | A1, K1 | Any | Directional Darwin minimum, C-only exceptions and local candidate lookup without weakening keys. |
| [x] **M2** Workspaces | manifest, cli | C1 | Any | Explicit member roots share a v3 lock at the workspace root. |
| [x] **R2** Feature unification | resolver | R1 | Any | Resolve optional/default features per target and include them in build keys. Feature cfg is deferred. |
| [ ] **P3** Joint solver | planner | R1, P2, K1 | Any | Compare `Cost` and score locks by ABI, config, compile cost, and cache reuse; planner may depend on resolver. |

### Phase 3 — Cross-platform workflows and ecosystem

| Item | Crates | Needs | Agent OS | Notes |
| --- | --- | --- | --- | --- |
| [x] **X1** Cross-compilation (Linux baseline) | toolchain, build | A1, B1, B2, C4 | Linux | Compiler-managed sysroots; x86-64 → AArch64 verified with zlib and LZ4. Other OSes deferred. |
| [ ] **X2** Remote execution | build, cache | B4, K2, X1 | Any | Deferred until worker inputs (host tools and sysroots), isolation, and trust are specified. |
| [x] **S1** SBOM | cli, lockfile | G3, C4 | Any | Deterministic target-specific CycloneDX 1.5 with locked provenance. |
| [x] **G7** Publish (local) | registry, cli | G3 | Any | Deterministic archives, atomic index append, and optional signatures. HTTP publishing is deferred. |
| [ ] **E1** IDE output | build, cli | C3, X1 | Any | Local CMake/recipe commands and consumer include flags exported; cross-target integration deferred. |
