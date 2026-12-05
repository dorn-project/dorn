# Auto exact estimate: branching-feature probe

Baseline: `172e9b798491370afba6eee764be51933637e2a5cd0288ad29b07bfdc38ce966`
(deterministic refinement gate). The range-restricting estimator was adopted:
held-out routing errors fell from 3/21 to 2/21, and the two newly routed
proofs stayed well within their budgets.

## Why hubs looks expensive

Chain and hubs both retain 32,000 release variables in one component,
64,000 build-variant candidates, and compile-cost spread 99. Edges are the
only differing input to the baseline estimator: 31,993 for chain and 90,658
for hubs, including root edges. The hubs estimate is 22.067 s: 1.167 s in
linear/fixed terms and 20.900 s in the density-weighted size term. Holding
the linear terms fixed and substituting chain's density gives 13.583 s,
still far above the 2.777 s median direct exact proof (3.325 s with the
median fallback-preparation cost).

| Post-reduction metric | Chain 4,000 | Hubs 4,000 |
|---|---:|---:|
| Release dependency edges | 31,992 | 86,880 |
| Edges to a single-release domain | 0 | 0 |
| Edges to a direct root dependency | 0 | 0 |
| Edges to a package in the presolve required closure | 31,992 | 86,880 |
| Edges excluding at least one release in the target domain | 21,191 | 57,522 |
| Distinct destinations of range-restricting edges | 3,999 | 222 |
| Range-restricting edges to the five busiest destinations | 35 | 43,588 |
| Log₂ of product of release-domain sizes | 12,000 | 12,000 |

No edge goes to a fixed release. Both fixtures' packages are mandatory
after propagating the children common to all live releases, but edges to
mandatory targets can still rule out versions. Hubs edges largely fan into
the same release domains: the five busiest targets account for 75.8% of
range-restricting edges. The dependency graph union has a longest path of
eight edges on hubs versus 3,999 on chain.
Raw density treats concentrated fan-in as increased difficulty, and the
domain product misses the difference in graph shape altogether. These
measurements explain the predictor's direction, not which solver
operations make hubs faster.

## Leave-one-family-out fit

The primary score uses the prior [refinement calibration](2026-12-05-linux-x86_64-solver-exact-refinement.md)
labels (fastest median historical complete proof of each of the seven
fixtures; direct exact plus fallback cost for hubs). Each fold excludes
the entire held-out family. Errors are disagreements between the 60% rule
and observed proof fit at 1, 5 and 30 s. The existing parameter grid fits
scale and density/size exponents, minimizing routing errors then squared
log-time error. Log-domain sizes are normalized to base two, with extra
scales to cover the smaller sizes. All variants keep raw edges in the
linear term.

| Feature | Errors / 21 | Predicted hubs seconds (held out) |
|---|---:|---:|
| Baseline estimator, no refit | 3 | 22.067 |
| Raw edge density, refit | 3 | 36.345 |
| Edges into a multi-release domain | 3 | 27.765 |
| Multi-release target with at least one excluded release | 2 | 22.809 |
| Log domain product as component size | 3 | 90.864 |
| Log domain product plus range-restricting edges | 3 | 33.255 |

The range-restricting fit corrects a modular miss without adding a chain
miss, but still misses both 5 s and 30 s on held-out hubs. As a sensitivity
check, adding complete-proof timings from earlier gap, setup, fallback,
dense and decomposition reports and including the four eligible historical
250-package fixtures (held out with their 4,000-package families) gives
2/33 errors for each of the raw, multi-release and range-restricting refits
versus 3/33 for the baseline estimator. The held-out hubs error persists.

## Benchmark rerun

The benchmark candidate is the range-restricting model fit to all seven
primary fixtures (scale 0.10, density exponent 0.5, size exponent 1.5).
Its 9.491 s hubs estimate with hubs in the fit is **not** a held-out
prediction. The candidate uses this same estimate for dispatch and the
existing refinement gate.

Linux x86-64, release builds on separate pinned cores. Five repeats per
chain and hubs cell, three elsewhere. Wall time and peak RSS are medians;
miss gap is compile-miss cost above the proven optimum. Each cell matched
fixture hashes and returned deterministic locks and objective tuples in
each build. All 100 trials returned optimized locks with no baseline
fallback or no-lock timeout. Small timing changes are not conclusive.

| Fixture | Budget | Miss gap | Wall, s | Peak RSS, MiB |
|---|---:|---:|---:|---:|
| chain-4000 | 5 s | 2,537 → 2,537 | 2.280 → 2.310 | 157.4 → 157.6 |
| chain-4000 | 30 s | 0 → 0 | 13.312 → 13.189 | 184.7 → 184.9 |
| conflicts-4000 | 5 s | 0 → 0 | 3.747 → 3.791 | 386.3 → 385.8 |
| conflicts-4000 | 30 s | 0 → 0 | 3.891 → 3.752 | 386.2 → 386.2 |
| diamonds-4000 | 5 s | 0 → 0 | 1.234 → 1.214 | 119.4 → 119.9 |
| diamonds-4000 | 30 s | 0 → 0 | 1.218 → 1.223 | 119.9 → 119.4 |
| hubs-4000 | 5 s | 1,739 → 1,739 | 2.525 → 2.526 | 173.2 → 173.3 |
| hubs-4000 | 30 s | 161 → 0 | 2.603 → 3.378 | 173.9 → 268.8 |
| modular-4000 | 5 s | 15,743 → 0 | 3.013 → 3.267 | 174.4 → 169.2 |
| modular-4000 | 30 s | 0 → 0 | 3.286 → 3.272 | 170.1 → 170.1 |
| spack-1000 | 5 s | 0 → 0 | 0.155 → 0.147 | 24.9 → 25.0 |
| spack-1000 | 30 s | 0 → 0 | 0.150 → 0.147 | 25.1 → 25.1 |
| vcpkg-1000 | 5 s | 0 → 0 | 0.214 → 0.215 | 34.3 → 34.1 |
| vcpkg-1000 | 30 s | 0 → 0 | 0.214 → 0.216 | 34.1 → 34.3 |

The adopted estimator changes dispatch from hybrid to exact on 30 s hubs
and 5 s modular. It lowers the miss gaps from 161 and 15,743 to zero,
respectively, at median wall-time costs of 0.775 s and 0.254 s. These
quality gains justify the extra time: every trial still meets its budget.
The refinement gate uses the same estimate on the unsolved components and
retains its deterministic 60% allowance.
