# Package-manager comparison

The historical reports in [results/](results/) were produced under the project's former name, Boba.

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
bench/compare/run.py --suite resolve --repeat 5
bench/compare/run.py --suite build --repeat 5
```

On Windows, use `venv\Scripts\python.exe` to install packages,
`bootstrap-vcpkg.bat` to bootstrap, and `python bench/compare/run.py` to run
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

## Exact joint-optimizer experiment

```sh
cargo build --release --locked -p dorn-cli --example joint_bench
python3 bench/compare/joint.py --repeat 5
# Include the 250-, 1000-, and 4000-package graphs (eight versions each):
python3 bench/compare/joint.py --scaling --repeat 5
```

This reuses all six seeded graphs and the independent solution checker. A
deterministic stream per size assigns C or C++ to each package, compile costs
in [1, 100] to two options per version (default and tuned), and each of three
cached producer profiles independently with probability 1/8. These profiles
are exact, an alternate C++ standard, and an incompatible compiler version.
Bounded and lower-only graphs of the same size share the same assignments.
Both paths use the real ABI rules but omit dependency keys from synthetic cache
membership; this is not a measurement against a real artifact store.
The baseline compares newest-version and cache-preferred candidates with the real
`JointPlanner` with its usual unit compile cost and default options. Both
paths are scored against the synthetic estimates. Scaling runs write
`*-joint-scaling.{json,md}`; runs over the original sizes use
`*-joint-abi.{json,md}`.

Wall time is for a fresh process, including manifest/index reads,
solve/planning and lock serialization but excluding generation and validation.
An in-process timer separately measures the resolver (including index reads)
and baseline candidate planning, excluding setup and final serialization.
Every trial has a 60-second process timeout. The report counts timeouts
separately and shows timings, RSS and objective only for completed trials.
RSS uses the same platform-specific measurement as the comparative baseline.
The two small objectives are also checked by enumerating all 3^8 assignments.
The exact path is experimental and is not wired into `dorn lock`.

To verify the optima with independent integer CP-SAT,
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
and explicit version/variant variables; it does not import Dorn code or use the
ExactSolver scores as optimization inputs. Its 60-second deadline covers all
three objectives for each workload. A feasible but unproven result is reported
as a timeout, not an optimum.

The Linux scaling results include two experiments that are not part of the
resolver. For decomposition, treat packages as vertices and connect each
release to its required dependencies; traverse the same edges in reverse
from packages with a compatible cached variant to find which packages can
reach cache hits. All measured graphs have one weakly connected component.
The only package on the scaling graphs that cannot reach a cache hit is the
4000-package graph's terminal package. To test pinning it, regenerate the
Dorn manifest with that package's root range set to the single version from
the PubGrub + JointPlanner lock, and measure ExactSolver on that restricted
problem, scoring any locks against the original universe. This is a
restricted solve, not an equivalent reformulation: compile cost can differ
by version even when no version has a cache hit.

For the upper-bound experiment, run the full PubGrub + JointPlanner path
inside the measured exact process. Score its lock's versions under the
exact model, choosing the best variant per locked version. Add one MILP
constraint limiting the weighted exact objective to that score, then solve
normally. This tests an objective cutoff, not a solver-native warm start.

Run the large-neighborhood experiment with:

```sh
python3 bench/compare/joint.py --scaling --lns --repeat 5
```

LNS starts from the same PubGrub + JointPlanner version lock and default build
options. It visits seed-shuffled centers and frees up to 16 packages per round
by following dependency and dependent edges. It fixes both the versions and
build options outside the neighborhood. The exact subproblem keeps incoming
constraints from fixed dependents and rejects releases incompatible with
fixed dependencies without changing their version ranks. A strict
lexicographic improvement replaces the incumbent; a complete sweep without
improvement stops the search.

The search deadline is measured from the start of baseline solving, so
if obtaining the baseline itself exceeds a budget, LNS returns it without
searching. Search reserves 10% of the budget (at most 250 ms) for lock
materialization and serialization. An in-flight microlp round is discarded
at the deadline; the solver has no cancellation API, so one worker can remain until the
benchmark process exits. Wall deadlines can produce different objectives
between repeats. The report shows the lexicographic median objective,
while JSON records each sample and its signed component-wise gap to
ExactSolver where that solver finished.

This is a benchmark-only path for these single-target fixtures, with the
same mandatory package set in every solution; it is not a new production
CLI resolver or a proof of global optimality.

### Cost-guided LNS

Build the release example and run the serial comparison on an otherwise idle
Linux machine with GNU `time` and the pinned solver venv described below:

```sh
cargo build -p dorn-cli --release --locked --example joint_bench
"$HOME/dorn-solver-baselines-venv/bin/python" -B bench/compare/guided_lns.py
```

The example's `guided-lns` mode takes the newest-first Resolvo lock and
chooses the best ABI/cache variant for each release in that lock. It visits
centers in descending incumbent miss cost, with package-name ties. It frees
the center and its one-hop dependency and dependent neighbors across
releases, capped at 16 packages in deterministic name order, and does not
retry the same free set. Projection, acceptance, and deadline are shared with
the original LNS. The deadline includes obtaining the seed.

The runner uses five repeats on each 250-, 1000-, and 4000-package workload,
interleaving both LNS methods at each budget with Clingo and RC2. All trials
run in separate processes. Compare the `guided-lns` and `-serial` rows in the
dated solver-baselines report; the earlier rows were kept for comparison.
The experiment changes the seed and the neighborhood together and does not
isolate the effect of either.

## Independent exact-solver baselines

On Linux with GNU `time`, run `joint.py --scaling --lns --repeat 5` as above,
then pass the printed scratch directory and the resulting LNS JSON to:

```sh
venv="$HOME/dorn-solver-baselines-venv"
python3 -m venv "$venv"
"$venv/bin/python" -m pip install clingo==5.7.1 python-sat==1.8.dev24 \
    exact==2.2.1 z3-solver==4.15.4.0 ortools==9.12.4544
