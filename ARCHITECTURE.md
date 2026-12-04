# Boba architecture

## 1. Goals and non-goals

Boba is a Rust package manager for C and C++. Windows, Linux, and macOS are first-class
targets on x86-64 and ARM64. The goal is reproducible resolution and ABI-aware, binary-first
installation with a source-build fallback. The foundation provides contracts and local
primitives, not a working remote registry or install pipeline.

Boba orchestrates existing build systems; it is not a build system, IDE integration, or
package hosting service. Cross-compilation is a later phase, not a requirement for native
end-to-end operation.

## 2. Prior art

| Project | Take | Do not adopt now |
| --- | --- | --- |
| [Cargo](https://doc.rust-lang.org/cargo/reference/) | Declarative manifests, lockfiles, workspaces, and a sparse index. | Rust-specific build conventions or a required central registry. |
| [Conan 2](https://docs.conan.io/2/reference/binary_model/package_id.html) | Use `package_id` and settings as precedent for explicit ABI identity. | Python-scripted recipes as the default. |
| [vcpkg](https://learn.microsoft.com/en-us/vcpkg/reference/binarycaching) | ABI hashes for binary caching; triplets inform Boba's `Target`. | A ports tree coupled to the tool repository. |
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
Publication is atomic for object visibility, not a guarantee of crash durability. Reads verify
content; existence checks and repeat puts do not.

### ADR-2 — Accepted: explicit ABI fingerprints

**Decision:** `AbiProfile::fingerprint` hashes an explicit canonical text format beginning with
`abi-v1`, never serde or `Debug`. Fields have a fixed order, values are escaped, and flags
are ordered by key. `AbiProfile::check` requires exact equality in v1.
**Rationale:** ABI inputs are inspectable, independently testable, and versioned.
**Consequences:** Conservative misses are preferable to incompatible hits. Directional
rules such as minimum glibc compatibility are deferred.

### ADR-3 — Accepted: dependency-aware build keys

**Decision:** `BuildKey::compute` hashes the full package ID, source checksum, ABI fingerprint,
ordered options, and sorted dependency keys in the `buildkey-v1` encoding.
**Rationale:** The Merkle-style dependency keys propagate a changed input to its dependents.
**Consequences:** Keys are computed dependency-first and ignore dependency enumeration order.
On-disk path spellings are inputs for local sources; non-UTF-8 paths use OS-tagged encoded
bytes, not a portable name.

### ADR-4 — Accepted: separate version resolution from binary compatibility

**Decision:** A resolver (PubGrub planned) selects versions; the ABI layer selects compatible
binaries. The lockfile records package identities, checksums, and edges, not ABI or toolchains.
**Rationale:** One checked-in lock should serve all platforms without pinning installed compilers.
**Consequences:** A target is still an input to `ResolveOptions`. How target-specific branches
are captured without making the shared lock host-specific is still open.

### ADR-5 — Accepted: build-system adapters

**Decision:** `boba_build::BuildBackend` adapts configure, build, and staged install for
CMake, Meson, Autotools, and MSBuild.
**Rationale:** C/C++ packages already ship build definitions Boba can invoke.
**Consequences:** Backend types exist, but all phases return `Unimplemented` today.
Staged output is distinct from installation into a user prefix.

### ADR-6 — Proposed: materialize from CAS

**Decision:** Try Reflink → Hardlink → Copy by default where safe and supported; do not use
symlinks on Windows. The scaffold takes an explicit `InstallRequest::strategy_preference`.
**Rationale:** Materialization can reuse stored bytes without making filesystem capabilities
a requirement.
**Consequences:** Validate relative artifact paths and conflicts before writing. Do not
hardlink files that will be mutated or relocated; this would mutate the CAS. Fall back to
copy and keep OS-specific loader handling in the installation boundary.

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

**Decision:** Keep shared identities in `boba-core`, put policy in its owning crate, and
compose subsystems in the CLI.
**Rationale:** Agents can implement subsystems in parallel against named boundaries.
**Consequences:** No reverse edges to the CLI, and no dependency cycles. Changes to shared
types or versioned encodings need coordinated review.

## 4. Crate map

Arrows point from a Cargo workspace member to its direct workspace dependencies, including
scaffold dependencies not yet called at runtime.

```mermaid
flowchart TD
    boba-cli --> boba-core & boba-manifest & boba-lockfile & boba-abi & boba-toolchain & boba-cas & boba-registry & boba-resolver & boba-cache & boba-build & boba-install
    boba-manifest --> boba-core
    boba-lockfile --> boba-core
    boba-abi --> boba-core
    boba-toolchain --> boba-core & boba-abi
    boba-cas --> boba-core
    boba-registry --> boba-core & boba-cas
    boba-resolver --> boba-core & boba-registry & boba-lockfile
    boba-cache --> boba-core & boba-cas & boba-abi
    boba-build --> boba-core & boba-abi & boba-toolchain & boba-cas & boba-cache
    boba-install --> boba-core & boba-cas & boba-cache
```

| Crate | Responsibility | Must not do | Current status |
| --- | --- | --- | --- |
| `boba-core` | Shared package identity, target, and digest | Resolve or store packages | Models, validation, hashing, host target |
| `boba-manifest` | Read project configuration | Evaluate target conditions or resolve | Strict TOML parsing and unconditional dependency conversion |
| `boba-lockfile` | Read/write resolution snapshots | Choose or fetch versions | Deterministic v1 serialization and version checking |
| `boba-abi` | Describe and compare binary ABI | Probe or build | Fingerprint and exact comparison |
| `boba-toolchain` | Discover compiler candidates | Choose ABI or build | Environment snapshot and aggregation; probes stubbed |
| `boba-cas` | Store and verify byte objects | Interpret sources or maintain indexes | Disk CAS and benchmarks |
| `boba-registry` | Enumerate package versions and import source | Resolve or unpack sources | Memory adapter; sparse HTTP stubbed |
| `boba-resolver` | Turn dependency requirements into a lock | Build or install | Entry point stubbed |
| `boba-cache` | Identify builds and index artifact blobs | Build or materialize artifacts | Build keys and artifact model; local index stubbed |
| `boba-build` | Order builds and run staged backend phases | Solve versions or write to the user prefix | Graph ordering and benchmark; backends and executor not implemented |
| `boba-install` | Materialize artifacts into a prefix | Build or select versions | Types and entry point; materialization stubbed |
| `boba-cli` | Parse flags, dispatch, report outcomes | Implement subsystem policy | Init and host ABI display work; other commands stubbed |

## 5. Core data models

| Crate | Main types |
| --- | --- |
| `boba-core` | `PackageName`, `Version`/`VersionReq`, `SourceId` (registry, Git, or path), `PackageId`, `Digest`, `Target` (`Arch`, `Os`, `Env`), `DependencySpec`, `PackageSummary` |
| `boba-manifest` | `Manifest`, `Package`, `Dependency`, `DetailedDependency`, `TargetDependencies`, `Build`, `BuildBackend` (the manifest enum) |
| `boba-lockfile` | `Lockfile`, `LockedPackage` |
| `boba-abi` | `AbiProfile`, `CompilerId`, `CompilerFamily`, `CxxStdlib`, `CRuntime`, `Compatibility` |
| `boba-toolchain` | `Toolchain`, `ProbeEnv`, `ToolchainProbe` |
| `boba-cas` | `LocalCas` |
| `boba-registry` | `Registry`, `MemoryRegistry`, `SparseHttpRegistry` |
| `boba-resolver` | `ResolveOptions` |
| `boba-cache` | `BuildKey`, `BuildKeyInput`, `ArtifactManifest`, `ArtifactFile`, `BinaryCache`, `LocalBinaryCache` |
| `boba-build` | `BuildUnit`, `BuildGraph`, `BuildContext`, `BuildBackend` (the adapter trait) |
| `boba-install` | `InstallRequest`, `InstallReceipt`, `LinkStrategy` |
| `boba-cli` | Private clap `Cli`/`Command`; public `run() -> ExitCode` |

A `PackageName` is 1–64 ASCII characters, begins with a lowercase letter, and contains
only lowercase letters, digits, hyphens, or underscores. `PackageId` includes name, semantic
version, and source. Triple syntax is `<arch>-<os>[-<env>]`, e.g.
`x86_64-windows-msvc`, `aarch64-linux-musl`, or `aarch64-macos`.

## 6. Subsystem contracts

| Subsystem | Inputs and outputs | Invariants, errors, and platform notes |
| --- | --- | --- |
| Registry | `Registry::versions(&PackageName)` yields `Vec<PackageSummary>`; `fetch_source(&PackageId, &LocalCas)` yields a `Digest`. | `MemoryRegistry::add` validates source bytes against the summary checksum; fetch matches the full ID. Unknown names list no versions; missing IDs, checksum mismatches, and CAS errors are distinct. The sparse HTTP adapter has no networking yet. |
| Resolver | `boba_resolver::resolve` takes root `DependencySpec`s, a `Registry`, and `ResolveOptions` with target and optional prior lock; returns `Result<Lockfile, Error>`. | Currently `Unimplemented`. Plan deterministic, explainable version selection; do not select ABI or run builds. A target constraint may select dependencies without encoding a host compiler in the lock. |
| ABI | `AbiProfile::fingerprint` returns a digest; `check` compares the required profile to a provided one and reports the first mismatched field. | Target, compiler family/version, C++ standard library, C runtime, C++ standard, build profile, and flags must match. Runtime variants represent glibc minimum, musl, MSVCRT static/debug, Darwin minimum OS, or other. Minimum versions are compared exactly today; Linux symbol floors, MSVC runtime choices, and macOS deployment targets must not be inferred from OS alone. |
| Toolchain | `ProbeEnv::from_process` snapshots PATH directories and Unicode environment pairs. `detect` returns candidates and errors from `default_probes` in probe order. | Errors do not stop subsequent probes. The env, GCC, Clang, MSVC, and Apple probes all return `Unimplemented`. Plan MSVC discovery through vswhere, Apple discovery through xcrun, and preserve separate host and compiler targets. |
| Build | `BuildGraph::topological_order` yields dependency-first unit indexes. `BuildBackend` phases take `BuildContext` with source/build/stage paths, toolchain, ABI, options, and jobs. | Lowest ready index wins; invalid edges and cycles are distinct errors. `CMakeBackend`, `MesonBackend`, `AutotoolsBackend`, and `MsBuildBackend` return `Unimplemented` for all phases; no process scheduler exists. Backends will use target-appropriate generators and arguments without assuming POSIX shell or executable names. |
| Cache | `BuildKey::compute(&BuildKeyInput)` returns a key. `BinaryCache::lookup` yields `Result<Option<ArtifactManifest>, Error>`; `store` maps the key to that manifest. | Miss is distinct from failure. An `ArtifactFile` describes a slash-separated relative path, digest, and executable flag, not a native path; bytes live in CAS. `LocalBinaryCache` returns `Unimplemented` for both operations. |
| CAS | `LocalCas::open` takes an explicit root. `put_bytes`/`put_reader` return a content digest; `contains`/`path` only locate; `read` returns verified bytes. | A failed or interrupted write must not expose partial bytes as an object. I/O errors (including a missing object) are distinct from `Error::Corrupt`. No platform-specific rename-over-existing requirement; callers must not mutate object paths. |
| Lockfile | `Lockfile::from_str` parses v1 TOML; `to_string` returns comment-prefixed TOML sorted by name/version with tie-breakers and sorted edges. | Wrong versions report `UnsupportedVersion`; TOML errors are separate. Each entry has source and checksum. V1 has no ABI/host fields; dependency edges are unchecked strings by convention in `name version` form. |
| Manifest | `Manifest::from_str` or `from_path` yields a typed manifest. `dependencies()` yields only unconditional `DependencySpec`s. | Reject unknown fields, invalid package names, and invalid versions; distinguish read errors from parse errors. Target conditions remain uninterpreted keys. Build options are strings; the `boba-native` enum value has no adapter. |
| Install | `boba_install::install` takes a `LocalCas` and `InstallRequest` with prefix, artifacts, and preferred strategies; returns `Result<Vec<InstallReceipt>, Error>`. | Currently `Unimplemented`. Validate paths, ownership, and collisions before materialization. Plan DLL placement beside executables on Windows; reconcile Mach-O install names/rpaths on macOS and ELF RUNPATH on Linux. No Windows symlink privilege requirement. |
| CLI | `boba_cli::run` parses global manifest path, verbosity, and target flags and dispatches subcommands. | Init creates `boba.toml` under its directory argument (default current directory), never overwriting; ABI show displays `Target::host()` regardless of target override. Lock, fetch, build, install, toolchain list, and cache stats are stubs. Status and error rules follow ADR-8. |

## 7. Planned data flow: `boba install`

1. Parse the manifest. Evaluate target dependencies and resolve against registry metadata,
   using a previous lock when appropriate. Produce or reuse a lockfile.
2. Detect candidate toolchains, select one for the target, and derive the required ABI.
   Form the build graph and compute build keys in dependency-first topological order.
3. Look up each key in the binary cache. On a hit, use the artifact manifest and its CAS
   blobs for materialization. A missing/corrupt blob or incompatible ABI is not a usable hit.
4. On a miss, fetch source bytes from the registry into CAS, verify the locked checksum,
   then stage sources and run the backend's configure/build/install phases. Put staged
   artifact bytes in CAS and store the manifest under the build key.
5. Materialize the artifacts into the requested prefix and return install receipts.

Only parsing, metadata models, keys, graph ordering, and local blob primitives are in place.
There is no wired install pipeline yet.

## 8. On-disk layout and file formats

At the project root: handwritten `boba.toml` and generated `boba.lock`. Today, CAS takes a
caller-supplied root and creates `tmp/` and `objects/`; a blob lives at
`objects/<first two hex digits>/<remaining 62>`. No cache index, install receipt file, or
global cache root is implemented.

**Planned per-user cache root:** Linux `$XDG_CACHE_HOME/boba` (fallback `~/.cache/boba`),
macOS `~/Library/Caches/boba`, Windows `%LOCALAPPDATA%\boba`. The local index layout and
migration policy will be defined with the cache implementation.

### Example `boba.toml`

```toml
[package]
name = "demo"
version = "0.1.0"
description = "A sample C++ package"
cxx-standard = "20"

[dependencies]
fmt = { version = "^10", features = ["header-only"], default-features = false }

[features]
default = ["fmt"]

[target.'cfg(windows)'.dependencies]
win = { version = "^1", optional = true }

[build]
backend = "cmake"
options = { BUILD_SHARED_LIBS = "OFF" }
```

### Example `boba.lock`

The example uses fixture checksums and registry names, not live packages.

```toml
# Generated by boba. Do not edit.
version = 1

[[packages]]
name = "fmt"
version = "10.2.1"
checksum = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
dependencies = ["helper 1.0.0"]

[packages.source.registry]
name = "example"

[[packages]]
name = "helper"
version = "1.0.0"
checksum = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
dependencies = []

[packages.source.registry]
name = "example"
```

## 9. Open questions

- License: undecided.
- Lockfile edges: `"name version"` cannot disambiguate the same name and version from
  different sources. Decide the structured edge format and how to represent target branches.
- Installation ownership: `InstallRequest` contains artifact manifests without package
  identity, but `InstallReceipt` requires a `PackageId`. Define the association before
  materialization.
- Decide package namespaces, the target cfg-expression language, and recipes for packages
  without a supported build system.
- Specify registry index signing, key discovery and rotation, and trust policy.
