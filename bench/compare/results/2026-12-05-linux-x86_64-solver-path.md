# Exact dynamic programming on mandatory paths

Baseline: `a18b799`. Linux x86-64, 56 auto trials, alternating baseline
and candidate on the same pinned CPU. Each build used the same serialized
fixtures and costs. Five repeats per chain budget; three for every other
cell. Wall and peak RSS are medians. Gap is compile-miss cost over the proven
optimum. The candidate kept all three objective components unchanged except
for chain at 5 s, where it improved the full objective.

| Fixture | Budget | Miss gap before → after | Wall s before → after | RSS MiB before → after |
|---|---:|---:|---:|---:|
| Chain 4,000 | 5 s | 2,537 → 0 | 2.290 → 1.266 | 157.6 → 143.8 |
| Chain 4,000 | 30 s | 0 → 0 | 13.285 → 1.201 | 184.8 → 143.8 |
| Conflicts 4,000 | 5 s | 0 → 0 | 4.002 → 4.088 | 386.0 → 386.0 |
| Diamonds 4,000 | 5 s | 0 → 0 | 1.245 → 1.249 | 119.5 → 119.5 |
| Hubs 4,000 | 5 s | 1,739 → 1,739 | 2.526 → 2.536 | 173.3 → 173.4 |
| Modular 4,000 | 5 s | 0 → 0 | 3.331 → 3.453 | 169.4 → 169.3 |
| Spack 1,000 | 5 s | 0 → 0 | 0.153 → 0.150 | 25.0 → 25.1 |
| vcpkg 1,000 | 5 s | 0 → 0 | 0.222 → 0.220 | 34.3 → 34.3 |

No fallback or no-lock timeout occurred in this paired run. Each build
returned byte-identical locks and variants within each cell. The Spack and
vcpkg workloads are extracted graphs with synthetic cache costs, not native
installations.

## Why the baseline was slow

At 5 s, auto never entered the large exact solve: it chose blocker hybrid.
At 30 s it dispatched to prepared exact, whose solve-and-assembly phase
took a median 12.247 s. A probe of the same weighted exact model, replacing
only binary declarations with continuous variables on [0, 1], found zero
fractional variables (tolerance 1e-8) and the same weighted objective,
332856885605. The LP took 11.848 s inside microlp versus 11.995 s with
binary variables. Microlp's integer stage skips branching when the
initial solution is integral. Thus the bottleneck on this fixture is
solving the global root LP, not a weak relaxation or a large integer
search. This does not isolate graph depth as the cause of LP time.

## What was kept

In a complete reduced graph where every release of each package requires
the same single successor (except at the leaf), one root dependency makes
the whole path mandatory. For each release, backward DP adds its cost to
the best compatible suffix, comparing (compile miss, ABI relaxation,
version rank) lexicographically. It then follows deterministic
backpointers from the best root release. The total number of compatibility
checks is bounded by the sum of neighboring release-domain products; this
static bound drives auto routing under the existing 60% rule. Other
graphs retain their existing solver. Clingo 5.7.1 independently proved
the same chain objective, (2971, 350, 10284), as both the prior MILP and DP.

## What was not kept

Overlapping exact windows of 16, 64 and 256 packages, with half-window
stride, fixed boundary releases, and forward/reverse sweeps from the
Resolvo incumbent reached the same optimum on this fixture. In the
Python prototype, after compatibility setup, the sweeps took 0.808,
0.840 and 1.322 s versus 0.244 s for a single global path DP. The sweeps
also cannot prove global optimality in general, so they were not retained.

A deterministic min-degree variable-elimination probe adds fill edges
and retains one optimal cost/backpointer per separator assignment. On
the serialized fixtures it capped width at 4, assignments per bag at
4096, and total bag assignments at 4 million. Width 1 on chain and width
2 on diamonds fit. Diamonds used 1,096,000 bag assignments (largest
bag 512) and agreed with the existing exact and independent Clingo
proofs, (2582, 336, 10541), but the Python probe took 4.273 s versus
1.245 s for the existing complete Boba run. That is not a Rust
performance comparison or a reason to rule out separator DP. Hubs hit
the work cap and modular and conflicts exceeded the bag cap. The vcpkg
and Spack probes declined version-dependent reachability. The probe used
serialized domains, not Boba's reduced domains, so these are limits of
this experiment, not graph lower bounds. No general separator solver was
added without a measured end-to-end win.
