# Compatibility matrix

These are native source-build tests, not cross-compilation or package support
claims. The local matrix checks the SHA-256 of each pinned upstream archive
before creating a temporary registry. Dorn resolves, builds, and installs
offline; a CMake consumer links against the installed prefix and runs through
CTest. The FreeType and HarfBuzz cases extend the libpng → zlib graph to
HarfBuzz → FreeType → libpng → zlib. Protobuf builds against external Abseil,
and curl checks its TLS backend (OpenSSL on Unix, Schannel on Windows) and zlib
version at runtime.

Linux results are for Ubuntu 22.04.5 x86-64 (GCC 11.4, CMake 3.31.10, Meson
1.12.1, Ninja 1.13). The table reports only the configuration exercised, not
every build variant.

| Test | Library (upstream release) | Build system / configuration | Registry | Linux x86-64 | Windows x64 MSVC | macOS arm64 |
| --- | --- | --- | --- | --- | --- | --- |
| `zlib` | zlib 1.3.1 | CMake; consumer links static | Local Dorn v1 | Pass | Pass | Pass |
| `fmt` | fmt 11.2.0 | CMake; static | Local Dorn v1 | Pass | Pass | Pass |
| `spdlog` | spdlog 1.15.3 | CMake; static, external fmt | Local Dorn v1 | Pass | Pass | Pass |
| `nlohmann_json` | nlohmann/json 3.12.0 | CMake; header-only | Local Dorn v1 | Pass | Pass | Pass |
| `catch2` | Catch2 3.8.1 | CMake; static | Local Dorn v1 | Pass | Pass | Pass |
| `googletest` | GoogleTest 1.17.0 | CMake; static, no GoogleMock | Local Dorn v1 | Pass | Pass | Pass |
| `libpng` | libpng 1.6.47 | CMake; static, zlib dependency, alias-copy patch | Local Dorn v1 | Pass | Pass | Pass |
| `sqlite` | SQLite 3.49.1 | Declarative recipe; static amalgamation, loadable extensions disabled | Local Dorn v1 | Pass | Pass | Pass |
| `lua` | Lua 5.4.8 | Unix: upstream Makefile (`posix`); Windows: declarative recipe with MSVC; static | Local Dorn v1 | Pass | Pass | Pass |
| `pcre2` | PCRE2 10.45 | CMake; static, 8-bit API | Local Dorn v1 | Pass | Pass | Pass |
| `libuv` | libuv 1.51.0 | CMake; static | Local Dorn v1 | Pass | Pass | Pass |
| `yaml_cpp` | yaml-cpp 0.8.0 | CMake; static | Local Dorn v1 | Pass | Pass (CMake policy minimum 3.5) | Pass (CMake policy minimum 3.5) |
| `inih` | inih r58 | Meson; static C library only | Local Dorn v1 | Pass | Pass (`libinih.a`) | Pass |
| `libogg` | libogg 1.3.5 | Autotools; static | Local Dorn v1 | Pass | Not applicable (Autotools backend) | Pass |
| `zstd` | zstd 1.5.7 | CMake; static, upstream CMake subdirectory | Local Dorn v1 | Pass | Pass | Pass |
| `openssl` | OpenSSL 3.5.1 | Unix: Configure/Make; Windows: Configure `VC-WIN64A`/NMake; static, no apps or modules | Local Dorn v1 | Pass | Pass | Pass |
| `libjpeg_turbo` | libjpeg-turbo 3.1.1 | CMake; static, no SIMD | Local Dorn v1 | Pass | Pass | Pass |
| `boost` | Boost 1.88.0 | CMake; static Program_options and header-only Optional | Local Dorn v1 | Pass | Pass | Pass |
| `abseil` | Abseil 20240722.0 | CMake; static, C++17 | Local Dorn v1 | Pass | Pass | Pass |
| `protobuf` | Protobuf 28.3 | CMake; static, external Abseil, no protoc | Local Dorn v1 | Pass | Pass (dynamic MSVC runtime) | Pass |
| `curl` | curl 8.14.1 | CMake; static HTTP(S), zlib, OpenSSL on Unix or Schannel on Windows | Local Dorn v1 | Pass | Pass | Pass |
| `libxml2` | libxml2 2.14.4 | CMake; static, no iconv, Python, or modules | Local Dorn v1 | Pass | Pass | Pass |
| `freetype` | FreeType 2.13.3 | CMake; static, requires libpng and zlib | Local Dorn v1 | Pass | Pass | Pass |
| `harfbuzz` | HarfBuzz 11.2.1 | CMake; static, FreeType integration | Local Dorn v1 | Pass | Pass | Pass (Apple frameworks linked) |
| `glfw` | GLFW 3.4 | CMake; static, null platform, no graphics context | Local Dorn v1 | Pass | Pass (Win32 backend built, null platform used) | Pass |
| `icu` | ICU 77.1 | Unix: Configure/Make, static; Windows: upstream MSBuild solution, DLLs; Unicode data | Local Dorn v1 | Pass | Pass | Pass (bundled data, no Python) |
| `json_records_cli` | JSON records CLI | CMake app; nlohmann/json, SQLite, fmt | Local Dorn v1 | Pass | Pass | Pass |
| `yaml_log_filter_cli` | YAML log-filter CLI | CMake app; yaml-cpp, PCRE2, spdlog → fmt | Local Dorn v1 | Pass | Pass | Pass |
| `bsdtar` | libarchive 3.8.1 | Upstream CMake CLI; gzip via zlib and Zstandard via zstd | Local Dorn v1 | Pass | Pass (`zstd_static.lib`) | Pass |
| `sparse_https_json` | nlohmann/json 3.12.0 | CMake; header-only, downloaded through Dorn | Sparse HTTPS | Pass | Pass | Pass |
| `native_git_registry` | spdlog 1.15.3, fmt 11.2.0, nlohmann/json 3.12.0 | CMake; spdlog → fmt, separate C++ consumer | Native Git (local signed snapshots) | Pass | Untested | Pass |
| `conan_json` | nlohmann/json 3.12.0 | CMake; header-only, SHA-256 archive pin | Conan metadata fixture | Pass | Pass | Pass |
| `vcpkg_json` | nlohmann/json 3.12.0 | CMake; header-only, SHA-512 archive pin | vcpkg filesystem fixture | Pass | Pass | Pass |
| `lz4_msbuild` | LZ4 1.10.0 | MSBuild; upstream VS2022 project, static | Local Dorn v1 | Not applicable (MSBuild backend) | Pass | Not applicable (MSBuild backend) |