"$venv/bin/python" -B bench/compare/test_solver_baselines.py
"$venv/bin/python" -B bench/compare/solver_baselines.py /path/to/joint-scratch \
    --dorn /path/to/joint-lns.json --output /path/to/results-stem \
    --scratch "$HOME/dorn-solver-baseline-trials" --jobs 8
```

### Equal-budget solver gaps (Linux)

Build the release example and use the same solver venv:

```sh
cargo build -p dorn-cli --example joint_bench --release --locked
"$venv/bin/python" -B bench/compare/solver_gap.py "$HOME/gap-trials" "$HOME/gap-results"
```

The runner is serial and uses GNU time and Linux /proc. Run on an idle machine;
by default it takes three repeats at 1, 5, and 30 seconds. It writes JSON and
Markdown after each completed graph. Use a new scratch path for each run.
The harness exposes solver choices and budgets for comparison. The production
`dorn lock` and first-time `dorn install` select a strategy automatically;
the production optimization budget is fixed at five seconds.
See the [first gap report](results/2026-12-05-linux-x86_64-solver-gap.md)
and [raw trials](results/2026-12-05-linux-x86_64-solver-gap.json).
See the [hybrid/auto rerun](results/2026-12-05-linux-x86_64-solver-gap-rerun.md)
for the before/after comparison and held-out calibration.
Use repeatable `--cell GRAPH:SECONDS` and `--solver hybrid auto` to rerun
selected cells without rewriting the full baseline. Set `DORN_BENCH_PROFILE=1`
for the example's phase timings on stderr. The `features` mode prints model
features for use with `calibrate_auto.py` and the historical gap samples.

To reproduce the 4,000-package, 5 s follow-up, reuse the scratch directory
containing `hubs-4000`, `modular-4000` and `diamonds-4000` from
`solver_gap.py`:

```sh
for stage in bounds neighborhoods incremental; do
    "$venv/bin/python" -B bench/compare/solver_bounds.py \
        target/release/examples/joint_bench "$HOME/gap-trials" \
        "$HOME/gap-$stage" --stage "$stage"
done
```

For the LP-guided incumbent and disagreement-neighborhood experiment, use:

```sh
"$venv/bin/python" -B bench/compare/solver_gap.py \
    "$HOME/lp-gap-trials" "$HOME/lp-gap-results" \
    --exe target/release/examples/joint_bench --sizes 4000 \
    --solver lp core auto clingo rc2
