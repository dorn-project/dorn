# Benchmarks

Published performance results are **Linux x86-64 only**. Commands run from
the repository root.

For the public figures and methodology, see [Package Manager Performance](../docs/performance/benchmarks.md)
and [Solver Performance](../docs/performance/solver.md). Regenerate the checked-in SVG charts
with `python3 -B bench/charts/generate.py`. Check that regeneration is
byte-identical with `python3 -B -m unittest discover -s bench/charts`.

## Suites and methodology

| Suite | What it measures |
| --- | --- |
| [Package-manager comparison](compare/README.md) | Dorn, Conan, vcpkg, and Spack on seeded lower-only and bounded dependency graphs, and on cold builds, cache reuse, and deployment of real libraries. Reports timings, resource use, and correctness; engine phases are not always directly comparable. |
| [Solver comparison](solver/README.md) | Equal-budget version and build-variant selection on chain, diamonds, hubs, modular, and conflicts graphs at 250, 1,000, and 4,000 packages, plus 1,000-package projections from pinned vcpkg and Spack inputs. |
| Rust microbenchmarks | Criterion measures CAS insertion and build-graph ordering: `cargo bench --workspace --locked`. |

The final solver matrix uses seed 20261204 and three serial repeats per cell
at 1, 5, and 30 seconds. Compare the lexicographic objective (compile-miss
cost, ABI relaxations, version distance), not wall time alone. The runner
validates solutions and records fixture hashes, wall time, peak RSS, and
fallbacks or timeouts. The objective uses synthetic costs and cache metadata;
the extracted graphs are not runs of the native vcpkg or Spack CLI.

Independent Clingo and RC2 encodings verify optima for the same serialized
fixtures. Only a completed proof establishes an optimum; a timed-out incumbent
is best-known, not proven. The final report identifies the proof for each graph
and documents a separate long-budget Clingo run for modular-4000.

## Reproduce

Set up the pinned comparator checkouts, Python environment, and C/C++ tools
using the [comparison setup](compare/README.md), then run:

```sh
cargo build --release --locked -p dorn-cli
python -B -m bench.compare.run --suite resolve --repeat 5
python -B -m bench.compare.run --suite build --repeat 5
```

For the solver matrix, use GNU time on an idle Linux x86-64 host. The two
extracted graphs require the same pinned vcpkg and Spack checkouts.

```sh
venv="$HOME/dorn-solver-baselines-venv"
python3 -m venv "$venv"
"$venv/bin/python" -m pip install blake3==1.0.8 clingo==5.7.1 \
    python-sat==1.8.dev24
cargo build --release --locked -p dorn-cli --example joint_bench
"$venv/bin/python" -B -m unittest discover -s bench/solver -p 'test_*.py'
"$venv/bin/python" -B -m bench.solver.solver_gap \
    "$HOME/dorn-gap-trials" "$HOME/dorn-gap-results" \
    --sizes 250 1000 4000 --real-limit 1000 --repeat 3 \
    --solver pubgrub resolvo exact hybrid auto clingo rc2
"$venv/bin/python" -B -m bench.solver.solver_baselines \
    "$HOME/dorn-gap-trials/modular-4000" --worker clingo --timeout 600
```

Use a new scratch directory for every matrix run. The `--solver` option above
belongs only to the Python benchmark runner. Production `dorn lock` selects its
strategy automatically and does not take solver-selection or budget flags.

## Results

| Report | Raw results |
| --- | --- |
| [Package-manager comparison](results/compare/2026-12-05-linux-x86_64.md) | [JSON](results/compare/2026-12-05-linux-x86_64.json) |
| [Final equal-budget solver comparison](results/solver/2026-12-05-linux-x86_64-solver-final.md) | [JSON](results/solver/2026-12-05-linux-x86_64-solver-final.json) |
