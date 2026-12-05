# Package-manager comparison

See the [benchmark hub](../README.md) for methodology and archived results.

Build Dorn from this checkout with
`cargo build --release --locked -p dorn-cli`. The runner uses that workspace's
`target/release/dorn` by default. Put comparator checkouts outside the workspace.
For example, on Linux/macOS (exact pins are in `versions.toml`):

```sh
tools="$HOME/dorn-compare-tools"
mkdir -p "$tools"
python3 -m venv "$tools/venv"
"$tools/venv/bin/python" -m pip install conan==2.17.1 blake3==1.0.8 clingo==5.7.1
git clone --branch 2025.04.09 --single-branch https://github.com/microsoft/vcpkg "$tools/vcpkg"
git -C "$tools/vcpkg" switch --detach ce613c41372b23b1f51333815feb3edd87ef8a8b
"$tools/vcpkg/bootstrap-vcpkg.sh" -disableMetrics
git clone --branch v0.23.1 --single-branch https://github.com/spack/spack "$tools/spack"
git -C "$tools/spack" switch --detach 2bfcc69fa870d3c6919be87593f22647981b648a
git clone https://github.com/conan-io/conan-center-index "$tools/cci"
git -C "$tools/cci" switch --detach 81d301e3de9cc7c1aa8cf78245db291c99f5d7d9
export PATH="$tools/venv/bin:$PATH"
export PYTHONDONTWRITEBYTECODE=1
python -B -m bench.compare.run --suite resolve --repeat 5
python -B -m bench.compare.run --suite build --repeat 5
```

On Windows, use `venv\Scripts\python.exe` to install packages,
`bootstrap-vcpkg.bat` to bootstrap, and `python -B -m bench.compare.run` to run
from a developer shell. Use a working CMake installation and native C/C++
compiler; on Unix also provide Git, a shell, and Make. Spack requires a supported
host and working Clingo. The runner skips missing executables; `--tools` selects
which to use, `--tools-dir` relocates the directory above, and
`DORN_COMPARE_<TOOL>` overrides an executable. The JSON records expected pins
and detected versions/checkout revisions; check these match before comparing runs.
Run the two suites sequentially: they merge their sections into a common dated
report. Raw commands' output, models, and normalized synthetic solutions are
kept under `--scratch` (defaults to `~/dorn-compare-runs`), not in the report.

## Resolution

The seeded graph is 8 × 3, 24 × 5, or 64 × 8 (packages × versions). Every
version has forward range edges with chain and diamond joins; the bounded
workload introduces a conflicting choice at the newest root version but is
still satisfiable. Identical models are projected to local-only registries.
vcpkg cannot express upper bounds and does not run those cases. A Conan
version-conflict error on a bounded graph is a rejection, not evidence that
the graph is unsatisfiable: the harness independently validates an all-oldest
assignment in that case. Spack's extra non-workload compiler/runtime nodes
appear in `implicit_packages` and do not contribute to quality scores.
Versions are scored by ordinal position from newest, not by numeric difference.

The measured command starts a new process each time. Generation, local recipe
export, compiler discovery, and one unmeasured initialization run are excluded.
Dorn's lock is deleted between runs; the other tools can retain metadata but
are asked to resolve, not to consume a lock. Wall time includes CLI startup
and output, not just solver time. It uses a monotonic clock around process
launch and a blocking wait; a separate timer handles the process-tree timeout.
Linux peak RSS is GNU `time -v` maximum RSS
(not the sum for concurrent child processes); macOS uses BSD `time -l` if present.
Windows RSS is unreported.

## Builds

Each repetition starts in a new workspace/cache. The three requested library
versions are the same; each tool uses its own recipes and source archives.
Dorn stages SHA-256-verified sources before the measurements and packages its
declarative zlib and LZ4 overlays into the source tarballs. Comparator cold
times can include source downloads; vcpkg can download build tools, and Spack
can concretize and build compiler/runtime or build-tool dependencies. Spack
detects system build tools before timing; Conan profiles/exports and Dorn
locking are also excluded. Dorn's executor uses available CPU affinity and has
no jobs flag; `--jobs` controls native comparator build parallelism.

Warm timing measures Dorn's artifact-cache hits and Conan's local no-build
install; vcpkg and Spack restore from binary caches into fresh stores.
The setup to populate the Spack mirror from cold artifacts is not timed.
Install/deploy measures Dorn installation, Conan full deployment (including
its graph/install overhead), or a Spack view. vcpkg populates its prefix
during the binary restore, so there is no separate install time for it.
The consumer is configured, built, and run against deployed prefixes in
every sample. Its separate timing covers CMake configure and compile only.

Storage is logical regular-file bytes, with hard links deduplicated within
each reported directory. The JSON breaks out cache/work/store directories;
the prefix reports visible payload bytes (including targets of file symlinks
in the Spack view). Tool checkouts, the shared input archives used to prepare
Dorn registries, raw trace logs, and consumer build files are not counted.
These figures compare each tool's workflow, not identical build phases or
filesystem allocation. This baseline was measured on Linux; other hosts
have not been validated.
