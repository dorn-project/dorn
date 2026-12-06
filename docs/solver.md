# Solver Performance

## Optimization Problem

A feasible solution picks eligible package releases and compatible build or
reuse options for the entire dependency graph. In this normalized benchmark
the solver then minimizes three quantities in lexicographic order: modeled
compile-miss cost, ABI relaxations, and version distance. Improving a
lower-priority quantity cannot compensate for worsening a higher-priority one.

Dorn has one adaptive engine. It chooses how to search internally, preserves
valid locked selections, and can return a valid incumbent without claiming
optimality when its internal budget is exhausted. The production CLI exposes
neither a solver selector nor a budget control.

## Competitor Algorithms

The first three rows describe native package managers from the
[production CLI benchmark](benchmarks.md), not competitors running the
normalized joint objective. The last four describe the baselines below.

| Tool or Solver | Actual Algorithm | Optimization Objective | Optimality Guarantee | Source |
| --- | --- | --- | --- | --- |
| Conan 2.17.1 | Dependency-graph expansion with range matching; enumerates matching references newest-first within the search results and checks conflicts against selections already made. | Local version-range preference; no global joint objective in this path. | No global optimum claim; the tested version reports conflicts on some satisfiable bounded graphs. | [Graph builder](https://github.com/conan-io/conan/blob/2.17.1/conan/internal/graph/graph_builder.py), [range resolver](https://github.com/conan-io/conan/blob/2.17.1/conan/internal/graph/range_resolver.py) |
| vcpkg 2025.04.09 (tool `b8b513b`) | Versioned graph expansion with baseline and transitive minimum constraints; explicit overrides take precedence. | Select the lowest version satisfying supported constraints, absent an override. | Documented lowest-version policy for its versioning model, not a proof for a general bounded or joint objective. | [Versioning rules](https://learn.microsoft.com/en-us/vcpkg/users/versioning), [versioned graph implementation](https://github.com/microsoft/vcpkg-tool/blob/b8b513ba8778c918cff49c3e837aae5999d5d2aa/src/vcpkg/dependencies.cpp) |
| Spack 0.23.1 (Clingo 5.7.1 in benchmark environment) | Grounds package/configuration facts and concretization rules as answer set programming (ASP), then solves with Clingo. | Prioritized concretization penalties, including criteria for reuse and builds; not the normalized Dorn objective. | Optimum for the encoded ASP priorities when optimization completes; not a proof for another cost model. | [Spack concretizer](https://github.com/spack/spack/blob/v0.23.1/lib/spack/spack/solver/asp.py), [solver rules](https://github.com/spack/spack/blob/v0.23.1/lib/spack/spack/solver/concretize.lp) |
| PubGrub 0.3.0 | Conflict-driven incompatibility learning, propagation, and non-chronological backtracking. | Version feasibility with provider ordering; the harness scores newest and cache-preferred candidates afterward. | Feasibility or incompatibility, not a proof of the minimum joint cost. | [Algorithm](https://github.com/dart-lang/pub/blob/master/doc/solver.md), [tested Rust crate](https://docs.rs/pubgrub/0.3.0/pubgrub/) |
| Resolvo 0.12.2 | Dependency SAT using conflict-driven clause learning, with data structures influenced by libsolv. | In this harness, newest-first feasibility, then score the selected versions with their build choices. | Feasibility, not a proof of the minimum joint cost in this harness. | [Tested crate documentation](https://docs.rs/resolvo/0.12.2/resolvo/) |
| Clingo 5.7.1 | Grounds answer set programs and searches stable models; the harness selects its unsatisfiable-core optimization strategy (`usc,one`). | Minimize the full lexicographic joint objective. | Optimal conditional on completed optimization; a timed-out incumbent is not a proof. | [Clingo source and README](https://github.com/potassco/clingo/tree/v5.7.1), [ASP guide](https://potassco.org/guide/), [encoding](../bench/solver/exact_adapters.py) |
| RC2 (PySAT 1.8.dev24, Glucose3) | Core-guided weighted partial MaxSAT with relaxable cardinality constraints. | Minimize the exact weighted encoding of the three lexicographic costs. | Optimal if the MaxSAT search completes with an optimum; a timeout does not establish one. | [RC2 docs and papers](https://pysathq.github.io/docs/html/api/examples/rc2.html), [encoding](../bench/solver/exact_adapters.py) |

## Solution Quality

![Share of trials matching each graph's independently established optimal objective](../bench/charts/optimal-rate.svg)

![First-priority compile-miss cost above optimum for each 4,000-package graph](../bench/charts/optimality-gap.svg)

An optimal trial matches the full three-part reference vector, whether or not
the solver proved it. The gap chart shows only the first objective; a zero
gap there need not imply a match in the other two.

| Solver | Full optimum matched | 4,000-package compile-miss gaps: chain / diamonds / hubs / modular / conflicts |
| --- | ---: | --- |
| Dorn | 51/51 | 0 / 0 / 0 / 0 / 0 |
| PubGrub | 0/51 | 137,795 / 139,982 / 131,571 / 135,367 / 74,450 |
| Resolvo | 9/51 | 86,902 / 88,248 / 91,530 / 79,982 / 0 |
| Clingo | 33/51 | Timeout on all five |
| RC2 | 30/51 | Timeout on all five |

Dorn matched the reference in all 51 five-second trials; Resolvo found nine
full optima without proving them.

## Optimality Proof Rate

![Share of trials with a completed proof of optimality](../bench/charts/proof-rate.svg)

| Solver | Proved | Feasible without proof | Timed out |
| --- | ---: | ---: | ---: |
| Dorn | 51 | 0 | 0 |
| PubGrub | Not applicable | 51 | 0 |
| Resolvo | Not applicable | 51 | 0 |
| Clingo | 33 | 0 | 18 |
| RC2 | 30 | 0 | 21 |

Only Dorn proved the optimum in every five-second trial. The version-selection
baselines are not joint proof engines.

## Time to Optimal Solution

![Median end-to-end wall time for trials with a completed proof](../bench/charts/time-to-proof.svg)

| Solver | Median wall s, proved trials only | Trials included |
| --- | ---: | ---: |
| Dorn | 0.252 | 51 |
| PubGrub | No optimality proof (feasibility solver) | Not applicable |
| Resolvo | No optimality proof (feasibility solver) | Not applicable |
| Clingo | 1.219 | 33 |
| RC2 | 0.925 | 30 |

Wall time through process exit is an upper bound on time to the proof, not a
proof timestamp. The medians cover different successful subsets and are not
a matched speed ratio.

## Memory Consumption

![Median process peak RSS across five-second trials, including timeouts](../bench/charts/solver-memory.svg)

| Solver | Median peak RSS (MiB) |
| --- | ---: |
| Dorn | 41.02 |
| PubGrub | 32.67 |
| Resolvo | 30.15 |
| Clingo | 151.04 |
| RC2 | 68.00 |

Dorn used more median memory than the feasibility baselines and less than
the other two proof engines in this matrix.

## Scalability

![Dorn median wall time across synthetic graphs of 250, 1,000 and 4,000 packages](../bench/charts/scalability.svg)

| Packages | Dorn median wall s | Proven trials |
| ---: | ---: | ---: |
| 250 | 0.105 | 15/15 |
| 1,000 | 0.542 | 15/15 |
| 4,000 | 3.213 | 15/15 |

Dorn proved all five synthetic graph families at each size in the five-second
budget. The separately extracted 1,000-package graphs are not in this scaling
curve.

## Methodology

The [final solver matrix](../bench/results/solver/2026-12-05-linux-x86_64-solver-final.md)
and [raw trials](../bench/results/solver/2026-12-05-linux-x86_64-solver-final.json)
record three trials per fixture at 1, 5, and 30 seconds on Linux x86-64. The
figures here show the five-second slice: 15 synthetic graphs and two
1,000-package extracts from vcpkg and Spack. Compile costs and cache states are
modeled. Independent Clingo or RC2 proofs establish the reference vectors; the
modular 4,000-package instance needed a separate longer-budget proof.

The harness measures startup, fixture loading, setup, solve, and teardown.
The watchdog requests termination at its deadline; actual wall time can
exceed it. The production strategy is measured through the harness; it has
the same fixed five-second optimization budget in the CLI. Archived labels
refer to the project's former name. Historical internal search variants are
preserved in the raw archive, not treated as separate products here.

## Reproduction Instructions

Install the pinned Python solvers and comparator checkouts described in
[bench/README.md](../bench/README.md#reproduce). From the repository root:

```sh
cargo build --release --locked -p dorn-cli --example joint_bench
python -B -m bench.solver.solver_gap "$HOME/dorn-gap-trials" "$HOME/dorn-gap-results" \
  --sizes 250 1000 4000 --real-limit 1000 --repeat 3 \
  --solver auto pubgrub resolvo clingo rc2
```

Use a fresh scratch directory; the solver selector above is for the benchmark
runner only. The [solver recipes](../bench/solver/README.md) include exact
independent checks and longer-budget follow-ups. Regenerate the charts with
`python3 -B bench/charts/generate.py` from the committed raw results.
