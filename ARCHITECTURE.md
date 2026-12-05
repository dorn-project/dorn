# Dorn architecture

## 1. Goals and non-goals

Dorn is a Rust package manager for C and C++. Windows, Linux, and macOS are first-class
targets on x86-64 and ARM64. The goal is reproducible resolution and ABI-aware, binary-first
installation with a source-build fallback. The pipeline supports local and sparse
registries, local and signed remote binary caches, and staged installation.

Dorn orchestrates existing build systems; it is not a build system, IDE integration, or
package hosting service. Cross-compilation is not a requirement for native
end-to-end operation.

License: MIT OR Apache-2.0.

## 2. Prior art

| Project | Take | Do not adopt now |
| --- | --- | --- |
| [Cargo](https://doc.rust-lang.org/cargo/reference/) | Declarative manifests, lockfiles, workspaces, and a sparse index. | Rust-specific build conventions or a required central registry. |
| [Conan 2](https://docs.conan.io/2/reference/binary_model/package_id.html) | Use `package_id` and settings as precedent for explicit ABI identity. | Python-scripted recipes as the default. |
| [vcpkg](https://learn.microsoft.com/en-us/vcpkg/reference/binarycaching) | ABI hashes for binary caching; triplets inform Dorn's `Target`. | A ports tree coupled to the tool repository. |
| [Nix](https://nix.dev/manual/nix/latest/store/) / [Guix](https://guix.gnu.org/manual/en/html_node/The-Store.html) | Content addressing and explicit, hermetic inputs. | Requiring a whole-system store or accepting a platform model that leaves native Windows out. |
| [Spack](https://spack.io/) | Its compiler/variant concretizer informs adding ABI dimensions to resolution later. | Solving the full compiler and variant space in the first resolver. |
| [Bazel](https://bazel.build/remote/caching) / [Buck2](https://buck2.build/docs/users/remote_execution/) | Separate the CAS from the action cache; consider remote execution later. | Requiring a remote executor or an action-graph build language. |
| [xmake/xrepo](https://xmake.io/guide/package-management/using-official-packages.html) | Native dependency ergonomics and support for multiple sources. | Making one frontend or Lua scripting a prerequisite. |
| [build2](https://build2.org/bpkg/doc/build2-package-manager-manual.xhtml) | Learn from its C/C++ package and configuration model. | Requiring its build and package tooling as a unit. |
| [Homebrew bottles](https://docs.brew.sh/Bottles) | Treat binary relocation and prefix constraints as packaging concerns. | Assuming one shared installation prefix. |
| [Meson wraps](https://mesonbuild.com/Wrap-dependency-system-manual.html) / [CPM](https://github.com/cpm-cmake/CPM.cmake) | Learn from lightweight source fallback and integration with the consumer build. | Making source fetch during configuration the package manager's default flow. |

## 3. Architectural decisions

### ADR-1 — Accepted: content-addressed storage

**Decision:** Address source and artifact bytes by BLAKE3 `Digest` (`blake3:<hex>`).
`LocalCas` stores objects at `objects/<2>/<62>` below its root.
**Rationale:** The same bytes need only one identity, regardless of where they came from.
**Consequences:** Puts stream to a temporary file before no-clobber publication. An existing
destination is a successful repeat put; no rename-over-existing is required on Windows.
Publication is atomic for object bytes, not a guarantee of crash durability. Fetches must
verify the expected digest before publication, and new objects are marked read-only after
publication. Reads verify content; existence checks and repeat puts do not. Only
`dorn-cas` writes under its root; Windows GC clears read-only before deletion.

### ADR-2 — Accepted: explicit ABI fingerprints

**Decision:** `AbiProfile::fingerprint` hashes an explicit canonical text format beginning with
`abi-v1`, never serde or `Debug`. Fields have a fixed order, values are escaped, and flags
are ordered by key. `AbiProfile::check` still checks exact equality.
**Rationale:** ABI inputs are inspectable, independently testable, and versioned.
**Consequences:** `consumer.compatible_with(artifact)` requires equal target,
compiler (including version), build profile, flags, C++ standard and standard library.
C runtime must also match, except a Darwin artifact's deployment minimum may be
less than or equal to the consumer's. For an index entry marked `language = "c"`,
ignore the C++ standard, C++ standard library and `_GLIBCXX_USE_CXX11_ABI` flag.
Minimum glibc compatibility is deferred.

### ADR-3 — Accepted: dependency-aware build keys

**Decision:** `BuildKey::compute` hashes the full package ID, source checksum, ABI fingerprint,
ordered options, and sorted dependency keys in the `dorn-buildkey-v1` encoding.
**Rationale:** The Merkle-style dependency keys propagate a changed input to its dependents.
**Consequences:** Keys are computed dependency-first and ignore dependency enumeration order.
Source IDs are encoded in canonical text, including portable relative paths for local sources.
The greedy planner encodes the selected profile as `profile` and namespaces user option
keys with `option.` in its build-key inputs, so user options cannot shadow the profile.
MSVC and clang-cl builds key the selected VC tools and Windows SDK versions through
the reserved `dorn.msvc-toolset` build option, without including installation paths.
Darwin build backends record an argument revision in the keyed options so artifacts
from older backend defaults are cache misses without changing the key encoding.
For SDK-backed Apple toolchains, the selected SDK path and version are also keyed.
After an exact miss, the local cache looks for candidates grouped by the same full
package ID, source checksum, options and dependency keys. ABI profiles are stored
alongside the local manifest index; candidate keys are recomputed before use.
Prefer the highest compatible Darwin minimum, then the lowest key bytes. A reused
artifact keeps its original key, including in downstream keys. Remote reads are
exact-key only; locally built entries supply relaxation candidates.

### ADR-4 — Accepted: separate version resolution from binary compatibility

**Decision:** The `Solver` contract selects versions; PubGrub is a baseline, not a
constraint. The planner chooses actions under a target and ABI. The lockfile records
package identities, checksums, and edges, not ABI or toolchains.
**Rationale:** One checked-in lock should serve all platforms without pinning installed compilers.
**Consequences:** The v1 lock stores the union of covered target graphs; conditional edges
can select different package identities on different targets without pinning a host.
A future solver may live in the planner crate and score candidate locks across versions,
ABI, configuration, compile cost, and cache reuse. Avoid a resolver dependency on planner.

### ADR-5 — Accepted: build-system adapters

**Decision:** `dorn_build::BuildBackend` adapts configure, build, and staged install for
CMake, Meson, Autotools (Unix only), native recipes, and MSBuild (Windows only).
**Rationale:** C/C++ packages already ship build definitions Dorn can invoke.
**Consequences:** Staged output is distinct from installation into a user prefix.
Registry metadata selects the backend and participates in the build key.
Autotools runs the archive's `configure` with `sh` from a separate build directory,
then `make -j` and `make install` with an empty `DESTDIR`. It stages static libraries
by default; `autotools.<flag>` adds `--<flag>=<value>` (an empty value adds a bare flag).
It sets the detected compiler, profile flags and dependency pkg-config paths.
Tar staging preserves regular-file modification times so Make respects the order
between shipped build scripts and their generator inputs.

### ADR-6 — Accepted: materialize from CAS

**Decision:** Try Reflink → Copy by default; do not use symlinks on Windows. Hardlink is
opt-in via `InstallRequest::strategies` and allowed only for read-only, non-relocated files.
**Rationale:** Materialization can reuse stored bytes without making filesystem capabilities
a requirement.
**Consequences:** Validate relative artifact paths and conflicts before writing. Do not
chmod or patch shared hardlinks: the CAS object would change too. Relocation tools run
only on reflinks or copies. Receipts record the installed digest after relocation;
verification detects drift and uninstall removes only receipt files that still match.

### ADR-7 — Accepted: model platforms as data

**Decision:** Keep types available on all targets; gate behavior, not types. Use `std::path`
for filesystem paths and `Target::host()` for host triple detection. Pass the compilation
`Target` explicitly; it is not necessarily the host.
**Rationale:** The same contracts can be tested for platforms other than the runner's.
**Consequences:** Platform libraries and process adapters belong behind subsystem boundaries.
Artifact format paths are slash-separated relative strings, not native absolute paths.

### ADR-8 — Accepted: typed errors

**Decision:** Each crate owns a `thiserror` `Error` enum and uses
`Unimplemented(&'static str)` for scaffolds.
**Rationale:** A callable stub fails explicitly without panicking or implying success.
**Consequences:** CLI status is 0 for success/help/version, 1 for other errors, and 2 for
unimplemented commands, which report `error: <command> is not implemented yet` to stderr.

### ADR-9 — Accepted: crate-per-subsystem DAG

**Decision:** Keep shared identities in `dorn-core`, put policy in its owning crate, and
compose subsystems in the CLI.
**Rationale:** Agents can implement subsystems in parallel against named boundaries.
**Consequences:** No reverse edges to the CLI, and no dependency cycles. Changes to shared
types or versioned encodings need coordinated review.

### ADR-10 — Accepted: source-scoped package identity

**Decision:** A `PackageId` is (`SourceId`, `PackageName`, `Version`); `PackageKey`
omits the version. A name is unique only within its source and has up to four
slash-separated segments. `PackageName::namespace` returns all but the leaf, if any.
**Rationale:** Separate registries can use the same names without global collisions.
**Consequences:** Foreign adapters map upstream names into segments within their own
source (e.g. Conan `user/channel`). Namespace ownership and verification are registry
policy (Proposed), not encoded in the name.

### ADR-11 — Accepted: deterministic target conditions

**Decision:** `dorn_core::cfg::CfgExpr` parses Rust-style `cfg(...)` with `all`, `any`,
`not`, and a closed key/value table for target architecture, OS, environment, and family.
Bare `unix` and `windows` are family shorthands; unknown keys or values are errors.
**Rationale:** Typo detection and pure evaluation against `Target` keep results independent of the host.
**Consequences:** `Display` emits canonical text for stable lock ordering. Features are not cfg keys.

### ADR-12 — Accepted: universal lockfile v1 and workspace roots

**Decision:** One lock covers a set of `targets`. Each edge records a full package identity
and optional cfg. `Lockfile::graph_for` starts at explicit `[[roots]]` entries, each naming
a path source and the targets it covers; other path-source entries are not implicit roots.
A manifest with `[workspace] members = ["a", "b"]` loads each member's `dorn.toml`.
The root may also declare its own package, represented by `path+.`. A virtual root
contains the workspace table and may also set `[cache]`. The CLI uses the workspace manifest when invoked
from the root or when the selected `dorn.toml` is a member of an ancestor workspace.
Members share the root's `dorn.lock`;
root packages are consumers, not build units. Nested workspaces, inherited manifest
fields, and member-to-member path dependencies are not included.
**Rationale:** Share one resolution snapshot across platforms while representing target-specific graphs.
**Consequences:** Different versions or sources may coexist; an uncovered target requires relocking.
ABI and toolchain data stay outside the lock. Unsupported lockfile versions
are rejected without rewriting the file.

### ADR-13 — Accepted: registry adapters

**Decision:** `Registry` is the adapter boundary. `RegistryProtocol` distinguishes `Dorn`,
`Conan`, `Vcpkg`, and `Other(String)`. Adapters translate upstream metadata into
`PackageSummary` and supply build information for an existing backend or a `dorn-recipe`
recipe. Build metadata lives in registry summaries, not lockfiles.
**Rationale:** Interoperate without making upstream identity or build conventions global.
**Consequences:** For vcpkg `version-semver`, compare a foreign key
`(SemVer precedence, numeric port revision)`, defaulting the port revision to zero.
Thus `1.3.1#10` follows `1.3.1#2` but precedes `1.3.2`; SemVer build metadata
does not affect this comparison. Future adapters retain the original upstream spelling
separately and use scheme-specific comparators for non-SemVer ports. A Conan recipe
revision belongs to the lock's source identity (`registry+conan+<url>#<revision>`),
not its version. `conanfile.py` and `portfile.cmake` are imperative build programs,
not declarative metadata. `ForeignRegistry` serves `conan/<name>` or `vcpkg/<port>`
from a static metadata tree (directory, `file://`, or HTTPS through the sparse metadata
cache) using a `ForeignIndex` from `dorn-migrate`: `ConanCenter` reads
`recipes/<name>/config.yml` and each folder's `conanfile.py`/`conandata.yml` text;
`VcpkgFilesystem` reads a filesystem registry's `versions/<c>-/<port>.json` and
`$/`-relative port directories. Summaries use the protocol's source ID, upstream
dependency names in the same registry, and the first upstream archive URL. `versions`
reads metadata only and returns a stand-in checksum derived from the upstream pin;
`package` downloads the selected archive once, verifies its SHA-256/SHA-512 pin, caches
it by pin, and returns its BLAKE3 digest, which the lock must record. `fetch_source`
re-verifies both, so a lock holding the stand-in fails. `build`/`install` with an existing lock take the summary from metadata and the locked
checksum (`Registry::locked`), so a binary-cache hit needs no archive; only units built
from source fetch and verify it. `locked` asks for a relock when the download URL or Conan SHA-256
recorded in the lock differs from current metadata; vcpkg SHA-512 pins aren't locked, so
a replaced archive behind an unchanged URL is caught only when building from source. A release is listed only when
static conversion yields an existing backend with no migration warning. Conan
`source`/`generate`/`build`/`configure`/`layout`/`package` hooks must use the plain
`def <hook>(self):` signature and may contain only allowlisted statements (plain
toolchain/deps generation, argument-free `configure()`/`build()`, `rm_safe` option
pruning, `cmake_layout(self)`, `install()`, license copies, and `rm`/`rmdir` under the
package folder, which Dorn skips); any other statement names its hook in the report.
A vcpkg `vcpkg_cmake_config_fixup` `CONFIG_PATH` must be a `find_package` search path
whose directory name starts with the port's (or `PACKAGE_NAME`'s) name. Unusable releases include patches, non-SemVer schemes, vcpkg
`git-tree` entries, conditional or untranslated portfile commands, host dependencies,
and features; `unsupported` reports them. Static `vcpkg_install_copyright` accepts
literal `FILE_LIST` paths under the extracted source root and an optional literal
`COMMENT`. Migration and the adapter retain them in a build option, so they
participate in the build key. The build executor stages `share/<port>/copyright`
before artifact capture, preserving single-file content or formatting multiple
files in order with vcpkg's basename headings. Only the newest port revision of each upstream
version is listed, as `<version>+port.<N>`; the lock pins N, so a new port revision
is a different version and older revisions are not selectable. Conan recipe revisions
(`#rrev`) are not derived; the locked archive digest is the only Conan pin. A reviewed overlay is a local Dorn registry (for example,
reviewed `dorn migrate --fetch` output renamed to the upstream name) whose
`<protocol>/<name>` versions, such as `conan/fmt` rather than the migrated
`fmtlib/fmt`, replace upstream versions; summaries keep the foreign source ID and archives come from the
overlay. A manifest alias with `protocol = "conan"` or `"vcpkg"` selects them: `index`
(default `url`) is a project-relative directory, `file://` or HTTP(S) metadata location,
and optional `overlay` is a project-relative local Dorn registry; `url` stays the source
identity. After resolution, `dorn lock` calls `package` for each selected foreign release
so the lock records its BLAKE3 digest. Executing Conan or vcpkg recipes is deferred.

### ADR-14 — Accepted: pluggable solvers

**Decision:** Use the object-safe `Solver` contract; `PubGrubSolver` is the baseline.
Solve each requested target in canonical order and prefer versions selected for earlier targets.
**Rationale:** Version-selection strategies can evolve without changing callers.
**Consequences:** Identical requests and registry contents must produce byte-identical locks.
ABI and build configuration are not inputs to the baseline. Reuse is a preference, not
a global minimum-fork guarantee. PubGrub models requested features as nodes tied to
the underlying package version. Requests union across all incoming edges in a target
graph, including workspace roots. A package's declared `default` feature is enabled if
any edge allows defaults. Features can imply other features or enable an optional
dependency via `dep:<name>`; a requested feature missing from a version rules that
version out. `cfg(feature = "...")` is deferred; conditions remain target-only.
Locks record the enabled features per package and target. The planner adds
`feature.<name> = "ON"` to backend options and build keys. CMake passes
`-DDORN_FEATURE_<NAME>=ON` (ASCII uppercase, hyphens become underscores).

### ADR-15 — Accepted: planning and joint optimization

**Decision:** Use two phases, `Solver` then `Planner`. The CLI owns the coupling;
neither the planner nor the resolver depends on the other.
**Rationale:** Keep the baseline independent while allowing later tradeoffs across versions,
ABI, build configuration, compile cost, and cache reuse.
**Consequences:** For a fresh lock, the adaptive solver's PubGrub baseline can compare its
normal resolution with one that prefers the highest eligible cached version
of each source-aware package. The local `binary-cache/versions-v1` index records build keys
with their package identities after a source build; older entries and remote-only
artifacts without this metadata provide no version hints. Hints do not override
constraints or guarantee a cache hit.

`JointPlanner` runs `GreedyPlanner` on each candidate and compares `Cost`
lexicographically, lowest first: count of cache-miss builds, summed estimated
compile cost, count of ABI-relaxed hits, then the sorted build-key byte sequences.
Equal costs use canonical lockfile bytes as the final tie-break. The CLI scores
release builds for `--target` (host by default), with one compile-cost unit per
source build and only local cache lookups. It writes the winning universal lock;
it does not build anything or search all possible resolutions. The baseline
prefers existing locked versions when possible, or the newest eligible
versions for a fresh lock, unless cache-aware planning finds a better candidate.
A cache-preferred candidate must have supported backends and valid build order
on every locked target.

#### Lock solver pipeline

```text
manifest + registry + prior lock/cache hints
  -> validated Resolvo seed or PubGrub baseline
  -> prepared reduced model + static estimate
       |-- estimate fits -> exact: components -> path DP / MILP
       `-- otherwise -> partial exact -> blockers -> gated exact refinement
  -> validated result / completed checkpoint / baseline -> validate/write
```

The object-safe `Solver` contract returns a lock without depending on the
planner. ExactSolver and Resolvo implement it. For each target, ExactSolver
uses binary version variables, at-most-one constraints and implications
for active required dependencies. Each version has a set of build-option
variants with source compile costs and cached producer ABI profiles. Cache
entries are scoped to package identity (including version) and exact build
options. Given a target's consumer ABI, the solver prefers an exact ABI hit
and uses `dorn-abi::AbiProfile::compatible_for_language` for relaxed hits,
including the planner's C-only convention. The objective is lexicographic:
total compile cost of misses, count of relaxed ABI hits, then ordinal version
distance. Because variant choices do not affect dependencies or other costs in
this model, the solver can eliminate worse variants of each version before
optimization; equal-scoring variants use sorted option maps as a tie-break.
`solve_with_variants` returns target-specific options alongside the unchanged
version lock. Feature selection, cross-package variant constraints, and
dependency-key-sensitive cache hits remain outside the exact model.

`dorn lock` always uses the adaptive engine. `dorn install` uses it when
there is no lockfile and otherwise consumes the existing lock. Algorithm
selection and the budget are internal. A fresh one-root, one-target lock uses the feature-free
Resolvo seed as its fallback and reuses it if hybrid is selected. Resolution
and lock assembly check active target dependencies and version ranges;
the CLI checks the selected build backends and target build order before
accepting the seed. PubGrub supplies the fallback when no usable seed exists,
including feature selection, multi-target or multi-root resolution, or a
prior lock. When there is a prior lock, PubGrub re-resolves with its
target-specific selections preferred over newer releases; the cost optimizer
does not replace them. A single-target
conditional dependency can use the seed because both resolvers evaluate
its condition against that target. When Resolvo cannot seed the solve, the
PubGrub baseline can use cache preferences for the selected target.
Resolvo loads online sparse dependency
indexes on demand; local and offline metadata can still be prefetched.
The adaptive engine uses local cached-version hints and the default build config;
when hints exist JointPlanner checks changed target plans against the baseline
using real build keys. It rejects increases in plan cost, not ties. The exact
hint-only objective does not need a toolchain; changed plans that need cache
validation still use the target toolchain. The hints alone do not prove cache
availability for a target.
Hybrid search starts with Resolvo and uses fixed-boundary, miss-cost blocker
neighborhoods. Cost-guided hybrid remains a historical benchmark control.
It supports one root, one target, and an unconditional feature-free fixed
package set. Exact can handle independent target graphs but not feature selection.

Auto estimates exact solve time using candidate count, variables after reduction,
dependency edge count, compile-cost spread, and connected component sizes.
The solve term uses the density of edges that exclude at least one release
from a target with multiple live releases; the setup term still counts all
edges. Live releases and components use the exact solver's required-domain
reduction. The solve term is also capped by a linear estimate based on
live releases plus dependency edges, a proxy for the number of rows in the
root LP. Both initial routing and post-blocker refinement use this cap
as an empirical estimate, not a runtime guarantee. The terms are calibrated
on the Linux gap benchmarks with leave-one-family-out validation.
Within 60% of the requested budget it uses exact per independent component;
otherwise it chooses hybrid with miss-cost blocker neighborhoods. With a
Resolvo seed and a complete single-target model, hybrid auto first spends up
to 25% of the requested budget in estimated work solving independent
components exactly, smallest first. It keeps those results fixed and scales
blocker work by the fraction of selected packages outside those components.
Auto reuses its reduced candidate model, component partition and catalog
for exact solving and lock assembly.
Required-domain reduction indexes release support and reverse dependencies
once per target. When every domain in an exact component has at most one
release, exact takes the required dependency closure without encoding the
dependency constraints or running the integer solver.
When all live releases form one mandatory chain from a single root
dependency, exact instead minimizes the same lexicographic objective with
backward dynamic programming, then reconstructs the lock from the best
compatible suffixes. Auto estimates this route using the sum of adjacent
release-domain products, an upper bound on the number of transitions.
The CLI reports the choice and reason.

The internal optimization budget is five seconds and includes project and
fallback preparation. If preparation exhausts the budget, the CLI finishes
the fallback rather than starting optimization. Blocker search visits
neighborhoods in deterministic order, admits at most 128 release variables and
768 dependency-edge visits per neighborhood, and charges a deterministic work
budget based on squared release variables and boundary/constraint work. It
reserves estimated setup time based on the release and root dependency
counts, plus time for finishing the lock. Blocker search uses 800,000 work
units per estimated available second. The work allowance does not depend on
elapsed time. Search accepts
only strict lexicographic improvements. When auto's blocker search exhausts
its neighborhoods with deterministic work left, it estimates exact on the
components not already proved. Refinement runs only when that estimate fits
60% of the budget left after the static setup reserve, partial exact estimate,
and charged blocker work. It checkpoints the validated blocker lock first.
The exact model bounds its weighted lexicographic objective by the incumbent's score.
Only a proved strict improvement replaces the checkpoint. Wall time is a
safety cap, not an iteration selector: crossing it discards unfinished
optimization and returns the last completed checkpoint, or the baseline if
none exists. Machines that hit the cap can therefore return a different lock
from machines that complete the proof.
Unsupported inputs and optimization errors also fall back.

#### Evidence and research-only alternatives

The [solver-baselines report](bench/results/solver/research/2026-12-05-linux-x86_64-solver-baselines.md)
compares the same mandatory-package fixtures and lexicographic objective across
ExactSolver, Clingo/ASP, RC2 weighted MaxSAT, Exact pseudo-Boolean, Z3 SMT, and
CP-SAT. PubGrub + JointPlanner and newest-first Resolvo/CDCL are feasibility
baselines scored afterward, not proofs of joint optimality. Spack is the main
external concretizer comparison: its metadata-only cache markers exercise native
reuse, but unit build counts cannot express weighted misses or penalize ABI
relaxation, so its locks are also scored afterward.

- Retained: [blockers and component decomposition](bench/results/solver/research/2026-12-05-linux-x86_64-solver-hybrid-decomposition.md),
  [checkpointed refinement](bench/results/solver/research/2026-12-05-linux-x86_64-solver-exact-refinement.md),
  [mandatory-path DP](bench/results/solver/research/2026-12-05-linux-x86_64-solver-path.md),
  and the [reduced-model estimator cap](bench/results/solver/research/2026-12-05-linux-x86_64-solver-root-lp-estimate.md).
  Clingo is the reference oracle; RC2 supplies an independent optimum check
  where it finishes.
- Benchmark only: cost-guided and random LNS are historical controls.
  [Warm starts and LP bounds](bench/results/solver/research/2026-12-05-linux-x86_64-solver-gap-rerun.md#five-second-bounds-and-search-follow-up)
  did not consistently improve both quality and resource use.
  [LP-guided search](bench/results/solver/research/2026-12-05-linux-x86_64-solver-lp.md)
  did not improve held-out dispatch; its bound certifies miss cost, not ABI
  and version tie-breaks.
- Dropped: SAT-core and dominance presolve did not show a repeatable win
  ([baselines report](bench/results/solver/research/2026-12-05-linux-x86_64-solver-baselines.md)).
  [Seeded walks](bench/results/solver/research/2026-12-05-linux-x86_64-solver-exact-refinement.md)
  added work without improving the final result. [Exact windows and wider
  separator DP](bench/results/solver/research/2026-12-05-linux-x86_64-solver-path.md)
  did not demonstrate a general end-to-end improvement over the retained path DP.

### ADR-16 — Accepted: declarative-first recipes

**Decision:** `dorn-recipe` v1 parses package and checksummed source/patch metadata,
libraries, executables, install mappings, and additive cfg overrides. The native
backend consumes `recipe.toml` at the root of the verified package archive.
**Rationale:** Packages without a supported build system should not require arbitrary scripts by default.
**Consequences:** Escape-hatch steps take a program and argv array, not a shell command string.
Steps run from the source directory with PATH, allowed toolchain variables, and explicitly
declared step variables. On Linux Dorn uses bubblewrap when found on PATH: it isolates the
network, mounts the source, dependencies, and system toolchain read-only, and gives steps
writable `DORN_BUILD_DIR` and `DORN_INSTALL_DIR`. Temporary files go in the build directory.
Custom tools and SDKs outside the mounted system roots are not generally available; selected
compiler, linker, and archiver executables are mounted individually. On macOS Dorn uses
`/usr/bin/sandbox-exec` with a deny-by-default profile: no network, read-only source,
dependency and toolchain files, and writable build and install directories. Temporary files
go in the build directory. Step outputs must be regular files or directories. Without a
platform sandbox (including on Windows), steps require `--allow-unsandboxed` and print a
warning. If a sandbox fails, Dorn fails the step instead of retrying outside the sandbox.
This policy covers recipe steps, not upstream build scripts
or cache hits; `--offline` only restricts registry and remote cache requests. Cache metadata
marks a recipe with declared steps non-hermetic even if none apply to the selected target.
The embedded recipe's source URL and checksum
describe upstream provenance; the lock verifies the containing archive. Patches must
already be applied and custom strip counts are not supported.

### ADR-17 — Accepted: CAS and installation integrity

**Decision:** Fetches use `LocalCas::put_reader_expect` to verify before publishing.
Only `dorn-cas` writes under the CAS root; new objects are read-only and
`LocalCas::verify` rehashes them without returning their bytes.
**Rationale:** A bad download or prefix mutation must not corrupt shared content.
**Consequences:** `choose_strategy` defaults to Reflink or Copy and never selects Hardlink
for `needs_relocation`. Hardlinks are opt-in and must remain read-only; users who can change
permissions can still modify the shared inode. Relocation only patches reflinks or copies.
On Windows, materialization attempts ReFS/Dev Drive block cloning via the safe
`reflink-copy` API. A failed clone is discarded and retried as a private copy.
The installer hashes the staged file before relocation or publication in either case.
Receipts record installed digests for future verification and to limit uninstall to files
that still match.
Windows shared builds stage DLLs in `bin/` and import libraries in `lib/`.
`dorn install` prints the prefix's `bin/` directory to add to PATH when it installs DLLs.
MSBuild has no standard install target. The `MsBuildBackend` takes explicit string
options in its build context:

| Option | Value |
| --- | --- |
| `msbuild.project` | A `.vcxproj` or `.sln` path relative to the staged sources. |
| `msbuild.artifact.bin/example.dll` | A produced file path (e.g. `example.dll`) relative to the build's `out/` directory. The option suffix is its install path under `bin/` or `lib/`. |
| `msbuild.header.include/example.h` | A file path (e.g. `public/example.h`) relative to the staged sources. The option suffix is its install path under `include/`. |

Declare at least one artifact or header. Paths must be relative, slash-separated
and contained in their respective roots. The backend copies only the listed regular
files, fails if a file is missing, and does not overwrite existing staged files.
DLLs must be staged directly under `bin/` (the directory added to PATH) and
must keep their original file names because their import libraries refer to
those names.
It invokes the MSVC installation's MSBuild (or finds `MSBuild.exe` on PATH) with
`OutDir` set to the build's `out/`, `Platform` set to `x64` or `ARM64` from
the selected target, and `Configuration` set to `Debug` or `Release` from the
profile. The project must provide that configuration and place the declared
artifacts in `OutDir`. Dorn does not run the built binaries. The backend is
available through the build crate; registry-to-CLI dispatch is not yet wired.

### ADR-18 — Accepted: set ELF RUNPATH at build time

On Linux, CMake defaults `CMAKE_INSTALL_RPATH` to `$ORIGIN/../lib`; Meson adds the same
linker option through `LDFLAGS`, since Meson has no global `install_rpath` option.
The recipe backend links shared libraries with basename SONAMEs and `$ORIGIN` RUNPATH,
and executables with `$ORIGIN/../lib` RUNPATH. A project using CMake or Meson can
still set per-target paths or override build options. Artifact capture
parses ELF dynamic metadata and clears the relocation flag only for a RUNPATH made
entirely of origin-relative entries and no absolute or relative path in DT_NEEDED.
Using the build system instead of `patchelf` keeps published bytes immutable. Dorn
does not patch that metadata after capture; other ELF layouts may still need work.

On macOS, backends use `@rpath` install names and loader-relative search paths.
Meson repairs staged dylib IDs and dependencies on private outputs when needed,
then ad-hoc signs only the Mach-O files it modified. Capture checks each parsed Mach-O
slice and clears the relocation flag only for dyld-relative paths and platform
libraries or loaders in system locations; malformed or unsupported images remain
flagged. Installation preserves the captured Mach-O bytes and their signatures.

### ADR-19 — Accepted: signed Git registry v1 snapshots

Use a plain SHA-256 Git repository with an Ed25519-signed canonical JSON
manifest and digest-addressed per-package metadata. `dorn-index` owns the
wire types, encoding and validation; it depends only on the shared core and
recipe models within the workspace. Registry adapters own Git transport,
trusted update checkpoints, resolution mapping and staging. Trust roots
remain out-of-band pins. Signed sequence and manifest digest protect update
checkpoints against rollback and same-sequence conflicts; expiry bounds
freshness. Git commit OIDs locate historical locks, but neither OIDs nor
Git ancestry are trusted for updates.

This is separate from the local/sparse TOML registry v1 and preserves the
source-scoped identity and solver architecture of ADR-10 and ADR-13.

## 4. Crate map (14 workspace crates)

Arrows point from a Cargo workspace member to its direct workspace dependencies, including
scaffold dependencies not yet called at runtime.

```mermaid
flowchart TD
    dorn-cli --> dorn-core & dorn-manifest & dorn-lockfile & dorn-abi & dorn-toolchain & dorn-cas & dorn-registry & dorn-resolver & dorn-cache & dorn-planner & dorn-build & dorn-install
    dorn-manifest --> dorn-core
    dorn-lockfile --> dorn-core
    dorn-abi --> dorn-core
    dorn-toolchain --> dorn-core & dorn-abi
    dorn-cas --> dorn-core
    dorn-registry --> dorn-core & dorn-cas
    dorn-resolver --> dorn-core & dorn-registry & dorn-lockfile
    dorn-planner --> dorn-core & dorn-abi & dorn-lockfile & dorn-cache & dorn-toolchain
    dorn-recipe --> dorn-core
    dorn-cache --> dorn-core & dorn-cas & dorn-abi & dorn-registry
    dorn-build --> dorn-core & dorn-abi & dorn-toolchain & dorn-cas & dorn-cache & dorn-planner & dorn-recipe
    dorn-install --> dorn-core & dorn-cas & dorn-cache
    dorn-migrate --> dorn-core & dorn-registry
```

| Crate | Responsibility | Must not do | Current status |
| --- | --- | --- | --- |
| `dorn-core` | Shared package identity, target, and digest | Resolve or store packages | Models, validation, hashing, host target |
| `dorn-manifest` | Read project configuration | Select a target or resolve | Strict TOML parsing and dependency conversion with validated conditions |
| `dorn-lockfile` | Read/write resolution snapshots and project target graphs | Choose or fetch versions | Validated, deterministic v1 serialization and target projection |
| `dorn-abi` | Describe and compare binary ABI | Probe or build | Fingerprint, exact and directional comparison |
| `dorn-toolchain` | Discover compiler candidates and derive ABI profiles | Select toolchains or build | CC/CXX, GCC, upstream Clang, Apple clang, MSVC, and clang-cl probes |
| `dorn-cas` | Store, verify, and sweep byte objects | Interpret sources or maintain indexes | Disk CAS, verification, and GC sweep |
| `dorn-registry` | Enumerate package versions and import source | Resolve or unpack sources | Memory, local v1, sparse HTTPS, and static Conan/vcpkg adapters with overlays |
| `dorn-resolver` | Turn dependency requirements into a lock | Plan ABI/build actions or install | Solver contract and universal PubGrub baseline |
| `dorn-planner` | Plan build or fetch actions for a locked target | Execute actions | Deterministic dependency-first greedy planner |
| `dorn-recipe` | Parse declarative build recipes and project target overrides | Run builds or steps | Recipe v1 parser and target projection |
| `dorn-cache` | Identify builds and index artifact blobs | Build or materialize artifacts | Build keys, artifact capture, and local CAS-backed index |
| `dorn-build` | Order builds and run staged backend phases | Solve versions or write to the user prefix | Graph ordering, source staging, sequential executor, CMake, Meson, and recipe backends |
| `dorn-install` | Materialize artifacts into a prefix | Build or select versions | Verified copies and Linux/macOS/ReFS reflinks, opt-in hardlinks, text relocation, receipts, verify, and uninstall |
| `dorn-migrate` | Translate foreign manifests and recipe metadata | Execute foreign recipes or resolve versions | Static Conan/vcpkg import, migration reports, verified local registry drafts, and ConanCenter/vcpkg filesystem indexes |
| `dorn-cli` | Parse flags, dispatch, report outcomes | Implement subsystem policy | Init, lock, fetch, build, install, uninstall, toolchain listing, host ABI display, and cache-path configuration |

## 5. Core data models

| Crate | Main types |
| --- | --- |
| `dorn-core` | `PackageName`, `Version`/`VersionReq`, `SourceId` (registry, Git, or path), `RegistryProtocol`, `PackageKey`, `PackageId`, `Digest`, `Target` (`Arch`, `Os`, `Env`), `cfg::CfgExpr`, `DependencySpec`, `PackageSummary` |
| `dorn-manifest` | `Manifest`, `Package`, `Dependency`, `DetailedDependency`, `TargetDependencies`, `Build`, `BuildBackend` (the manifest enum) |
| `dorn-lockfile` | `Lockfile`, `LockedPackage`, `LockedDependency`, `TargetGraph` |
| `dorn-abi` | `AbiProfile`, `CompilerId`, `CompilerFamily`, `CxxStdlib`, `CRuntime`, `Compatibility` |
| `dorn-toolchain` | `Toolchain`, `ProbeEnv`, `ToolchainProbe`, `AppleSdk`, `MsvcInstallation`, `MsvcEnvironment` |
| `dorn-cas` | `LocalCas` |
| `dorn-registry` | `Registry`, `MemoryRegistry`, `LocalRegistry`, `SparseHttpRegistry` |
| `dorn-resolver` | `ResolveRequest`, `Registries`, `VersionPolicy`, `Solver`, `PubGrubSolver` |
| `dorn-planner` | `PlanRequest`, `BuildConfig`, `Plan`, `PlannedUnit`, `Action`, `Planner`, `GreedyPlanner`, `JointPlanner`, `CostModel`, `Cost` |
| `dorn-recipe` | `Recipe`, `ResolvedRecipe`, `Library`, `Executable`, `Install`, `Step` |
| `dorn-cache` | `BuildKey`, `BuildKeyInput`, `ArtifactManifest`, `ArtifactFile`, `BinaryCache`, `LocalBinaryCache` |
| `dorn-build` | `BuildUnit`, `BuildGraph`, `BuildContext`, `BuildBackend` (the adapter trait) |
| `dorn-install` | `InstallRequest`, `InstallReceipt`, `InstalledFile`, `LinkStrategy` |
| `dorn-cli` | Private clap `Cli`/`Command`; public `run() -> ExitCode` |

A `PackageName` contains one to four slash-separated segments. Each segment has 1–64
ASCII characters, starts with a lowercase letter, and uses only lowercase letters,
digits, hyphens, and underscores. Windows device names (`con`, `prn`, `aux`, `nul`,
`com1`–`com9`, `lpt1`–`lpt9`) are not allowed. A `PackageKey` is (source, name); a `PackageId` adds
a semantic version. Triple syntax is `<arch>-<os>[-<env>]`, e.g.
`x86_64-windows-msvc`, `aarch64-linux-musl`, or `aarch64-macos`.

## 6. Subsystem contracts

| Subsystem | Inputs and outputs | Invariants, errors, and platform notes |
| --- | --- | --- |
| Target conditions | `CfgExpr` parses wrapped conditions and `eval(&Target)` returns a Boolean. | Closed grammar validates keys and values; evaluation never reads host state. Canonical `Display` supports stable serialized conditions. |
| Registry | `Registry::versions(&PackageName)` lists summaries; `package(&PackageId)` reads one exact summary including build metadata; `fetch_source(&PackageId, &Digest, &LocalCas)` imports source bytes. | Both v1 adapters hide yanked entries during resolution but allow exact reads. Fetch verifies against the lock with `put_reader_expect`. Unknown names list no versions. Sparse HTTPS caches metadata and ETags; offline reads do not issue requests. |
| Resolver | `Solver::solve` takes a `ResolveRequest` (root ID, root dependencies, targets, prior lock, version policy) and a source-keyed `Registries` map; returns `Result<Lockfile, Error>`. | Per target, PubGrub constrains indexed versions with semver matching; conflicts include a target and derivation. Reuse earlier choices when possible, then apply version policy. Merged edges preserve matching declared cfgs or synthesize predicates for target subsets. Path and Git dependency adapters are not wired. |
| Planner | `Planner::plan` takes the lock, target, ABI and allowed configs in `PlanRequest`, plus a `BinaryCache` and `CostModel`; returns a `Plan`. | `GreedyPlanner` projects the target, excludes declared consumer roots, and selects binary fetch on a cache hit or source build on a miss. Configs are keyed by `PackageKey`; use the first variant or `release` with no preset options. Packages without a locked checksum cannot be built. The greedy baseline does not score costs. |
| Recipe | `Recipe::from_str` parses recipe v1 TOML; `for_target` yields a `ResolvedRecipe` for `RecipeBackend`. | Matching overrides apply before compilation. The backend expands sources in sorted order, compiles GNU- or MSVC-style, archives or links, and stages explicit install mappings. Any declared argv step marks the artifact non-hermetic. Windows MSVC DLLs are staged in `bin` and import libraries in `lib`. |
| ABI | `Toolchain::abi_profile` derives an `AbiProfile` for a build profile and optional C++ standard; `fingerprint` hashes it and `check` reports the first mismatch. | Unknown C runtimes are errors. GCC/Linux Clang default to libstdc++, target and compiler family set other defaults, and Clang respects an explicit standard-library override. libstdc++ sets the C++11 ABI flag; an MSVCRT profile uses the selected debug mode and preserves static linkage. |
| Toolchain | `ProbeEnv::from_process` snapshots PATH directories and Unicode environment pairs. `detect` returns toolchains in probe order, then path order, and collects probe errors. | CC/CXX accept executable paths or names, not shell snippets, and are probed first. The Apple SDK probe precedes PATH-based Clang, which remains a fallback and reads the effective macOS deployment target when reported. The Apple SDK probe uses `xcrun --sdk macosx` and returns no candidates off macOS or when xcrun or Apple clang is unavailable. GCC/Clang report version and target; getconf identifies host glibc, while Linux GNU cross compilers preprocess their target’s libc headers. On Windows, `msvc_installations` uses vswhere to select the latest VC tools for x64 and ARM64 targets available to the requested host and records the compiler banner version separately. `MsvcEnvironment` derives INCLUDE, LIB, and PATH from the VC and SDK layouts without a developer prompt script. SDK discovery uses WindowsSdkDir or the default Windows Kits directory; without an SDK only VC paths are returned. `ClangClProbe` searches PATH and standalone LLVM; building requires the MSVC environment for the same target. Both Windows probes default to the dynamic CRT; ABI derivation selects its debug variant by profile. Both return no candidates when absent or on other OSes. |
| Build | `execute(&Plan, &ExecutionContext)` walks planned units in order, stages verified sources, and captures backend installs into CAS and the binary cache. | Cached units skip execution. Dependencies are copied into private verified prefixes. CMake, Meson and Autotools log to `dorn-<phase>.log`; Meson searches dependency pkg-config directories and passes `meson.*` as project options. On macOS, CMake, Meson, and native recipes use the selected toolchain's architecture and deployment minimum, and set loader-relative rpaths at build time; dylib install names use `@rpath`. Parallelism is within each backend invocation. |
| Cache | `BuildKey::compute(&BuildKeyInput)` returns a key. `ArtifactManifest::capture` ingests an install staging tree into CAS; `LocalBinaryCache` borrows CAS for `lookup` and `store`. | Artifact manifest v1 records non-hermetic status, sorted files and relocation prefixes. Its digest is published under `binary-cache/index-v1/<first 2 hex>/<remaining hex>`. Lookup verifies the manifest; consumers verify file bytes. |
| Staging | `dorn_build::staging::stage_source` extracts a verified CAS archive into a new destination. | Detect tar.gz and ZIP by magic. Reject unsafe paths, collisions, special files, and links escaping the staged tree. Strip a single common enclosing directory. Extraction completes in a sibling temp directory before renaming to the destination. Creating source symlinks on Windows requires OS permission. |
| CAS | `LocalCas::open` takes an explicit root. `put_bytes`/`put_reader` return a digest; `put_reader_expect` requires a matching digest. `read` returns verified bytes; `verify` checks without buffering the object. | A mismatch rejects the input without publication. Existing objects are not overwritten; read or verify reports `Error::Corrupt` for stored bytes that do not match. Only CAS may write object paths. |
| Lockfile | `Lockfile::from_str` parses v1 TOML; `to_string` validates and sorts targets, roots, feature coverage, full package identities, and conditional edges. `graph_for` returns the reachable graph for a covered target. | Path-source entries omit checksums; other sources require one. Unsupported versions, invalid checksums, duplicate identities, dangling edges, and empty target sets are errors. `[[registry]]` snapshots must be unique per source, `format = 1`, with a 64-hex lowercase SHA-256 commit OID; `sha512` pins are 128 lowercase hex. An uncovered target requires relocking. No ABI/host fields are stored. |
| Manifest | `Manifest::from_str` or `from_path` yields a typed manifest. `dependencies()` yields `DependencySpec`s with resolved sources and optional conditions. | Reject invalid targets, unknown registry aliases, conflicting source selectors, and unknown fields. `default` is reserved. Explicit target lists must be non-empty; an omitted list defaults to `Target::TIER1`. Build options are strings; publishing maps `recipe` and `dorn-native` to the recipe backend. |
| Install | `dorn_install::install` takes a `LocalCas` and `InstallRequest` with an absolute prefix, protected cache root, package-owned artifacts, and preferred strategies. | Preflight rejects conflicting ownership and links within the prefix. Reflinks use FICLONE on Linux, fclonefileat on macOS, and ReFS block cloning on Windows; unsupported volumes fall back to verified copies. Unix hardlinks are opt-in and require suitable CAS permissions. Only flagged pkg-config and CMake text is patched during installation. |
| CLI | `dorn_cli::run` parses global options and dispatches subcommands. | Lock resolves all manifest targets; `--locked` rejects missing or changed output. Fetch imports locked sources for one target. Build requires a lock; install creates one if absent. Both accept a release or debug profile. Install defaults to the project's `.dorn/prefix` for the host and `.dorn/targets/<triple>/prefix` for other targets. Verify and uninstall use the same defaults and read receipts instead of building. An explicit prefix must be absolute. |

### CLI commands

| Command | Purpose |
| --- | --- |
| `init` | Write a project manifest without overwriting one. |
| `lock` | Resolve the workspace or project with the adaptive engine; `--locked` checks without replacing the lockfile. |
| `fetch` | Fetch verified archives for the selected locked target. |
| `sbom` | Export the locked graph as CycloneDX 1.5 JSON. |
| `publish` | Pack and publish to a local registry. |
| `migrate` | Import Conan or vcpkg projects and recipes without executing them. |
| `build` | Plan and build locked dependencies; optionally export compiler commands. |
| `install` | Resolve if the lock is missing, then build and materialize a prefix; `--verify` checks existing receipts without resolving or building. |
| `uninstall` | Remove matching files owned by a package's receipts. |
| `toolchain` | `list` probes compilers and prints candidates. |
| `cache` | `gc` marks and sweeps, `verify` rehashes, `push` publishes signed artifacts; `stats` is a stub. |
| `abi` | `show` prints the host ABI. |
| `config` | Show effective user configuration and resolved cache paths (`--json` for JSON). |
| `completions` | Generate shell completion scripts (`bash`, `zsh`, `fish`, `powershell`, `elvish`). |
| `help` | Show command help. |

Global options are `--manifest-path`, `--cache-dir`, `--offline`,
`--allow-unsandboxed` (recipe steps only), `--verbose`, `--target`, and `--color`.

Apple clang candidates store the compiler family and banner version in `Toolchain.compiler`
and tool paths in `cc` (clang), `cxx` (clang++), `linker` (ld), and `archiver` (ar).
`Toolchain.apple_sdk` stores the SDK path and version, the libtool path (if found), and the
deployment target from `ProbeEnv.vars["MACOSX_DEPLOYMENT_TARGET"]` or the SDK's
`DefaultDeploymentTarget`. SDK and deployment versions are normalized to three components.
For arm64 candidates the deployment target is clamped to at least macOS 11.0.0;
x86-64 candidates retain the selected version. The per-candidate deployment target also
supplies `CRuntime::Darwin::min_os` for ABI derivation, and the probe records libc++.
The probe emits one candidate per supported SDK architecture in `Toolchain.target`
(`aarch64-macos` for `arm64`, `x86_64-macos` for `x86_64`), with clang's default
architecture first when supported. The target describes compilation, not the host.

CMake and Meson reject package options that conflict with the selected Darwin architecture, deployment target, or SDK path.
Deployment versions are compared numerically; CMake also accepts SDK names that resolve to the selected SDK path.
CMake and Meson use cross mode for non-native Darwin architectures and restrict target pkg-config lookup to dependency prefixes. CMake roots package, library, and header lookup in dependency prefixes and the selected SDK. Meson leaves build-machine pkg-config lookup unchanged, and its compiler commands carry the selected target flags and loader-relative rpath without overriding project defaults or package options.
Native Darwin Autotools builds compile and link with the selected deployment minimum.
After Meson installs, Dorn repairs staging-relative Mach-O load paths and restores the loader-relative library rpath if Meson stripped it.

## 7. Data flow: `dorn install`

1. Parse the manifest into a `ResolveRequest`. A `Solver` uses registry metadata and
   the optional prior lock to produce a universal lock.
2. Project the chosen target with `Lockfile::graph_for`; relock if uncovered. Detect and
   select the toolchain and derive the ABI. `Planner` takes the lock, target, ABI, and
   allowed configurations, and uses the projected graph to form a dependency-ordered plan.
3. Compute build keys dependency-first and look them up in the binary cache during
   planning. On a hit, use the artifact manifest and its CAS
   blobs for materialization. A missing/corrupt blob or incompatible ABI is not a usable hit.
4. On a miss, fetch source bytes into CAS with the expected checksum and check it against
   the lock. Stage verified sources, run the backend's configure/build/install phases,
   put the staged artifact bytes in CAS, and store the manifest under the build key.
5. Materialize package-owned artifacts into the prefix, relocate private outputs only,
   and return receipts with installed digests.

The networked zlib fixture installs to the default prefix, verifies its receipts and
original CAS objects, and checks that a CMake consumer links the static library from the
prefix and runs a compression round trip. Static linking needs neither rpath nor
`LD_LIBRARY_PATH`.
On Linux, a second zlib fixture checks that its shared library has origin-relative
RUNPATH and the consumer runs without `LD_LIBRARY_PATH`. The inih r58 fixture builds
using Meson and links a C consumer against the installed static library.

## 8. On-disk layout and file formats

Current encodings: lockfile `version = 1`, artifact manifest `schema = 1`,
local/sparse TOML registry `index = 1`, Git registry `schema: 1`, and build
recipe `recipe = 1`. ABI fingerprints and build keys use `abi-v1` and
`dorn-buildkey-v1` respectively.

Dorn recipe steps use `DORN_BUILD_DIR` and `DORN_INSTALL_DIR`.

At the project root: handwritten `dorn.toml` and generated `dorn.lock`. Today, CAS takes a
caller-supplied root and creates `tmp/` and `objects/`; a blob lives at
`objects/<first two hex digits>/<remaining 62>`. Each receipt at
`<prefix>/.dorn/receipts/<name-with-slashes-as-__>-<version>.toml` records the full
package identity and path-sorted files with their post-relocation digests and actual
strategies. Reinstalling the same identity can replace its own files; another owner
must be uninstalled first. Verify reports missing or modified files; uninstall
leaves modified files and their remaining receipt entries in place.

`dorn cache gc [--dry-run]` marks indexed artifact manifests and their file digests,
plus lockfile archive digests recorded in `roots/<project-id>.toml` by fetch, build,
install, and by lock when the lock pins Conan/vcpkg archives. Receipts are not roots. It reports reclaimable or freed bytes and
leaves objects less than one hour old alone. It also removes cached Conan/vcpkg archives
under `registry/foreign-archives` whose BLAKE3 digest is not a root, with the same age
rule. GC takes the exclusive CAS lock;
fetch, build, and install hold a shared lock while using CAS. To unpin a deleted
project, remove its roots file. `dorn cache verify` rehashes the CAS and reports corruption.

**Local/sparse TOML registry v1:** `config.toml` declares `index = 1`, `protocol = "dorn"`,
and the identity `url`. A manifest registry alias may set `index` to a project-relative
directory or an HTTP(S) endpoint; `url` stays the source identity. A local index must
declare the same identity as the alias. Registry aliases with the default identity
can point default-sourced dependencies at a local mirror without redefining `default`.

**Registry trust:** `config.toml` may advertise `keys = ["ed25519:<base64>"]`, but
advertised keys are not trust anchors. Set `trusted-keys = ["ed25519:<base64>"]` on
a Dorn manifest registry alias to pin public keys obtained out of band. Local and
sparse indexes then require an adjacent `.toml.sig` containing a standard Base64
Ed25519 signature over the exact index bytes. Any pinned key may verify it, permitting
rotation by overlapping old and new pins. Offline checks verify cached indexes and
signatures again. Without pins, verification is not required; archive checksums still
apply. Signatures provide authenticity, not freshness or rollback protection.

Entries live at `index/<namespace>/<leaf>.toml` (no namespace directory for an unscoped
name). A `[[version]]` entry supplies `version`, BLAKE3 `checksum`, and a slash-relative
`archive` path; `yanked` defaults to false. Each `[[version.dependency]]` supplies `name`
and semver `req` with optional `source` (same registry if absent), `cfg`, `features`,
`optional`, and `default-features`. `[version.features]` is the feature table.
An optional `build = { backend = "cmake", options = { ... } }` defaults to CMake
without options. Build reads it by full package identity at build time; it is not in
the lock. Options participate in build keys. CMake reads `shared` (default `OFF`) and
passes `cmake.<variable>` entries as `-D<variable>=<value>`.
Use `{ url = "https://..." }` for sparse HTTPS, or a path or `file://` URL for a local
registry whose declared config URL becomes the identity. `protocol` defaults to Dorn;
an explicit `index` can still select a mirror for a canonical URL. Sparse indexes use the
same relative paths, and archives may also use absolute HTTPS URLs. Metadata and ETags
are cached under `registry/<base-url-digest>/`; `--offline` requires cached metadata and
uses CAS for previously fetched HTTP archives. Both adapters verify archive digests.
Use `build = { backend = "recipe" }` for an embedded recipe. The pinned LZ4 fixture
builds and installs a static library and links its round-trip consumer directly with the
C compiler, without CMake.
MSVC and clang-cl recipes link bare dependency names as `name.lib` (or accept the
`.lib` suffix explicitly). A shared library must export its public symbols in its
sources, typically via `__declspec(dllexport)` guarded by a recipe library define;
the build requires an import library and stages it separately from the DLL.

**Git registry v1:** The [registry format specification](https://github.com/dorn-project/registry/blob/main/SPEC.md)
defines `git-index/v1/manifest{,.sig}.json`, package shards under `git-index/v1/packages/`,
and authenticated recipe v1 sidecars and patches under `packages/`. Shard
digests support lazy incremental fetches, and signed upstream SHA-256/SHA-512
pins plus BLAKE3 raw-archive addresses make metadata-only locks possible.
Clients validate updates using the signed sequence and manifest digest,
so depth-one shallow fetches suffice.
Clients record registry identity, schema, commit OID, sequence and manifest
digest, and retain each selected release's source pins and provenance.
Build metadata comes from that exact snapshot, not the current ref. Registry
publish tooling and client integration are separate roadmap items.

**Per-user cache root:** `--cache-dir` takes precedence over `DORN_HOME`; otherwise
Linux uses `$XDG_CACHE_HOME/dorn` (fallback `~/.cache/dorn`), macOS uses
`~/Library/Caches/dorn`, and Windows uses `%LOCALAPPDATA%\dorn`.
`dorn_cli::paths::CachePaths` computes `cas/`, `binary-cache/`, `build/`, and `staging/`
without touching the filesystem. Cache consumers will create those directories as needed.

### Example `dorn.toml`

```toml
[package]
name = "acme/demo"
version = "0.1.0"
description = "A sample C++ package"
cxx-standard = "20"
targets = ["aarch64-macos", "x86_64-linux-gnu", "x86_64-windows-msvc"]

[registries]
conan-center = { protocol = "conan", url = "https://conan.example/" }

[dependencies]
"madler/zlib" = "1.3"

[target.'cfg(windows)'.dependencies]
"win/sdk" = { version = "^1", registry = "conan-center" }

[build]
backend = "cmake"
options = { BUILD_SHARED_LIBS = "OFF" }
```

### Remote binary cache

Set `[cache] remote = "https://cache.example/"` (or a `file://` directory) and
`trusted-keys = ["ed25519:<base64 public key>"]` in the project or workspace root.
On an exact local miss, look up `index/<2>/<62>` and its detached `.sig`. The
signature uses the registry's Base64 Ed25519 format, but signs
`dorn-remote-cache-v1\n`, the relative index path, a newline and exact index bytes,
binding the digest to the build key. Unsigned or untrusted entries warn and miss.
Import manifests and file blobs from `objects/<2>/<62>` only after digest verification;
publish the local index last. Offline mode skips the remote.

The remote is read-only during builds. Publish an explicit full key with
`dorn cache push <key> --allow-write --signing-key <seed-file>`; the file holds a
32-byte Ed25519 seed matching a configured pin. Push verifies local objects, uploads
objects before the index and signature and refuses to replace differing entries.
HTTPS servers need GET and conditional PUT (`If-None-Match: *`); there is no
authentication or S3-specific client in this baseline.

### Example `dorn.lock`

The example uses fixture checksums and registry URLs, not live packages. The Windows
edge reaches the same namespaced package identity as the
manifest's Conan dependency.

```toml
# Generated by dorn. Do not edit.
version = 1
targets = ["aarch64-macos", "x86_64-linux-gnu", "x86_64-windows-msvc"]

[[roots]]
source = "path+."
targets = ["aarch64-macos", "x86_64-linux-gnu", "x86_64-windows-msvc"]

[[package]]
name = "acme/demo"
version = "0.1.0"
source = "path+."

[[package.dependency]]
name = "madler/zlib"
version = "1.3.1"
source = "registry+dorn+https://index.dorn.invalid/"

[[package.dependency]]
name = "win/sdk"
version = "1.0.0"
source = "registry+conan+https://conan.example/"
cfg = "cfg(windows)"

[[package]]
name = "madler/zlib"
version = "1.3.1"
source = "registry+dorn+https://index.dorn.invalid/"
checksum = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"

[[package]]
name = "win/sdk"
version = "1.0.0"
source = "registry+conan+https://conan.example/"
checksum = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
```

#### Git registry v1 in the manifest and lock

A manifest enables a Git registry with `protocol = "git"`. `url` is the signed
registry identity (HTTPS), `index` the Git transport location (defaults to `url`;
relative paths resolve from the project), `ref` a full ref name (default
`refs/heads/main`), `trusted-keys` the required Ed25519 roots, and optional
`minimum-sequence`. `[registries.default]` with `protocol = "git"` and no `url`
selects `https://github.com/dorn-project/registry`; otherwise the default registry
is unchanged. That identity alone may omit `trusted-keys`: it then trusts the
compiled-in `DORN_PROJECT_REGISTRY_KEYS` (currently the staging key), never keys
read from the registry. An explicit list replaces them. Overlays are rejected.

The cache is a bare SHA-256 repository under
`<cache>/registry/git/<blake3(identity NUL ref)>/` (one checkpoint per identity and ref), fetched depth 1 with `--filter=blob:none`
and explicit refspecs into `refs/dorn/candidate`; only an authenticated head is
promoted to `refs/dorn/head`, recorded in an atomically written checkpoint, and
retained under `refs/dorn/seen/<oid>`. Shards and sidecars are read lazily.

A lock records each used Git registry and per-package SHA-512 and provenance;
the transport location, ref and keys stay local policy:

```toml
[[registry]]
source = "registry+dorn+https://github.com/dorn-project/registry"
format = 1
revision = "<64-hex SHA-256 commit OID>"
sequence = 7
manifest = "blake3:<manifest digest>"

[[package]]
name = "demo/wrapper"
# ... checksum, sha256 and download-url as for other sources
sha512 = "<128 hex>"
provenance = { ecosystem = "vcpkg", status = "verified", license = "MIT OR Apache-2.0" }
```

`dorn lock` replays the recorded snapshot (signatures and digest, no freshness check)
so a newer signed head never moves an existing lock; if resolution fails against it
(for example a new dependency) and the run is neither `--locked` nor `--offline`,
it relocks from the current signed head. Fetch, build and install always replay the
recorded snapshot, and offline never fetches. Locking downloads no archive; fetch
verifies BLAKE3 plus every recorded SHA-256/SHA-512 before CAS import and on every
CAS hit. Builds read a release's sidecars from the recorded snapshot and verify their
BLAKE3 digests (and the recipe's identity, source and patch list against the release).
Staging then strips exactly `strip_components` leading directories, which must form a
single-directory chain, and applies the `-p1` patches in order with `git apply` (no
fuzz, no paths outside the tree, no repository config from the archive). The extracted
tree never aliases CAS content. A sidecar `recipe.toml` replaces any recipe in the
archive. Strip count, recipe and patch digests are part of the build key.
Signed build metadata may also specify a relative `source_subdir` within
the staged tree; omission means the staged root. Backends using this
field must confine it to that tree and include it in the build key.

### SBOM, compiler commands, and local publication

- `dorn sbom [--format cyclonedx-json] [--timestamp]` writes CycloneDX 1.5 JSON
  for the selected locked target without opening a registry. It includes path roots
  and dependency edges. BLAKE3 is the locked archive digest; optional `sha256`
  and `download_url` provenance is captured in locks when available; Git registry
  releases add SHA-512 and the license. SHA-256 is
  registry metadata; BLAKE3 remains the digest verified when importing source.
  Time is omitted unless requested.
- `dorn build [--target <triple>] --compile-commands` merges locally available CMake
  and native recipe compiler commands for that target into
  `.dorn/targets/<triple>/compile_commands.json`; the host target also refreshes the
  legacy `.dorn/compile_commands.json` and `.dorn/compile_flags.txt`. Legacy cache
  hits and artifacts imported from a remote may not have machine-local command data.
  CMake export requires a generator that supports it (Makefiles or Ninja). Dorn does
  not fabricate commands for the consumer. Each target directory also gets
  consumer settings for its default install prefix:
  - `compile_flags.txt` for consumer sources: for GCC-compatible compilers,
    `--target=<-dumpmachine>`, `--sysroot` when `-print-sysroot` reports one (or the
    selected Apple SDK), and `-isystem` entries from the compiler's `-E -v` search
    list, then `-I` for that prefix's `include` directory. Only the selected host
    compiler is queried; target binaries never run. MSVC-style compilers get only `-I`.
  - `toolchain.cmake` with the selected compilers. Cross targets set the CMake system
    name and processor, an explicit compiler sysroot other than `/`, roots package,
    library and header lookup in that target's prefix, and clear the emulator;
    the host toolchain appends `.dorn/prefix` to `CMAKE_PREFIX_PATH`.
  - `CMakePresets.json` (version 4, CMake 3.23+) with configure preset
    `dorn-<triple>`, `toolchainFile` `${fileDir}/toolchain.cmake`, binary dir
    `${sourceDir}/build/dorn-<triple>` for the host, and the build profile.
    Non-host binary dirs append the first 12 hex digits of the install prefix path's
    BLAKE3 digest so they don't reuse cached library paths from the old shared prefix.

  `.dorn/CMakePresets.json` includes every exported target; consumers include it from
  their own `CMakeUserPresets.json`. Dependency compiler commands remain the
  real commands; clangd needs `--query-driver` to read cross GCC system headers from
  them. A consumer configured with a Dorn preset gets its own compilation database
  from CMake, using dependencies found through the selected toolchain file. Install
  dependencies for that target before configuring the preset; installing another
  target does not replace them. An explicit `install --prefix` does not change the
  generated files. Meson/Autotools command export is not provided.
- `dorn publish --registry <local-path> [--signing-key <32-byte-seed>]` packs one
  project. `[package].include` and `exclude` are slash-relative globs; exclude
  wins. By default all regular files are included except the top-level `.dorn/`,
  `target/`, and `.git/`; explicitly exclude other generated or private files.
  The gzip header and tar ownership/timestamps are fixed, with normalized modes
  preserving executable status on Unix. The initialized registry serializes local
  publishers, refuses duplicate versions, and atomically replaces the validated
  package index after publishing the archive. A signed index must be re-signed over
  its exact bytes; a reader racing the detached-signature replacement may reject
  the pair until both replacements finish. HTTP publication is deferred.
- `dorn migrate conan|vcpkg <path> [--out <dir>] [--registry <alias>] [--map <file.toml>] [--fetch]`
  writes new files only. Project inputs produce `dorn.toml` and `MIGRATION.md`.
  Projects with imported dependencies point the selected alias at a placeholder
  `./registry`; populate it or edit the URL. Empty projects omit the registry.
  A mapping file is a flat TOML table, e.g. `"conan:fmt" = "vendor/fmt"`.
  Unmapped names fall back to their ecosystem namespace, except the built-in
  mappings for zlib, fmt, and spdlog. Conan exact references stay exact; simple
  conjunctive ranges become SemVer requirements. Conan tools, options, dynamic
  calls, and unsupported references require manual review. vcpkg minimum
  versions, features, and portable OS/arch boolean expressions translate to
  native dependency declarations; host tools, unsupported platform tokens,
  overrides, and nonzero dependency port revisions are not resolved for you.

  A sibling `portfile.cmake` or `conandata.yml` selects recipe conversion.
  A parent directory of recipe folders imports the immediate child recipes
  into one shared registry, so dependencies between imported ports resolve
  there. Batch drafts are grouped under `drafts/<package>/`. Failed recipes
  and unsupported release archives are reported without stopping their siblings.
  Literal upstream sources and CMake/Meson metadata yield `index-draft.toml`;
  without a recognizable backend the command also emits a `recipe.toml`
  skeleton. `--fetch` is opt-in and incompatible with `--offline`. It retrieves
  HTTPS archives, verifies the foreign SHA-512/SHA-256 pin, derives BLAKE3, and
  writes loadable local registry files when a backend is recognized.
  The report marks omitted behavior, including patches and foreign packaging,
  as partial. Verify those omissions and inspect upstream build scripts before
  using the registry. Neither Python nor portfile CMake runs during migration;
  runtime compatibility is not a goal.

### Linux cross-compilation

`dorn build --target aarch64-linux-gnu` and `dorn install --target aarch64-linux-gnu`
use the specified projection of a lock that already covers that target. On an x86-64
Linux GNU host, install GCC and its target libc headers (e.g.
`gcc-aarch64-linux-gnu`, and `g++-aarch64-linux-gnu` for C++). The GCC probe finds
`<triple>-gcc[-N]` on PATH, checks `-dumpmachine`, and derives the target runtime
from the compiler's headers, never from host `getconf`. The target is part of the
ABI fingerprint; it cannot reuse host artifacts.

The compiler supplies its own system headers and sysroot. CMake gets a generated
Linux toolchain file with target compilers and dependency roots; programs are looked
up on the host, packages/libraries/includes in target roots only. Meson gets a cross
file with no executable wrapper and target pkg-config locations; Autotools receives
both `--build` and `--host`. Recipes use the selected compilers directly, and cross
builds reject arbitrary recipe steps. The executor never requests tests or configures
an emulator. Upstream build scripts remain trusted code, not sandboxed; packages
that require running their target binaries during configuration need a cross-build
override or recipe. Use a separate install prefix when keeping multiple targets.

X2 remote execution is deferred: matching target ABI alone does not describe a
remote worker's host tools, SDK/sysroot, environment, or isolation. See
[docs/remote-execution.md](docs/remote-execution.md) for the proposed threat
model, worker-input content addressing, per-OS isolation, result trust, cache
interaction, determinism checks, and open questions before implementation.

## 9. Open questions

- How should adapters compare non-SemVer vcpkg schemes such as version-date and version-string?
- What namespace ownership and verification policies should registries adopt?
- What public index will replace `DEFAULT_REGISTRY_URL`, currently the reserved
  placeholder `https://index.dorn.invalid/`?
