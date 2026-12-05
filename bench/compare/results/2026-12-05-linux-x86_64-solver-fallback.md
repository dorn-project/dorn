# Validated Resolvo fallback and blocker rerun

This follow-up keeps the seven Linux x86-64 fixtures, costs and historical
proven optima from the [previous auto report](2026-12-05-linux-x86_64-solver-setup.md).
Each mode runs serially three times at each 1, 5 and 30 s process budget;
the runner alternates solver order between repeats. Project loading, seed
validation, and optimization are all charged to that process budget.

## Fallback preparation

Opt-in exact, hybrid and auto use a checked Resolvo fallback where possible.
The seed uses the resolver's common target filtering, version-range checks
and lock assembly. The CLI checks the backends of selected releases while
the catalog is still available and uses the planner to reject an invalid or
cyclic target build graph. Hybrid starts from that same lock, not a second
Resolvo run. The default `boba lock` still uses PubGrub.

The fast path cannot honor feature selection, cross-target version reuse,
or the prior-lock version policy, so those requests keep the PubGrub
fallback. `--prefer-cached` also keeps its existing cache-aware baseline.
Single-target conditions are evaluated normally; a conditional edge by
itself is not a correctness difference. For eligible inputs, the solvers
can choose different versions or package sets while satisfying the same
constraints. An unusable Resolvo seed doesn't change PubGrub's behavior:
in particular PubGrub resolution does not guarantee a buildable backend.

## Five-second hubs

| Phase (median seconds) | Previous auto | Validated Resolvo fallback |
|---|---:|---:|
| Project input | 0.046 | 0.046 |
| Fallback preparation, including benchmark emission | 1.714 | 0.740 |
| Candidate features | 0.786 | 0.780 |
| Additional Resolvo seed | 0.748 | — (reused) |
| Neighborhood setup | 0.514 | 0.512 |

The new seed itself took 0.662 s, including 0.405 s encoding, 0.084 s
solving and 0.059 s planner build-order validation (separate medians).
With the fixed work cap, blocker search completed all three runs. The
miss gap was 34,467 versus 69,519 before blocker routing and 131,571 in
the prior auto rerun, which fell back three times. The same-fallback
guided control returned gap 69,519 with no fallbacks.

On 5 s dense conflicts, fallback preparation dropped from 4.56 s in
the previous paired probe to 2.38 s in the rerun (2.21 s for the seed
itself). That still left too little of the 5 s process budget to finish
the initial auto feature pass; all three runs returned the fallback.

## Full rerun and routing control

“Before” is the preceding setup report's auto; “after” uses the validated
fallback. The [raw results](2026-12-05-linux-x86_64-solver-fallback.json)
also include `auto-guided`, an otherwise identical pre-routing control.
Gaps use the median available incumbent's compile-miss cost; a dash means
no incumbent. Fallback versus timeout counts are out of three. A completed
fallback in place of a timeout means the run now returned a lock, not that
optimization finished. Some early cells overlapped pinned workspace checks;
small timing changes are not controlled measurements.

| Workload | Budget (s) | Miss gap | Fallbacks / timeouts | Wall (s) | Peak RSS (MiB) |
|---|---:|---:|---:|---:|---:|
| chain-4000 | 1 | — → 162,340 | 0/3 → 3/0 | 1.008 → 1.007 | 99.4 → 122.8 |
| chain-4000 | 5 | 25,742 → 25,742 | 1/0 → 0/0 | 3.511 → 1.960 | 168.5 → 153.9 |
| chain-4000 | 30 | 0 → 0 | 0/0 → 0/0 | 15.667 → 13.731 | 194.8 → 184.9 |
| diamonds-4000 | 1 | — → 165,768 | 0/3 → 3/0 | 1.011 → 1.011 | 98.4 → 115.5 |
| diamonds-4000 | 5 | 0 → 0 | 0/0 → 0/0 | 2.337 → 1.590 | 129.5 → 119.5 |
| diamonds-4000 | 30 | 0 → 0 | 0/0 → 0/0 | 3.062 → 1.635 | 129.7 → 119.5 |
| hubs-4000 | 1 | — → 163,027 | 0/3 → 3/0 | 1.016 → 1.007 | 146.7 → 128.2 |
| hubs-4000 | 5 | 131,571 → 34,467 | 3/0 → 0/0 | 4.962 → 3.389 | 184.7 → 167.5 |
| hubs-4000 | 30 | 161 → 161 | 0/0 → 0/0 | 8.281 → 6.263 | 186.2 → 168.7 |
| modular-4000 | 1 | — → 151,953 | 0/3 → 2/1 | 1.010 → 1.010 | 142.5 → 139.4 |
| modular-4000 | 5 | 57,108 → 57,108 | 0/0 → 0/0 | 4.599 → 3.126 | 183.9 → 167.5 |
| modular-4000 | 30 | 0 → 0 | 0/0 → 0/0 | 4.760 → 4.102 | 179.6 → 168.6 |
| conflicts-4000 | 1 | — → — | 0/3 → 0/3 | 1.014 → 1.010 | 259.9 → 181.6 |
| conflicts-4000 | 5 | 74,450 → 74,450 | 3/0 → 3/0 | 5.023 → 5.022 | 391.4 → 377.7 |
| conflicts-4000 | 30 | 0 → 0 | 0/0 → 0/0 | 8.888 → 7.943 | 423.4 → 413.7 |
| vcpkg-1000 | 1 | 0 → 0 | 0/0 → 0/0 | 0.379 → 0.256 | 35.9 → 33.9 |
| vcpkg-1000 | 5 | 0 → 0 | 0/0 → 0/0 | 0.375 → 0.271 | 35.9 → 34.0 |
| vcpkg-1000 | 30 | 0 → 0 | 0/0 → 0/0 | 0.384 → 0.260 | 35.8 → 33.9 |
| spack-1000 | 1 | 0 → 0 | 0/0 → 0/0 | 0.257 → 0.169 | 26.6 → 24.9 |
| spack-1000 | 5 | 0 → 0 | 0/0 → 0/0 | 0.255 → 0.165 | 26.6 → 24.9 |
| spack-1000 | 30 | 0 → 0 | 0/0 → 0/0 | 0.258 → 0.166 | 26.8 → 24.9 |

The controlled routing comparison held the fallback and exact estimate fixed
and did not fit a rule to these results. Blocker auto improved the median
lexicographic objective on 4 of 21 cells (chain 5 s, hubs 5 and 30 s,
modular 5 s), tied 17, and worsened none. Both modes completed 45 optimized
locks, including 33 exact optima, with 18 combined fallbacks/timeouts.
Blocker auto had 14 fallbacks and 4 timeouts, versus 15 and 3 for guided:
the one difference was a modular 1 s timeout during seed emission,
before either route could be chosen. There were no extra post-dispatch
fallbacks. The 5 s hubs control finished faster (2.727 s versus 3.389 s,
both 167.5 MiB), but its miss gap was about twice as large. Auto keeps
blocker routing; no new cutoff or cost estimator was needed.

Compared with the historical before column, optimized runs increased
from 41 to 45; completed fallbacks went from 7 to 14 and no-lock
timeouts from 15 to 4. The 1 s large-graph fallbacks now return valid
locks where the former process often produced nothing, but the fast
seed is not cost-optimized.

The [dense-conflicts follow-up](2026-12-05-linux-x86_64-solver-dense.md)
profiles the remaining 5 s fallback and tests reducing preparation and proof time.
