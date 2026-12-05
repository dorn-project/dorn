# Compatibility matrix

These are native source-build tests, not cross-compilation or package support
claims. Each row downloads a specific upstream archive and checks its SHA-256
before preparing a temporary Dorn registry. Dorn resolves, builds, and installs
from that local registry offline. A separately configured consumer builds
against the installed prefix and runs through CTest. The libpng and spdlog
cases also build real upstream projects against Dorn-installed dependencies
(zlib and fmt respectively), rather than listing those dependencies as direct
consumer roots.

Linux results are for Ubuntu 22.04.5 x86-64 (GCC 11.4, CMake 3.31.10, Meson
1.12.1, Ninja 1.13). The table reports only the configuration exercised, not
every build variant.

| Test | Library (upstream release) | Build system / configuration | Registry | Linux x86-64 | Windows x64 MSVC | macOS arm64 |
| --- | --- | --- | --- | --- | --- | --- |
| `zlib` | zlib 1.3.1 | CMake; consumer links static | Local Dorn v1 | Pass | Untested | Untested |
| `fmt` | fmt 11.2.0 | CMake; static | Local Dorn v1 | Pass | Untested | Untested |
| `spdlog` | spdlog 1.15.3 | CMake; static, external fmt | Local Dorn v1 | Pass | Untested | Untested |
| `nlohmann_json` | nlohmann/json 3.12.0 | CMake; header-only | Local Dorn v1 | Pass | Untested | Untested |
| `catch2` | Catch2 3.8.1 | CMake; static | Local Dorn v1 | Pass | Untested | Untested |
| `googletest` | GoogleTest 1.17.0 | CMake; static, no GoogleMock | Local Dorn v1 | Pass | Untested | Untested |
| `libpng` | libpng 1.6.47 | CMake; static, zlib dependency, alias-copy patch | Local Dorn v1 | Pass | Untested | Untested |
| `sqlite` | SQLite 3.49.1 | Declarative recipe; static amalgamation, loadable extensions disabled | Local Dorn v1 | Pass | Untested | Untested |
| `lua` | Lua 5.4.8 | Upstream Makefile (`posix`) via a recipe step; static | Local Dorn v1 | Pass | Not applicable (Unix recipe) | Untested |
| `pcre2` | PCRE2 10.45 | CMake; static, 8-bit API | Local Dorn v1 | Pass | Untested | Untested |
| `libuv` | libuv 1.51.0 | CMake; static | Local Dorn v1 | Pass | Untested | Untested |
| `yaml_cpp` | yaml-cpp 0.8.0 | CMake; static | Local Dorn v1 | Pass | Untested | Untested |
| `inih` | inih r58 | Meson; static C library only | Local Dorn v1 | Pass | Untested | Untested |
| `libogg` | libogg 1.3.5 | Autotools; static | Local Dorn v1 | Pass | Not applicable (Autotools backend) | Untested |

zlib 1.3.1's CMake project always generates both static and shared targets.
The fixture disables versioned SONAME symlinks, as in the existing zlib e2e
tests, and links the static archive. On Unix, the libpng fixture switches its
CMake alias helper from symlinks to copies; the package's compiled sources are
unchanged. Dorn currently rejects symlinks during artifact capture. SQLite and
Lua fixtures embed the test recipe after checking the upstream hash. In each
repacked fixture Dorn verifies the resulting archive's BLAKE3 checksum.

## Run

Install a native C/C++ toolchain, curl, CMake 3.24 or newer, and Ninja.
Install Meson for inih, Make and a POSIX shell for Lua and libogg, and bubblewrap
on Linux for Lua's sandboxed recipe step. The suite requires network access to
the pinned source URLs; missing tools or downloads fail their tests rather than
counting as passes.

```sh
cargo test -p dorn-cli --test compat -- --ignored --test-threads=2 --nocapture
cargo test -p dorn-cli --test e2e -- --ignored
cargo test -p dorn-cli --test phase3 -- --ignored
```

The existing ignored suites also passed on this Linux host. They cover a
synthetic package through the vcpkg filesystem adapter, real fmt through vcpkg
metadata migration into a local registry, and additional shared-library,
cross-build, and signed remote **binary cache** cases. They do not establish
real-library coverage through the sparse HTTPS index or native Git registry.
The latter needs the Git registry implementation on main. This matrix does
not yet cover a real MSBuild package or standalone upstream applications.