```

`lp` includes model building, both LP solves, Resolvo seed repair, and any
neighborhoods in its process-wall budget. `miss-optimal` certifies only
compile-miss cost, not ABI relaxations or version distance. The certificate
uses integer arithmetic to verify a lower bound from approximate dual prices.

To repeat the setup and auto-policy comparison, use the same seven fixtures
and `--solver auto --sizes 4000 --repeat 3` (all three budgets are the default).
Set `DORN_BENCH_PROFILE=1` to capture phase timings in each trial's `errors`
file. To reproduce the calibration, pass the historical `*-solver-lp.json`
and `*-auto-features.json` in that order to `calibrate_portfolio.py`. The
script holds out the entire graph family when fitting the LP rule; no rerun
outcomes are needed.

For the fallback follow-up, use `--solver auto auto-guided --sizes 4000 --repeat 3`.
Both modes charge Resolvo seed validation to the process deadline and reuse
that fallback as the hybrid incumbent. `auto-guided` is a benchmark-only
control that keeps the pre-blocker neighborhood strategy with the same
fallback and exact estimator.

The [dense-conflicts follow-up](results/2026-12-05-linux-x86_64-solver-dense.md)
profiles auto at all three budgets on conflicts and at 5 s on the other
families. Use the `--cell` filter with `DORN_BENCH_PROFILE=1` and the same
fixtures for comparisons across builds.

The neighborhood runner compares blocker search (`hybrid`) to the old
cost-guided operator (`guided`) with the same seed selection and wall budget.
It does not reproduce the discarded adaptive prototype. The incremental runner pins selected direct
dependencies to the prior lock's versions, then compares a cold hybrid seed
to a PubGrub-revalidated prior lock using the same blocker search and budget.
The process deadline includes startup and I/O. Budgeted Rust optimizer trials
let an unfinished baseline finish and report its lock even if it exceeds the
optimization deadline, like the CLI. The worker skips optimization in that
case, and the harness keeps a separate watchdog for a stuck baseline.
The independent solvers still use a hard process deadline. Native solver
cancellation can reserve time inside the process deadline.

The [short-budget follow-up](results/2026-12-05-linux-x86_64-solver-short-budget.md)
uses `--solver auto --sizes 4000` with `--cell GRAPH:1 --cell GRAPH:5` for
each family (vcpkg and Spack use 1,000 packages), five repeats for hubs and
three for the others. Set `DORN_BENCH_PROFILE=1` for phase timings.
The [hybrid decomposition follow-up](results/2026-12-05-linux-x86_64-solver-hybrid-decomposition.md)
uses the same fixtures and repeat counts at 5 and 30 s.
The [exact refinement follow-up](results/2026-12-05-linux-x86_64-solver-exact-refinement.md)
uses five repeats on hubs and modular and three on the other families at 5
and 30 s. Auto can emit a blocker checkpoint before exact refinement. If
the watchdog interrupts the proof, the harness scores that checkpoint as
feasible, not optimal or a baseline fallback.

Use the vcpkg and Spack checkouts pinned in `versions.toml` (override their
parent with `--tools`). Prepare vcpkg's Git history before running: a shallow
checkout usually lacks historical version-tree objects. Extraction itself
does not fetch, invoke either tool, or evaluate recipe code. The report hashes
the read inputs, extracted releases/dependencies and projected fixtures.

Real-world fixtures are **projections**, not native solutions. The extractor
samples port/recipe names alphabetically at even intervals and caps each port
at eight release records. vcpkg uses version DB order and literal unconditional
non-host manifest dependencies. Spack reads class-body literal `version` and
`depends_on` calls, matching simple numeric ranges on the parent and child.
Both project releases onto ordinal Dorn versions and add a `port-` prefix to
package names (Dorn identifiers cannot start with a digit). Missing historical trees,
virtual or out-of-sample packages, conditional features/platforms, unsupported
selectors/ranges and cyclic edges are omitted; counts are in the report. All
projected packages are mandatory, and cache/ABI/cost data is synthetic. The
runner uses the production hybrid/auto search policy but does not use a real
toolchain or run the CLI's final real-cache plan comparison.

All adapters read only the serialized fixture, assert that all packages are
mandatory, and validate each returned incumbent against root and dependency
ranges. Variants do not constrain other packages: for each release, retaining
the cheapest ABI/cache/variant outcome is exactly equivalent to explicit
variant choice. Exact cache hits take precedence over the C-only alternate
C++ ABI hit; the incompatible compiler never hits. This is the synthetic
fixture model, not a replacement for Dorn's ABI implementation.

Clingo uses priority-level objectives and the same unsat-core optimization
strategy as pinned Spack (`usc,one`), not Spack's concretizer. Z3 uses three
lexicographic objectives. RC2 (Glucose 3), Exact (Boolean OPB), and CP-SAT
use integer big-M weights. For maximum possible version distance D over
all packages and package count N, one relaxation weighs D+1 and one unit
of compile cost weighs (N+1)(D+1). Exact reads the generated OPB through its
Python binding. The original three-pass CP-SAT verifier remains available
as a separate check; the timed CP-SAT baseline uses one weighted pass.

Each independent sample is a fresh process and has one 60 s wall budget,
including fixture reads and encoding. Encoding includes solver imports,
model creation and ASP grounding; interpreter startup and final process
teardown count only toward wall time. JSON reports each adapter's encoding
size units; these are front-end sizes, not comparable counts of internal
SAT clauses. First-solution timing starts after encoding and ends at the
first exposed incumbent; RC2 exposes no feasible model before proof. Bounds
are native lower bounds: weighted scalar, Clingo lexicographic tuple, or
Z3 compile cost only. RC2 reports its latest sampled core-derived lower
bound when externally killed. Gaps are signed component differences from
the best proven tuple, not subtractions of scalar weights; a favorable
lower-priority difference cannot offset a higher-priority loss.
The published independent trials used up to eight workers and overlapped
the build-suite refresh. Use `--jobs 1` on an otherwise idle host for
serial timing; don't attribute wall-time differences solely to solvers.
The watchdog requests termination at 60 s; recorded wall time includes
scheduling and teardown and may exceed that limit. Dorn rows reuse the
earlier serial LNS report; it did not isolate encoding or preserve
timed-out RSS.

**Primary concretizer competitor: Spack.** The joint runner uses the pinned
Spack checkout and the existing version/dependency projection with a Boolean
`tuned` variant. For each selected release and variant, an extra dependency
forces the matching cache marker. A metadata-only install DB registers the
marker for each exact hit or permitted ABI-relaxed hit; it registers nothing
for incompatible entries. The native solver reads that DB with
`concretizer:reuse:true`, no active environment or mirrors, and isolated
configuration, store and cache paths. No binary or source is built.

A Spack DAG hash identifies a specific compiler, variant and concrete
dependency DAG. Seeding one actual package spec per synthetic hit would pin
its dependencies, while the joint fixture permits hits independently of
dependency selections. The marker is a proxy that leaves those selections
free. It adds one node per selected dependency, so timing includes that
extra modeling work and reuse counts are **markers**, not package binaries.
Spack optimizes unit build counts alongside its own version, default-variant,
and other preferences. It does not express weighted compile-miss costs or
an exact-versus-relaxed penalty here. Both hit types look the same to Spack;
the final projected solution is validated, then scored using the shared
weights, ABI rules and version distance. Its result is not a proof of the
shared optimum.

On Linux with GNU `time` and `timeout`, with the pinned Spack in the tools
directory:

```sh
python3 -B bench/compare/spack_joint.py --output /path/to/spack-trials.json
python3 -B bench/compare/solver_baselines.py /path/to/solver-baselines.json \
    --add-spack /path/to/spack-trials.json --output /path/to/results-stem
```

Projection, compiler detection, and fake DB preparation are outside the
measured process. Native setup, loading, grounding, solving and spec
construction are reported separately for completed trials. The watchdog
stops the native process at 60 s; wall time includes startup and teardown.
Five trials run serially per workload through 1000 packages; each
4000-package workload stops at the first timeout or failure.

**CDCL resolution: Resolvo.** The `joint_bench` example reads the same
serialized version ranges and tries newest releases first. It keeps the
first feasible version lock, picks the cheapest local variant for each
release using the same ABI rules as ExactSolver, and submits the lock to
JointPlanner. The harness checks the lock and reports its shared objective
and gap; the result is not a joint optimum. Unlike this newest-first row,
the PubGrub baseline gives JointPlanner both newest and cache-preferred
locks and uses the default variant. Resolver solve time excludes lock
construction and planning for Resolvo; process wall time includes them.

```sh
cargo build --release --locked -p dorn-cli --example joint_bench
python3 -B bench/compare/joint.py --scaling --resolvo --repeat 5
python3 -B bench/compare/solver_baselines.py /path/to/solver-baselines.json \
    --add-resolvo /path/to/joint-resolvo-scaling.json --output /path/to/results-stem
```
