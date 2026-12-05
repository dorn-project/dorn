# Hybrid and auto: equal-budget rerun

The [original report](2026-12-05-linux-x86_64-solver-gap.md) and
[756 original trials](2026-12-05-linux-x86_64-solver-gap.json) are unchanged.
The [rerun](2026-12-05-linux-x86_64-solver-gap-rerun.json) contains 66 new Linux
x86-64 trials: 11 cells, two solvers, three serial repeats. Fixture hashes match
the original runs. All gaps below use the original proven optima, including
where the selected rerun alone only supplies a lower bound.

## Before and after

Gaps are compile-miss cost above the proven optimum. Wall seconds and peak RSS
in MiB are medians; both include fallback preparation. Full three-part objective
tuples, reasons and trial timings are in the raw data. Each arrow is old → new.

| Fixture | Budget s | Hybrid: gap; fallback count; wall s; RSS MiB | Auto: choice; gap; fallback count; wall s; RSS MiB |
|---|---:|---|---|
| chain-4000 | 30 | 9211 → 793; 0 → 0; 2.558 → 3.856; 161.19 → 170.05 | hybrid → exact; 9211 → 0; 0 → 0; 3.028 → 14.370; 161.29 → 194.55 |
| diamonds-4000 | 5 | 62227 → 37353; 0 → 0; 2.048 → 2.471; 153.18 → 162.47 | unavailable → exact; 139982 → 0; 3 → 0; 5.007 → 2.354; 111.96 → 129.84 |
| hubs-4000 | 5 | 131571 → 69519; 3 → 0; 5.016 → 3.346; 186.55 → 184.54 | unavailable → hybrid; 131571 → 69519; 3 → 0; 5.012 → 4.382; 182.30 → 184.79 |
| hubs-4000 | 30 | 131571 → 10525; 3 → 0; 30.018 → 5.418; 189.55 → 185.30 | unavailable → hybrid; 131571 → 10525; 3 → 0; 30.013 → 6.270; 182.18 → 185.42 |
| modular-4000 | 5 | 48914 → 67421; 0 → 0; 3.663 → 3.390; 175.99 → 183.73 | unavailable → hybrid; 135367 → 67421; 3 → 0; 5.013 → 4.460; 165.24 → 183.86 |
| conflicts-250 | 5 | 0 → 0; 0 → 0; 1.288 → 0.356; 32.85 → 32.22 | exact → exact; 4754 → 0; 3 → 0; 5.005 → 0.401; 47.09 → 31.96 |
| conflicts-250 | 30 | 0 → 0; 0 → 0; 1.247 → 0.510; 32.85 → 32.34 | exact → exact; 4754 → 0; 3 → 0; 7.503 → 0.412; 47.60 → 32.09 |
| conflicts-4000 | 5 | 74450 → 74450; 3 → 3; 5.028 → 5.018; 391.26 → 391.14 | unavailable → unavailable; 74450 → 74450; 3 → 3; 5.027 → 5.020; 391.26 → 391.39 |
| conflicts-4000 | 30 | 0 → 0; 0 → 0; 14.561 → 8.388; 391.26 → 397.55 | hybrid → exact; 0 → 0; 0 → 0; 25.422 → 11.621; 395.56 → 426.95 |
| vcpkg-1000 | 1 | 13715 → 12536; 0 → 0; 0.398 → 0.433; 33.79 → 35.04 | unavailable → exact; 30549 → 0; 3 → 0; 1.003 → 0.459; 31.41 → 35.78 |
| spack-1000 | 1 | 8260 → 4214; 0 → 0; 0.293 → 0.360; 26.62 → 27.62 | exact → exact; 24127 → 0; 3 → 0; 1.003 → 0.308; 25.62 → 26.38 |

There were no fallbacks in the named problem cells after the change. The
conservative work cap traded away some direct-hybrid quality on modular-4000
at 5 s. The extra conflicts-4000 cell at 5 s still falls back during preparation,
not neighborhood solving: the historical standalone fallback lock already
takes 4.173 s median, and the new feature pass alone takes 2.617 s there. Auto
emits no decision on that cell. These measurements do not establish headroom
at every budget on every family.

## Profile and changes

In a separate replay of the pre-fix hub code with phase logging, both 5 s
and 30 s timed out after preparing the fallback (2.018 s and 2.530 s,
respectively) but before the Resolvo seed returned. That points to seed
preparation, not a slow neighborhood, as the immediate cause in those
replays. Resolvo now indexes root bounds once and visits each distinct package
requirement once, rather than rescanning the roots for each candidate on
every incoming edge.

The old neighborhood count also did not price either release variables or the
boundary work of high-degree hub packages. Guided search now caps a
neighborhood at 128 release variables and 768 dependency-edge visits and
charges `512 + variables² + 16 × edges` against 180,000 units per budget second.
The wall deadline remains a safety cap, not a rule for accepting partial work.
In the profiled hub runs with bounded neighborhoods:

| Budget s | Fallback prep s | Resolvo seed s (encoding / solving) | Neighborhood setup s | Neighborhoods | Neighborhood time s (total / max) |
|---:|---:|---:|---:|---:|---:|
| 5 | 1.648 | 0.689 (0.450 / 0.075) | 0.510 | 258 | 0.294 / 0.0029 |
| 30 | 1.621 | 0.552 (0.399 / 0.052) | 0.495 | 1621 | 2.344 / 0.0076 |

Neighborhood times include projection, the worker and solving. These are
single instrumented runs, not part of the three-repeat medians.

Auto's decision is emitted after fallback preparation and feature extraction.
Candidate traversal deduplicates repeated requirements, indexes root bounds
once, and uses a worklist for required-domain propagation. Exact decomposition
indexes roots by package rather than rescanning all roots per component.
Feature extraction alone took 0.527 s on diamonds, 0.980 s on modular, 0.087 s
on vcpkg, and 0.055 s on Spack. A decision missing in the original run does not
by itself establish that all of the elapsed time was spent extracting features.

## Held-out calibration

`calibrate_auto.py` uses the historical gap samples and
[feature snapshots](2026-12-05-linux-x86_64-auto-features.json). A label is the
fastest historical median process time from direct exact or decomposed auto
where all three repeats proved the optimum; an unproved fixture is treated as
not proving within the measured budgets. Conflicts are excluded because the
historical solver had a false-infeasibility defect. The grid search fits the
scale and density/size exponents using decision errors, then log-time error
as a tie-breaker. Each fold holds out the whole graph family. A decision error
is disagreement between the 60%-of-budget estimate rule and whether a proof
finished within the full budget, not a measure of objective regret.

**Held-out decision errors: 5/30 (16.7%) → 3/30 (10.0%).**

| Held-out fixture | Historical proof s | Old estimate s | Held-out estimate s | Target budget s | Allowance s |
|---|---:|---:|---:|---:|---:|
| chain-4000 | 12.53 | 73.96 | 13.17 | 30 | 18.0 |
| spack-1000 | 0.53 | 0.08 | 0.20 | 1 | 0.6 |

The production fit excludes both target fixtures; it selected scale 0.20,
density exponent 0.5 and size exponent 1.5. The rerun is not used in that fit.
In particular, historical vcpkg proof timing gives a held-out error at 1 s,
but the updated decomposed solver proves vcpkg in all three new 1 s trials.

The feature-count review finding was resolved separately in `289c5cf`.
The dense-conflicts features show why the distinction matters: reduced release
variables are 250 and 4000, rather than 1919 and 30684 before reduction.