The two consumer CLIs declare their dependencies in `dorn.toml` and are
published to the temporary registry. Dorn's build command builds dependencies
of the root manifest, not the root itself, so each test locks the published
app from a second manifest, builds and installs it with Dorn, and runs the
installed executable on sample input.

The standalone upstream `bsdtar` test uses libarchive's own build and install
targets. Dorn resolves libarchive, zlib, and zstd from a temporary
`dorn.toml`, then builds and installs them. The installed executable reports
the pinned codec versions and creates and extracts both gzip- and
Zstandard-compressed archives. The test sets libarchive's
`CMAKE_INSTALL_LIBDIR=lib`; otherwise upstream's pkg-config install rule
targets `/pkgconfig` instead of the staging prefix.

The sparse test uses an immutable HTTPS metadata fixture because the CLI
rejects plaintext HTTP indexes. The foreign tests exercise the adapters'
supported static metadata layouts, not the full upstream ports or package
managers. They prefill the pinned-archive cache after fetching the upstream
archive; Dorn verifies the foreign pin when resolving and building offline.

The native Git test commits signed metadata to a temporary Git repository;
Dorn downloads the SHA-256-pinned archives from upstream over HTTPS. It
locks, builds, and installs three libraries, then publishes a new snapshot
without spdlog and verifies that the lock still references the original
revision. With the repository unavailable, Dorn reinstalls into an empty
prefix from cache, where the CMake consumer builds and runs.

zlib 1.3.1's CMake project always generates both static and shared targets.
The fixture disables versioned SONAME symlinks, as in the existing zlib e2e
tests, and links the static archive. On Unix, the libpng fixture switches its
CMake alias helper from symlinks to copies; the package's compiled sources are
unchanged. The Unix OpenSSL recipe removes two build-directory symlinks that
upstream's out-of-tree build creates and does not need after installation. The
Unix ICU recipe installs copies of its versioned Make configuration aliases. The zstd fixture
adds a top-level CMake file that delegates to upstream's `build/cmake`.
In each repacked fixture Dorn verifies the resulting archive's BLAKE3 checksum.

### Symlink boundary

- **Recipe step outputs:** after each successful argv step,
  `crates/dorn-build/src/recipe.rs:350–355` checks both build and install
  trees. `check_step_outputs` rejects non-regular entries without following
  symlinks (`recipe.rs:374–383`). This is the first rejection for the
  OpenSSL and ICU recipes; OpenSSL's two links are build-only.
- **Artifact capture:** all backends that finish installation reach
  `ArtifactManifest::capture` (`crates/dorn-build/src/executor.rs:182–191`).
  Stock zlib 1.3.1 without the fixture's CMake override installed the chain
  `libz.so → libz.so.1 → libz.so.1.3.1` into staging, then failed on
  `libz.so` at `crates/dorn-cache/src/local.rs:316–324`. The CMake backend
  does not run recipe step validation. Capture stops before any user-prefix
  materialization, so a build-only or install-only change cannot preserve
  these links under the current artifact format.

Proposed cache contract: version the manifest and represent symlinks as
typed entries with a relative target, not as dereferenced CAS blobs. Validate
at capture and on manifest read that each target resolves within the same
artifact; reject escaping, dangling, and cyclic links. Materialize only
declared links in private dependency and user prefixes after their targets
exist. Do not follow existing links in destination paths, and verify and
uninstall links using their recorded targets without modifying CAS content.
File-link chains cover zlib and libpng; ICU additionally needs directory
aliases and coordinated recipe validation. OpenSSL's build-only links
require a separate recipe output rule. The fixtures retain their workarounds
until those boundaries support stock output.

## Run

Install a native C/C++ toolchain, curl, CMake 3.24 or newer, and Ninja.
The native Git case also needs Git with SHA-256 repository support.
Install Meson for inih, Make and a POSIX shell for Unix builds, Perl for
OpenSSL, and bubblewrap on Linux for sandboxed recipe steps. On Windows, use an
x64 Visual Studio developer prompt with Strawberry Perl and NASM on PATH.
The Windows OpenSSL and ICU fixtures explicitly opt out of sandboxing for
those pinned sources. The suite requires network access to the pinned source
URLs; missing tools or downloads fail their tests rather than counting as passes.

```sh
cargo test -p dorn-cli --test compat -- --ignored --test-threads=2 --nocapture
cargo test -p dorn-cli --test e2e -- --ignored
cargo test -p dorn-cli --test phase3 -- --ignored
```

The existing ignored suites also passed on this Linux host. They cover a
synthetic package through the vcpkg filesystem adapter, real fmt through vcpkg
metadata migration into a local registry, and additional shared-library,
cross-build, and signed remote **binary cache** cases.
