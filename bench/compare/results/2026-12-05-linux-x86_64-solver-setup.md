# Auto setup and portfolio follow-up

See the [validated fallback follow-up](2026-12-05-linux-x86_64-solver-fallback.md)
for the subsequent rerun and same-fallback routing control.

The comparison uses the same seven Linux x86-64 fixtures and cost models as
the [LP follow-up](2026-12-05-linux-x86_64-solver-lp.md). The end-to-end
benchmark deadline includes fallback preparation. Production measures the
optimizer's safety budget separately, after the fallback lock is ready.

## Setup attribution

Auto now hands its reduced candidate graph, component partition and catalog
to exact solving and lock assembly. This removes a second registry traversal,
domain reduction and component partition. It does not change selection,
validation or the eager fallback guarantee. The feature-only pass still
needs to traverse and reduce the graph; the win is avoiding that work twice.

In an interleaved before/after probe (three serial attempts per configuration),
median wall time improved from 2.59 to 2.10 s on diamonds at 5 s, 13.47 to
9.94 s on conflicts at 30 s, and 5.80 to 4.89 s on modular at 30 s.
Chain at 30 s was noisy: the probe timed out once after the change, but the
full rerun proved the same objective on all three attempts. A hash-set
experiment reduced the conflict feature pass from 2.960 to 2.899 s but
increased hubs from 0.859 to 0.925 s; it was not retained.

| Phase median (s) | Hubs / 5 s | Conflicts / 30 s |
|---|---:|---:|
| Project inputs | 0.046 | — |
| PubGrub baseline | 1.714 | 4.366 |
| Candidate graph | 0.404 | 1.311 |
| Required-domain reduction | 0.176 | 1.440 |
| Feature summary | 0.187 | 0.203 |
| Resolvo seed (encoding / solve) | 0.748 (0.536 / 0.064) | — |
| Neighborhood setup | 0.514 | — |
| Neighborhood solves | 0.742 (partial) | — |
| Prepared exact solve and lock assembly | — | 2.195 |

Hubs timings are from the rerun; conflicts timings are from the paired probe.
Hubs reached blocker neighborhood search in all three 5 s trials, but hit
the safety deadline and returned the PubGrub lock. Dense conflicts at 5 s
also fell back: removing the second model build cannot help when there is
not enough time to finish the first. No fallback concurrency was retained,
and Resolvo and LP still build their own representations.

## Held-out portfolio

The existing exact estimator fixes the exact branch. Otherwise the candidates
are blocker hybrid and LP. The grid uses minimum process budgets of 1, 5 or
30 seconds and minimum edge/candidate density of 0, 0.5, 1 or 1.5, plus a
disabled LP rule. Each fold excludes the entire test family. The fit rejects
rules with more training fallbacks, timeouts or errors; then it minimizes
the number of worse median lexicographic objectives, maximizes improvements,
and prefers no change on ties. The input is the historical LP results and
reduced feature snapshot, not this rerun.

| Held-out objective comparison | Exact/blocker | Exact/blocker/LP rule |
|---|---:|---:|
| Worse than the best available portfolio alternative | 1/21 | 1/21 |
| Quality improvements relative to exact/blocker | — | 0/21 |
| Fallback/timeout/error delta relative to exact/blocker | — | 0 |

The only historical cell where LP beats the exact/blocker policy is hubs at
30 s. Leaving hubs out removes the evidence to select LP there. No fitted
fold chooses LP on its held-out family. LP stays benchmark-only. The old
exact/guided auto was worse than exact/blocker on four historical cells
(chain 5 s, hubs 5 and 30 s, modular 5 s), without any historical increase
in fallback/timeout/error count from substituting blocker results. This
historical substitution does not account for auto's scan overhead; the
end-to-end rerun includes it.

## End-to-end rerun

All fixture and cost hashes match the LP follow-up. The [raw results](2026-12-05-linux-x86_64-solver-setup.json)
contain all 63 trials. “Before” is historical auto from that follow-up.
“After” uses prepared exact and blocker dispatch. Gaps are the median
incumbent's compile-miss cost above the historical proven optimum, including
fallback locks; a dash means no incumbent. Counts are out of three per cell.
The rerun overlapped the workspace benchmarks in the early synthetic cells;
small timing shifts are not controlled measurements.

