# Benchmarks

Published performance results are **Linux x86-64 only**. Historical reports
were produced under the project's former name, Boba. Commands below run from
the repository root and reproduce the workloads with the current code; use the
revisions and tool versions recorded in each report for historical timings.

For the public figures and methodology, see [Package Manager Performance](../docs/benchmarks.md)
and [Solver Performance](../docs/solver.md). Regenerate the checked-in SVG charts
with `python3 -B bench/charts/generate.py`. Check that regeneration is
byte-identical with `python3 -B -m unittest discover -s bench/charts`.

## Suites and methodology

| Suite | What it measures |
| --- | --- |
| [Package-manager comparison](compare/README.md) | Dorn, Conan, vcpkg, and Spack on seeded lower-only and bounded dependency graphs, and on cold builds, cache reuse, and deployment of real libraries. Reports timings, resource use, and correctness; engine phases are not always directly comparable. |
| [Solver research](solver/README.md) | Equal-budget version and build-variant selection on chain, diamonds, hubs, modular, and conflicts graphs at 250, 1,000, and 4,000 packages, plus 1,000-package projections from pinned vcpkg and Spack inputs. |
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
and documents a separate long-budget Clingo run for modular-4000. The smaller
joint experiments also have an independent CP-SAT verifier. See the
[solver recipes](solver/README.md) for the verifier and historical follow-ups.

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
    python-sat==1.8.dev24 exact==2.2.1 z3-solver==4.15.4.0 ortools==9.12.4544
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
belongs only to the Python research runner. Production `dorn lock` selects its
strategy automatically and does not take solver-selection or budget flags.

## Results

| Report | Raw results |
| --- | --- |
| [Package-manager comparison](results/compare/2026-12-05-linux-x86_64.md) | [JSON](results/compare/2026-12-05-linux-x86_64.json) |
| [Final equal-budget solver comparison](results/solver/2026-12-05-linux-x86_64-solver-final.md) | [JSON](results/solver/2026-12-05-linux-x86_64-solver-final.json) |
| [Joint optimizer](results/solver/2026-12-05-linux-x86_64-joint.md) | [JSON](results/solver/2026-12-05-linux-x86_64-joint.json) |
| [Joint ABI](results/solver/2026-12-05-linux-x86_64-joint-abi.md) | [JSON](results/solver/2026-12-05-linux-x86_64-joint-abi.json) |
| [Joint scaling](results/solver/2026-12-05-linux-x86_64-joint-scaling.md) | [JSON](results/solver/2026-12-05-linux-x86_64-joint-scaling.json), [upper bound](results/solver/2026-12-05-linux-x86_64-joint-scaling-upper-bound.json) |
| [Joint large-neighborhood search](results/solver/2026-12-05-linux-x86_64-joint-lns.md) | [JSON](results/solver/2026-12-05-linux-x86_64-joint-lns.json) |

[Intermediate research runs](results/solver/research/) preserve independent
baselines, gap and bounds samples, feature snapshots, and follow-ups on
neighborhoods, refinement, path DP, LP, fallback, and routing.

## Historical hot-path measurements

- [CAS deduplication, digest buffer and install directory caching](https://github.com/dorn-project/dorn/pull/33),
  Criterion (50 samples): 1 MiB CAS insertion 740.8 → 593.3 µs; 4 KiB and 1 MiB
  deduplication 25.81 → 3.73 and 766.4 → 235.6 µs; 1 MiB verification
  467.7 → 382.3 µs; materializing 50 files 3.04 → 2.37 ms; verifying them
  1.09 ms → 871.4 µs.
- [Parallel recipe compilation and independent build waves](https://github.com/dorn-project/dorn/pull/37):
  cold zlib/fmt/LZ4 build 9.279 → 3.594–4.168 s.
- [Dynamic wave-worker scheduling](https://github.com/dorn-project/dorn/pull/66):
  20-package cold build 78.399 → 54.740 s.
- [Batched Git registry reads and per-wave shard prefetch](https://github.com/dorn-project/dorn/pull/72),
  measured on the same unsigned snapshots in [PR #77](https://github.com/dorn-project/dorn/pull/77):
  20-root cold clone 0.597 → 0.134 s; incremental sync 0.229 → 0.078 s;
  offline lock 0.138 → 0.034 s; 1-root cold clone 0.163 → 0.114 s.
