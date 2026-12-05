# Package-manager comparison

Build the Boba revision in [versions.toml](versions.toml) with
`cargo build --release --locked -p boba-cli`. The runner uses that workspace's
`target/release/boba` by default. Put comparator checkouts outside the workspace.
For example, on Linux/macOS (exact pins are in `versions.toml`):

```sh
tools="$HOME/boba-compare-tools"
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
bench/compare/run.py --suite resolve --repeat 5
bench/compare/run.py --suite build --repeat 5
```

On Windows, use `venv\Scripts\python.exe` to install packages,
`bootstrap-vcpkg.bat` to bootstrap, and `python bench/compare/run.py` to run
from a developer shell. Use a working CMake installation and native C/C++
compiler; on Unix also provide Git, a shell, and Make. Spack requires a supported
host and working Clingo. The runner skips missing executables; `--tools` selects
which to use, `--tools-dir` relocates the directory above, and
`BOBA_COMPARE_<TOOL>` overrides an executable. The JSON records expected pins
and detected versions/checkout revisions; check these match before comparing runs.
Run the two suites sequentially: they merge their sections into a common dated
report. Raw commands' output, models, and normalized synthetic solutions are
kept under `--scratch` (defaults to `~/boba-compare-runs`), not in the report.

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
Boba's lock is deleted between runs; the other tools can retain metadata but
are asked to resolve, not to consume a lock. Wall time includes CLI startup
and output, not just solver time. Linux peak RSS is GNU `time -v` maximum RSS
(not the sum for concurrent child processes); macOS uses BSD `time -l` if present.
Windows RSS is unreported.

## Builds

Each repetition starts in a new workspace/cache. The three requested library
versions are the same; each tool uses its own recipes and source archives.
Boba stages SHA-256-verified sources before the measurements and packages its
declarative zlib and LZ4 overlays into the source tarballs. Comparator cold
times can include source downloads; vcpkg can download build tools, and Spack
can concretize and build compiler/runtime or build-tool dependencies. Spack
detects system build tools before timing; Conan profiles/exports and Boba
locking are also excluded. Boba's executor uses available CPU affinity and has
no jobs flag; `--jobs` controls native comparator build parallelism.

Warm timing measures Boba's artifact-cache hits and Conan's local no-build
install; vcpkg and Spack restore from binary caches into fresh stores.
The setup to populate the Spack mirror from cold artifacts is not timed.
Install/deploy measures Boba installation, Conan full deployment (including
its graph/install overhead), or a Spack view. vcpkg populates its prefix
during the binary restore, so there is no separate install time for it.
The consumer is configured, built, and run against deployed prefixes in
every sample. Its separate timing covers CMake configure and compile only.

Storage is logical regular-file bytes, with hard links deduplicated within
each reported directory. The JSON breaks out cache/work/store directories;
the prefix reports visible payload bytes (including targets of file symlinks
in the Spack view). Tool checkouts, the shared input archives used to prepare
Boba registries, raw trace logs, and consumer build files are not counted.
These figures compare each tool's workflow, not identical build phases or
filesystem allocation. This baseline was measured on Linux; other hosts
have not been validated.

## Exact joint-optimizer experiment

```sh
cargo build --release --locked -p boba-cli --example joint_bench
python3 bench/compare/joint.py --repeat 5
```

This reuses all six seeded graphs and the independent solution checker. A
deterministic stream per size assigns C or C++ to each package, compile costs
in [1, 100] to two options per version (default and tuned), and each of three
cached producer profiles independently with probability 1/8. These profiles
are exact, an alternate C++ standard, and an incompatible compiler version.
Bounded and lower-only graphs of the same size share the same assignments.
Both paths use the real ABI rules but omit dependency keys from synthetic cache
membership; this is not a measurement against a real artifact store.
The baseline uses the two `--prefer-cached` candidate policies and the real
`JointPlanner` with its usual unit compile cost and default options. Both
paths are scored against the synthetic estimates. New runs write
`*-joint-abi.{json,md}`, leaving the earlier version-only measurements intact.

Wall time is for a fresh process, including manifest/index reads,
solve/planning and lock serialization but excluding generation and validation.
An in-process timer separately measures the resolver (including index reads)
and baseline candidate planning, excluding setup and final serialization.
One untimed process warms filesystem metadata before each series. RSS uses
the same platform-specific measurement as the comparative baseline.
The two small objectives are also checked by enumerating all 3^8 assignments.
The exact path is experimental and is not wired into `boba lock`.

To verify the optima of all six workloads with independent integer CP-SAT,
install the pinned solver in a disposable venv outside the repository and pass
the scratch directory printed by `joint.py` and the JSON report from that run:

```sh
python3 -m venv /path/outside/repo/exact-verify-venv
/path/outside/repo/exact-verify-venv/bin/python -m pip install ortools==9.12.4544
/path/outside/repo/exact-verify-venv/bin/python bench/compare/verify_exact.py \
    /path/to/joint-scratch /path/to/joint-report.json
```

The verifier reads only `universe.json` and `costs.json` for each workload. It
requires CP-SAT to prove minimum miss cost, then minimum ABI relaxations, then
minimum version distance, fixing each proven value before optimizing the next
objective. It uses the expected compatibility of the three synthetic profiles
and explicit version/variant variables; it does not import Boba code or use the
ExactSolver scores as optimization inputs.