| Graph | Budget (s) | Miss gap before → after | Fallbacks / timeouts before → after | Wall (s) before → after | Peak RSS (MiB) before → after |
|---|---:|---:|---:|---:|---:|
| chain-4000 | 1 | 137,795 → — | 1/2 → 0/3 | 1.007 → 1.008 | 112.2 → 99.4 |
| chain-4000 | 5 | 36,254 → 25,742 | 0/0 → 1/0 | 2.761 → 3.511 | 168.9 → 168.5 |
| chain-4000 | 30 | 0 → 0 | 0/0 → 0/0 | 14.587 → 15.667 | 194.8 → 194.8 |
| diamonds-4000 | 1 | — → — | 0/3 → 0/3 | 1.007 → 1.011 | 111.4 → 98.4 |
| diamonds-4000 | 5 | 0 → 0 | 0/0 → 0/0 | 2.363 → 2.337 | 129.7 → 129.5 |
| diamonds-4000 | 30 | 0 → 0 | 0/0 → 0/0 | 2.679 → 3.062 | 130.1 → 129.7 |
| hubs-4000 | 1 | — → — | 0/3 → 0/3 | 1.008 → 1.016 | 147.0 → 146.7 |
| hubs-4000 | 5 | 69,519 → 131,571 | 0/0 → 3/0 | 4.344 → 4.962 | 185.1 → 184.7 |
| hubs-4000 | 30 | 10,525 → 161 | 0/0 → 0/0 | 7.121 → 8.281 | 186.3 → 186.2 |
| modular-4000 | 1 | — → — | 0/3 → 0/3 | 1.006 → 1.010 | 142.6 → 142.5 |
| modular-4000 | 5 | 67,421 → 57,108 | 0/0 → 0/0 | 4.567 → 4.599 | 184.2 → 183.9 |
| modular-4000 | 30 | 0 → 0 | 0/0 → 0/0 | 6.141 → 4.760 | 180.0 → 179.6 |
| conflicts-4000 | 1 | — → — | 0/3 → 0/3 | 1.015 → 1.014 | 255.6 → 259.9 |
| conflicts-4000 | 5 | 74,450 → 74,450 | 3/0 → 3/0 | 5.023 → 5.023 | 391.4 → 391.4 |
| conflicts-4000 | 30 | 0 → 0 | 0/0 → 0/0 | 12.010 → 8.888 | 427.2 → 423.4 |
| vcpkg-1000 | 1 | 0 → 0 | 0/0 → 0/0 | 0.478 → 0.379 | 35.7 → 35.9 |
| vcpkg-1000 | 5 | 0 → 0 | 0/0 → 0/0 | 0.474 → 0.375 | 35.9 → 35.9 |
| vcpkg-1000 | 30 | 0 → 0 | 0/0 → 0/0 | 0.472 → 0.384 | 36.0 → 35.8 |
| spack-1000 | 1 | 0 → 0 | 0/0 → 0/0 | 0.325 → 0.257 | 26.6 → 26.6 |
| spack-1000 | 5 | 0 → 0 | 0/0 → 0/0 | 0.330 → 0.255 | 26.6 → 26.6 |
| spack-1000 | 30 | 0 → 0 | 0/0 → 0/0 | 0.334 → 0.258 | 26.6 → 26.8 |

The rerun had 33 exact optima in both versions. Fallbacks rose from 4 to 7
and timeouts from 14 to 15. The blocker route reduced the miss gap on hubs
at 30 s and on chain and modular at 5 s, but it did not fit the 5 s hubs
process budget after auto preparation. That short-budget regression does not
support a blanket end-to-end win.

After the workspace benchmarks finished, a separate three-repeat hubs 5 s
diagnostic returned two identical blocker incumbents (miss gap 34,467) and
one safety fallback, at 4.818 s median wall and 185.1 MiB median peak RSS.
This rules out a universal fallback in that cell, but does not establish
that neighboring benchmark activity caused the original three fallbacks.

## Criterion flags

The flagged graph benchmark constructs a fixed `BuildGraph` and times its
own `topological_order`; it does not run the planner or resolver. The CAS
benchmark times `LocalCas::put_bytes` through ingestion, digest copying and
filesystem publication. Neither timed path calls changed code, and the
bounds changes relative to the stacked solver-modes base did not change
either path's dependency versions. The stored-baseline shifts (+5.59% and
+3.63% respectively) are therefore not evidence of a solver-induced
regression. This is code-path attribution, not a controlled measurement
of the cause of the variance.
