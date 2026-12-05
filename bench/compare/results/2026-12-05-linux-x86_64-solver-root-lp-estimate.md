# Auto exact estimate: root-LP size proxy

Baseline: `14c776d`. The 4,000-package hubs fixture now proves its full
lexicographic optimum at 5 s in all five repeats. Clingo independently
proved `(1863, 234, 9320)` (2.764 s solve time, excluding encoding).
The default solver is still PubGrub.

## Diagnosis and routing

The old raw-density model estimated hubs at 22.067 s. The branching-aware
baseline actually reported **9.491 s**: 1.167 s setup and 8.324 s for one
32,000-release component with 57,522 binding edges and 64,000 build
variants. At 5 s the exact allowance is 3.000 s, so auto routed to blocker
search. At 30 s it chose prepared exact: median baseline 0.564 s,
feature preparation 0.672 s, prepared solve 2.053 s, and total 3.499 s.
An earlier direct-exact control took about 2.8 s excluding fallback.

Replacing the hub model's binary variables with continuous variables
produced the same weighted objective, 208722179417, with no fractional
variables at tolerance 1e-8. The LP took 1.320 s and the MILP took
1.387 s, both excluding construction. This points to the root LP rather
than costly integer branching, but does not show that LP time is linear
in row count. The solver groups dependency rows by eligible release set,
so the edge count is a proxy, not a count of emitted constraints.

The retained estimate keeps the setup and path-DP terms and caps the
branching-aware solve term at 14 microseconds per live release variable
plus reduced dependency edge. Hubs now estimates 2.884 s. Neither initial
routing nor refinement uses observed elapsed times to size the allowance.
Refinement already uses the remaining-component estimate and an incumbent
cutoff after neighborhood exhaustion. It did not enter that tier at 5 s
in the baseline: blocker consumed 2,225,392 of 2,225,600 static units.
Earlier 30 s cutoff controls proved the same objective with and without
the row, without establishing an end-to-end speedup; no new refinement
trigger was added.

## Held-out routing

The fit used comparable recorded complete-proof cell medians from the
gap, setup, fallback, dense, decomposition and refinement reports and
the current baseline, across seven families and eleven sizes/fixtures.
For the 4,000-package path, use path-DP timings rather than historical
MILP timings; older hub exact timings that exclude fallback were adjusted
by the measured baseline median. Hold out all fixtures of each family.
Fit by routing error first, squared log-time error second. Compare the
deterministic 60% admission test at 1, 5 and 30 s with whether the proof
fits the corresponding full budget. Both the fastest and median
complete-proof cell labels give these scores:

| Estimate | Routing errors / 33 |
|---|---:|
| Shipped branching-aware estimator | 1 |
| Branching-aware coefficient/exponent refit | 3 |
| Linear reduced-model size only (plus setup) | 1 |
| Branching-aware work capped by linear reduced-model size | **0** |

The cap predicted 2.025 s with hubs held out and 2.884 s after fitting
all families. This is empirical routing validation, not a run-time bound
for new graphs.

## Rerun

Linux x86-64, release builds pinned to the same core, with five repeats
for hubs and three for each other fixture per budget/build. The
[raw trials](2026-12-05-linux-x86_64-solver-root-lp-estimate.json) also
include two extra repeats per budget for the chain baseline and modular
candidate; the table uses the first three in those cells. All 100
recorded trials returned locks, with matching fixture hashes and
byte-identical output within each build/cell; no baseline fallbacks or
no-lock timeouts. The candidate regressed no full objective. All cells
without a quality gain stayed within 10% on both median wall time and
peak RSS. At 5 s, hubs traded 0.91 s and about 95 MiB for proof.

| Fixture | Budget, s | Compile-miss gap before → after | Median wall, s | Median peak RSS, MiB |
|---|---:|---:|---:|---:|
| Chain 4,000 | 5 | 0 → 0 | 1.152 → 1.142 | 143.8 → 143.9 |
| | 30 | 0 → 0 | 1.166 → 1.144 | 143.8 → 143.7 |
| Conflicts 4,000 | 5 | 0 → 0 | 3.878 → 3.805 | 386.2 → 386.0 |
| | 30 | 0 → 0 | 3.818 → 3.985 | 386.0 → 386.2 |
| Diamonds 4,000 | 5 | 0 → 0 | 1.166 → 1.240 | 120.0 → 119.7 |
| | 30 | 0 → 0 | 1.158 → 1.217 | 119.9 → 120.0 |
| Hubs 4,000 | 5 | **1,739 → 0** | 2.469 → 3.380 | 173.4 → 268.8 |
| | 30 | 0 → 0 | 3.499 → 3.366 | 268.8 → 268.3 |
| Modular 4,000 | 5 | 0 → 0 | 3.330 → 3.222 | 169.3 → 169.2 |
| | 30 | 0 → 0 | 3.358 → 3.266 | 169.9 → 169.3 |
| Spack 1,000 | 5 | 0 → 0 | 0.149 → 0.148 | 25.0 → 25.1 |
| | 30 | 0 → 0 | 0.149 → 0.144 | 25.1 → 25.1 |
| vcpkg 1,000 | 5 | 0 → 0 | 0.219 → 0.213 | 34.1 → 34.1 |
| | 30 | 0 → 0 | 0.220 → 0.214 | 34.4 → 34.1 |

Native Windows and macOS were not tested.
