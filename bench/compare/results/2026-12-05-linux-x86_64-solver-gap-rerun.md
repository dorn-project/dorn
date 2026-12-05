# Hybrid and auto: equal-budget rerun

See the [setup and portfolio rerun](2026-12-05-linux-x86_64-solver-setup.md)
for the subsequent same-budget comparison; the historical results below
are unchanged.

The historical `warm` re-lock rows include two PubGrub solves and planner
selection to prepare a fallback before the warm search. The current benchmark
tries the same Resolvo fallback as other optimization modes first. Earlier
warm comparisons also confounded the prior-lock seed with cost-guided search
versus cold blocker search. Both modes now run blocker search; the prior-lock
seed is unchanged. The historical rows below were not remeasured.

See the [LP-guided follow-up](2026-12-05-linux-x86_64-solver-lp.md) for the
1, 5 and 30 s comparison with blocker hybrid, auto, Clingo and RC2.

## Five-second bounds and search follow-up

The same three 4,000-package Linux x86-64 fixtures were measured with a
5 s process deadline and three serial repeats per cell. Each cell reports
medians. Bounds use only the first objective (compile-miss cost).

| Family | Proven miss cost | Cheap bound (ratio) | Component LP (ratio) | LP wall s / RSS MiB |
|---|---:|---:|---:|---:|
| Hubs | 1,863 | 1,594 (85.56%) | 1,863 (100%) | 2.839 / 227.73 |
| Modular | 10,562 | 1,472 (13.94%) | 10,045.737 (95.11%) | 1.794 / 148.36 |
| Diamonds | 2,582 | 1,819 (70.45%) | 2,582 (100%) | 0.714 / 106.60 |

The cheap bound sums cheapest reachable, reduced-domain releases only for
mandatory packages (including dependencies common to every surviving release
of a mandatory package). Nonnegative costs make skipping other packages safe.
The LP preserves release exclusivity, root constraints and dependency
constraints, replaces binary choices by variables in [0,1], and sums
independent component optima. It drops ABI and version-distance objectives.
The fractional values are microlp estimates, not certified dual bounds.
The incumbent-minus-bound column estimates an upper bound on compile-miss
suboptimality; it is not the observed gap to the proven optimum on modular.

| Family | Search | Median objective (miss, ABI, distance) | Excess above LP | Wall s | RSS MiB | Outcomes |
|---|---|---|---:|---:|---:|---|
| Hubs | Hybrid | (71,382, 356, 961) | 69,519 | 3.492 | 184.5 | 2 feasible, 1 fallback |
| Hubs | Blocker | (36,330, 402, 2,843) | 34,467 | 4.030 | 184.7 | 3 feasible |
| Hubs | Adaptive | (68,016, 340, 1,517) | 66,153 | 3.381 | 184.4 | 3 feasible |
| Hubs | Clingo USC / BB / RC2 | — | — | 5.034 / 5.037 / 5.010 | 603.4 / 540.3 / 122.3 | 3 timeouts each |
| Modular | Hybrid | (77,983, 387, 682) | 67,937.263 | 3.426 | 183.9 | 3 feasible |
| Modular | Blocker | (67,670, 396, 916) | 57,624.263 | 3.484 | 183.4 | 3 feasible |
| Modular | Adaptive | (74,830, 400, 814) | 64,784.263 | 3.517 | 183.9 | 3 feasible |
| Modular | Clingo USC / BB / RC2 | — | — | 5.041 / 5.040 / 5.013 | 605.3 / 606.3 / 149.9 | 3 timeouts each |
| Diamonds | Hybrid | (39,935, 388, 3,551) | 37,353 | 2.494 | 162.5 | 3 feasible |
| Diamonds | Blocker | (27,499, 476, 3,673) | 24,917 | 2.609 | 162.5 | 3 feasible |
| Diamonds | Adaptive | (37,035, 400, 3,923) | 34,453 | 2.490 | 162.7 | 3 feasible |
| Diamonds | Clingo USC / BB / RC2 | — | — | 5.032 / 5.030 / 5.009 | 463.8 / 464.0 / 116.1 | 3 timeouts each |

The blocker operator tries the cheapest reachable release of a package and
frees it with the adjacent incumbent choices that prevent that release.
It uses the same size limits, work charges and wall guard as guided hybrid.
It searches local dependency blockers, not unsatisfiable cores. Adaptive
selection uses seed 20261204 and rewards operators for strict improvements.
It beat guided search on cost but lost to blockers on every family. No
5 s trial proved full optimality.

Clingo's [solver guide](https://potassco.org/guide/) describes optimization
over the grounded program: branch-and-bound tightens the incumbent objective,
whereas USC can learn which sets of objective literals cannot all be
satisfied. [RC2](https://pysathq.github.io/docs/html/api/examples/rc2.html)
relaxes conflicting weighted soft clauses and accumulates a lower bound; its
stratified variant prioritizes heavier weights. The measurements here use
the repo's existing RC2 adapter, not the stratified variant. RC2 emitted
partial weighted bounds before all nine timeouts, while neither Clingo
strategy emitted an incumbent or bound within the outer deadline. These
timeouts do not rank their eventual solution quality.

### Incremental re-lock

For each family, one completed hybrid lock seeded a warm re-lock. Seeded
edits pinned about 1% or 5% of the manifest's direct dependencies to their
previously locked versions, leaving the previous assignment feasible. The warm
path revalidated it with PubGrub's locked-version preference before starting
cost-guided LNS. Every cell finished 3/3 with feasible locks. No proof
was attempted for the changed graphs; the original optima are not treated as
their optima.

| Family / edit | Pins | Cold → warm miss cost | Cold → warm wall s | Cold → warm RSS MiB |
|---|---:|---:|---:|---:|
| Hubs / 1% | 37 | 71,382 → 53,352 | 3.676 → 4.059 | 184.4 → 187.3 |
| Hubs / 5% | 188 | 70,946 → 54,083 | 3.780 → 3.782 | 184.3 → 187.1 |
| Modular / 1% | 1 | 77,983 → 67,613 | 3.529 → 3.656 | 183.9 → 187.4 |
| Modular / 5% | 5 | 77,983 → 67,613 | 3.425 → 3.556 | 184.0 → 186.2 |
| Diamonds / 1% | 10 | 39,747 → 13,307 | 2.599 → 2.607 | 162.6 → 163.6 |
| Diamonds / 5% | 50 | 39,506 → 13,930 | 2.550 → 2.590 | 162.5 → 163.7 |

The warm rows had lower miss costs, but the historical comparison does not
isolate the effect of the starting lock. These edits were
deliberately compatible with the old lock; changes that invalidate the
incumbent need separate evaluation. Retain the warm path as a research mode,
not as a production policy. See the [raw follow-up trials](2026-12-05-linux-x86_64-solver-bounds.json)
for the full objective tuples, times, RSS, outcomes and proof flags.

## Earlier hybrid and auto rerun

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
