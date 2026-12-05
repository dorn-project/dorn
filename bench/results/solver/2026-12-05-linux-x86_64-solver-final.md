# Final equal-budget joint solver comparison

Linux-6.8.0-1060-aws-x86_64-with-glibc2.35; fixture seed 20261204; three repeats at 1, 5 and 30 seconds.
The primary matrix ran serially on logical CPU 7. Only hybrid was rerun, serially on CPU 6;
the runs overlapped on the same host, so small wall or RSS differences are not controlled speedups.
Peak RSS is GNU time process RSS. Wall includes startup, fixture loading, setup and teardown.
The optimizer watchdog requests termination at the process budget; hybrid/auto can finish
baseline preparation if the deadline strikes before a fallback is published, and teardown can
also extend measured wall. External solvers budget their own work slightly below the watchdog.
The boba lock column measures its adaptive strategy through the benchmark harness at 1, 5 and
30 seconds, using synthetic cost and cache metadata. Production boba lock has a fixed internal
5-second budget; the other budgets and explicit strategies are research controls. These are not
full CLI installations, and the two extracted graphs are not native vcpkg or Spack invocations.
The production CLI does not expose solver selection or budget tuning.

## Provenance

| Column | Boba binary / benchmark harness commit |
|---|---|
| pubgrub | `64573fa99e4634547eaeaa1c8b1c69d569e4b2b5b23d210ddba3d9c2afd98f94` |
| resolvo | `64573fa99e4634547eaeaa1c8b1c69d569e4b2b5b23d210ddba3d9c2afd98f94` |
| exact | `64573fa99e4634547eaeaa1c8b1c69d569e4b2b5b23d210ddba3d9c2afd98f94` |
| hybrid | `e4772746926613de5a2e83db9ffdf058fa224b5983e86eee1b8eb535a9639085` |
| boba lock (adaptive strategy via harness) | `64573fa99e4634547eaeaa1c8b1c69d569e4b2b5b23d210ddba3d9c2afd98f94` |
| clingo | `64573fa99e4634547eaeaa1c8b1c69d569e4b2b5b23d210ddba3d9c2afd98f94` |
| rc2 | `64573fa99e4634547eaeaa1c8b1c69d569e4b2b5b23d210ddba3d9c2afd98f94` |
| Historical cost-guided hybrid control (raw JSON only) | `64573fa99e4634547eaeaa1c8b1c69d569e4b2b5b23d210ddba3d9c2afd98f94` |

Tool versions: `rustc rustc 1.99.1 (58cf8f9c3 2026-10-13)`; `python 3.12.16`; `clingo 5.7.1`; `python-sat 1.8.dev24`; `exact 2.2.1`; `z3-solver 4.15.4.0`; `ortools 9.12.4544`; `spack v0.23.1`; `vcpkg 2025.04.09`; `microlp 0.2.11`; `pubgrub 0.3.0`; `resolvo 0.12.2`.
PubGrub's benchmark policy compares newest and cache-preferred lock candidates; Resolvo
uses newest-first feasibility and scores its selected build variants without a joint proof.
Between the two benchmark revisions, explicit hybrid intentionally switched from cost-guided
to blocker neighborhoods. It is now a benchmark control, not a production flag.
Byte checks compared PubGrub, exact, auto and hybrid on the phase3 fixture and one graph per
family. All 24 PubGrub/exact/auto pairs matched; see the raw JSON for the lock hashes.
The new default CLI (`b954fbceb3f1365efe98b357d54bda641ef6f2018d872ac2837d298eb5ca633a`) matched the former auto-at-5-seconds CLI
on the phase3 fixture and on one graph per family, with byte-identical locks in all eight pairs.

## Headline: 5 s on 4,000-package synthetic graphs

Cells are compile-miss gaps against the proven optimum, not full-objective differences.
A dash means no safe gap could be calculated (no incumbent or no proof).

| Graph | pubgrub | resolvo | exact | hybrid | boba lock | clingo | rc2 |
|---|---:|---:|---:|---:|---:|---:|---:|
| chain-4000 | 137795 | 86902 | 0 | 2537 | 0 | — | — |
| diamonds-4000 | 139982 | 88248 | 0 | 1005 | 0 | — | — |
| hubs-4000 | 131571 | 91530 | 0 | 1739 | 0 | — | — |
| modular-4000 | 135367 | 79982 | — | 33092 | 0 | — | — |
| conflicts-4000 | 74450 | 0 | 0 | 0 | 0 | — | — |

### Adaptive strategy at 5 seconds

| Graph | Objective | Fallbacks / timeouts | Proofs | Wall s | RSS MiB |
|---|---|---:|---:|---:|---:|
| chain-4000 | (2971, 350, 10284) | 0/0 | 3 | 1.121 | 143.809 |
| diamonds-4000 | (2582, 336, 10541) | 0/0 | 3 | 1.277 | 119.730 |
| hubs-4000 | (1863, 234, 9320) | 0/0 | 3 | 3.414 | 268.797 |
| modular-4000 | (10562, 569, 10295) | 0/0 | 3 | 3.213 | 169.379 |
| conflicts-4000 | (91865, 345, 28000) | 0/0 | 3 | 3.752 | 386.191 |
| vcpkg-1000 | (5418, 99, 1456) | 0/0 | 3 | 0.218 | 34.148 |
| spack-1000 | (11464, 76, 808) | 0/0 | 3 | 0.147 | 25.137 |

### Adaptive recheck after neighborhood invalidation

The adaptive harness was rerun at `66053e5b8f5afe7aaed87572da4a1a784c6262377d142787040dbfa19bbbd56b` on logical CPU 7 after fixing
stale blocker neighborhoods. The original matrix above remains the equal-budget comparison;
this follow-up uses the same seven fixture hashes and three repeats per budget. All 42 trials
again selected exact and proved the same full optima. Every lock matched its original bytes.
Wall time and RSS moved between runs, but these cells never ran blocker search, so those
differences do not measure the effect of invalidating neighborhoods.

| Graph | Budget s | Miss gap | Wall s | RSS MiB | Byte-identical locks |
|---|---:|---:|---:|---:|---:|
| chain-4000 | 5 | 0 → 0 | 1.121 → 1.146 | 143.809 → 143.812 | 3/3 |
| chain-4000 | 30 | 0 → 0 | 1.126 → 1.140 | 143.688 → 143.809 | 3/3 |
| diamonds-4000 | 5 | 0 → 0 | 1.277 → 1.155 | 119.730 → 119.980 | 3/3 |
| diamonds-4000 | 30 | 0 → 0 | 1.271 → 1.154 | 119.980 → 119.480 | 3/3 |
| hubs-4000 | 5 | 0 → 0 | 3.414 → 3.375 | 268.797 → 268.793 | 3/3 |
| hubs-4000 | 30 | 0 → 0 | 3.379 → 3.371 | 268.293 → 268.793 | 3/3 |
| modular-4000 | 5 | 0 → 0 | 3.213 → 3.224 | 169.379 → 169.250 | 3/3 |
| modular-4000 | 30 | 0 → 0 | 3.216 → 3.227 | 169.250 → 169.250 | 3/3 |
| conflicts-4000 | 5 | 0 → 0 | 3.752 → 3.607 | 386.191 → 386.293 | 3/3 |
| conflicts-4000 | 30 | 0 → 0 | 3.756 → 3.592 | 386.188 → 386.047 | 3/3 |
| vcpkg-1000 | 5 | 0 → 0 | 0.218 → 0.214 | 34.148 → 34.273 | 3/3 |
| vcpkg-1000 | 30 | 0 → 0 | 0.214 → 0.211 | 34.395 → 34.270 | 3/3 |
| spack-1000 | 5 | 0 → 0 | 0.147 → 0.145 | 25.137 → 25.012 | 3/3 |
| spack-1000 | 30 | 0 → 0 | 0.151 → 0.142 | 25.008 → 25.133 | 3/3 |

## Measurements and limitations

- **1 s, 4,000 packages:** fallback / timeout-with-incumbent / no-incumbent-timeout counts
  (15 attempts per solver): pubgrub 0/0/12; resolvo 0/0/3; exact 0/0/12; hybrid 10/0/0; auto 15/0/0; clingo 0/0/15; rc2 0/0/15.
- **Explicit hybrid:** blocker vs cost-guided median full objectives: 18 wins,
  16 losses, 17 ties, 0 unavailable.
- **Scope:** performance was measured on Linux x86-64 only. Native Windows and macOS
  were not validated here.
- **Interpretation:** the adaptive model-size estimate is a routing heuristic, not a guarantee
  that exact will finish. Neither similarly scored locks nor a zero miss gap prove
  equality on the ABI and version tie-breaks. A timeout can leave a usable incumbent.
- **Earlier negative results:** [seeded walks](research/2026-12-05-linux-x86_64-solver-exact-refinement.md)
  raised wall time without improving the final hubs result. [Sliding windows and wider
  separator DP](research/2026-12-05-linux-x86_64-solver-path.md) did not demonstrate an end-to-end
  win over mandatory-path DP. [LP-guided search](research/2026-12-05-linux-x86_64-solver-lp.md)
  remains research; its historical rows did not use the corrected work allowance.
  [SAT-core and dominance presolve](../../../ARCHITECTURE.md#lock-solver-pipeline) were
  dropped after failing to show repeatable wins. Historical
  [warm re-lock rows](research/2026-12-05-linux-x86_64-solver-gap-rerun.md) confounded the seed and search policy.

## Fixtures and proof references

Earlier Clingo/RC2 proofs are used only for identical fixture and cost hashes
([earlier report](research/2026-12-05-linux-x86_64-solver-gap.md), [raw trials](research/2026-12-05-linux-x86_64-solver-gap.json)).

| Graph | Packages / releases / edges | Fixture SHA-256 | Reference | Best fresh incumbent | Independent proof |
|---|---:|---|---|---|---|
| chain-250 | 250 / 2000 / 1992 | `92d65441b49b217074911dd309e881f1fd296ed6a10fd84ccbdaef759649c435` | proven optimum (221, 21, 658) | (221, 21, 658) | clingo, rc2 |
| chain-1000 | 1000 / 8000 / 7992 | `849b084aa44a960ebc617dfb8dff01910c1217334d25266b29bd3b5ec7a055d1` | proven optimum (655, 105, 2643) | (655, 105, 2643) | clingo, rc2 |
| chain-4000 | 4000 / 32000 / 31992 | `c785693e08ae817701df6577ae5aeab34f1e38dcc013b3d281cf9c49dd2d85d2` | proven optimum (2971, 350, 10284) | (2971, 350, 10284) | clingo, rc2 |
| diamonds-250 | 250 / 2000 / 1992 | `9289d7cde58bcf39900ea63e1b7a136567f57e8fa4686f26badf2c7e414c4382` | proven optimum (203, 32, 648) | (203, 32, 648) | clingo, rc2 |
| diamonds-1000 | 1000 / 8000 / 8000 | `f3a2513191974a2fd2caaacc4c72dd857be6be0ad4664ec4a7821074baff19d5` | proven optimum (658, 65, 2667) | (658, 65, 2667) | clingo, rc2 |
| diamonds-4000 | 4000 / 32000 / 32000 | `3753e003348818faff71e0f905db9655d685e0167fa08e7655452d717fdcc91d` | proven optimum (2582, 336, 10541) | (2582, 336, 10541) | clingo, rc2 |
| hubs-250 | 250 / 2000 / 5376 | `a3f55a4a9f8ee38ac2dad46a903c05ceb5862a9a4caf515d4d5cd0be9d652b85` | proven optimum (159, 16, 598) | (159, 16, 598) | clingo, rc2 |
| hubs-1000 | 1000 / 8000 / 21768 | `7e206010414bd8bf9ac1f0d236219c5611f44a0a7a824a5a87413d8546243ce5` | proven optimum (508, 65, 2407) | (508, 65, 2407) | clingo, rc2 |
| hubs-4000 | 4000 / 32000 / 86880 | `8551081f28fc37518fe9651e6239e6f083ba1502f93c7d4181df743885db8251` | proven optimum (1863, 234, 9320) | (1863, 234, 9320) | clingo, rc2 |
| modular-250 | 250 / 2000 / 7368 | `ede4743d1b91d73452eddcf7f40754259048495704dc7d0dee74f7b01838d383` | proven optimum (707, 37, 640) | (707, 37, 640) | clingo |
| modular-1000 | 1000 / 8000 / 29472 | `5086c64f21ee4229ba6a9b0125be80425b1b79dd8c0e35c332f427e4c5c37161` | proven optimum (2172, 145, 2589) | (2172, 145, 2589) | clingo |
| modular-4000 | 4000 / 32000 / 118128 | `47d2aefc9d23345827f087ffbf5e94c2e0d81b1fa84b792edeed508419a5ad8e` | proven optimum (10562, 569, 10295) | (10562, 569, 10295) | clingo (600 s follow-up) |
| conflicts-250 | 250 / 2000 / 19560 | `cace64f7caec585577bab6be3638944bb24cc046d1e675d09d022ea6426e2c2f` | proven optimum (6114, 21, 1750) | (6114, 21, 1750) | clingo, rc2 |
| conflicts-1000 | 1000 / 8000 / 79560 | `a35bcbe08de615093392fa8414b82b46648f1e238154fdb00c3b7ca8964085d7` | proven optimum (23343, 80, 7000) | (23343, 80, 7000) | clingo, rc2 |
| conflicts-4000 | 4000 / 32000 / 319560 | `3f8990a6ebb9dac3b84d4da33c16203845b05cc30a843f71b4ce27758ccb45d1` | proven optimum (91865, 345, 28000) | (91865, 345, 28000) | rc2 |
| vcpkg-1000 | 999 / 5001 / 5221 | `b2795e07158e0f1ddcc86fb15e36d5ffcd067b063782e98dc248e961dfe29694` | proven optimum (5418, 99, 1456) | (5418, 99, 1456) | clingo, rc2 |
| spack-1000 | 961 / 3246 / 1225 | `7de1a9c5c5f0d538cf6b4af3dc602ca2474c66a422bfe739f3dd4c488f4c4533` | proven optimum (11464, 76, 808) | (11464, 76, 808) | clingo, rc2 |

- **vcpkg-1000:** upstream commit `ce613c41372b23b1f51333815feb3edd87ef8a8b`, 6001 input files;
  input SHA-256 `33f8904b71810442b9812f5f1341f3a31ee28a665c595f5450a2cb4fa0a9ce1a`; extraction SHA-256 `358602e2fc9cd286b0a8fef1fe9d9987b33d59794f7e9ae498c8e3777cb60073`.
  Extraction omissions: `{"conditional_or_host_omitted": 7436, "cycle_edge_omitted": 13, "minimum_outside_sample": 147, "missing_historical_tree": 6, "no_manifest": 811, "optional_features_omitted": 7957, "outside_sample_or_virtual": 8221}`.

- **spack-1000:** upstream commit `2bfcc69fa870d3c6919be87593f22647981b648a`, 1000 input files;
  input SHA-256 `6b692dfd665ac3b886ed155071f64d70bc386225b205ad055280754a81fba668`; extraction SHA-256 `4d1616bc9edc116b30a4bd580552ae7a7dcb7c96c96b2ef3098c72141b489c9d`.
  Extraction omissions: `{"complex_selector_omitted": 1165, "no_literal_numeric_release": 39, "outside_sample_or_virtual": 14376, "unrepresentable_range": 27}`.

Separate proof check: clingo 5.7.1 on modular-4000
at 600 s (logical CPU 6):
optimal, objective (10562, 569, 10295), wall 59.942 s,
peak RSS 1250.070 MiB,
encoding 20.521 s,
solve 39.199 s,
32,000 symbolic atoms / 122,240 source rules, 12,129,495 encoding bytes. This run does not enter the
1/5/30 s comparison or its performance aggregates.

## All fresh cells

Objectives are median-low lexicographic tuples (compile-miss cost, ABI-relaxed hits, version distance)
among returned incumbents. Wall and RSS are medians of all attempts. Times are in seconds.
Encode is external encoding or Resolvo candidate/requirement encoding as reported by each adapter;
seed encoding covers only the Resolvo seed built by the optimization modes.
prepared model / neighborhood setup are separate Rust phases, not MILP row-encoding measurements.
A dash means unmeasured or unavailable. P/F/T/E counts proofs, fallbacks, timeouts (including those
with an incumbent), and errors. A returned feasible tuple is not a proof.

| Graph | Budget s | Solver | Objective | Miss gap | Wall s | RSS MiB | Encode / seed encode s | Model / neighborhood setup s | P/F/T/E |
|---|---:|---|---|---:|---:|---:|---|---|---|
| chain-250 | 1 | pubgrub | (8840, 23, 117) | 8619 | 0.053 | 12.547 | — / — | — / — | 0/0/0/0 |
| chain-250 | 1 | resolvo | (5227, 22, 0) | 5006 | 0.032 | 12.176 | 0.017 / — | — / — | 0/0/0/0 |
| chain-250 | 1 | exact | (221, 21, 658) | 0 | 0.033 | 14.047 | — / — | — / — | 3/0/0/0 |
| chain-250 | 1 | hybrid | (419, 36, 501) | 198 | 0.087 | 16.297 | — / 0.017 | — / 0.020 | 0/0/0/0 |
| chain-250 | 1 | boba lock | (221, 21, 658) | 0 | 0.058 | 15.297 | — / 0.016 | 0.023 / — | 3/0/0/0 |
| chain-250 | 1 | clingo | (221, 21, 658) | 0 | 0.322 | 59.156 | 0.192 / — | — / — | 3/0/0/0 |
| chain-250 | 1 | rc2 | (221, 21, 658) | 0 | 0.250 | 36.527 | 0.070 / — | — / — | 3/0/0/0 |
| chain-250 | 5 | pubgrub | (8840, 23, 117) | 8619 | 0.052 | 12.551 | — / — | — / — | 0/0/0/0 |
| chain-250 | 5 | resolvo | (5227, 22, 0) | 5006 | 0.033 | 12.297 | 0.017 / — | — / — | 0/0/0/0 |
| chain-250 | 5 | exact | (221, 21, 658) | 0 | 0.033 | 14.172 | — / — | — / — | 3/0/0/0 |
| chain-250 | 5 | hybrid | (419, 36, 501) | 198 | 0.084 | 16.297 | — / 0.017 | — / 0.019 | 0/0/0/0 |
| chain-250 | 5 | boba lock | (221, 21, 658) | 0 | 0.058 | 15.422 | — / 0.016 | 0.022 / — | 3/0/0/0 |
| chain-250 | 5 | clingo | (221, 21, 658) | 0 | 0.318 | 59.156 | 0.191 / — | — / — | 3/0/0/0 |
| chain-250 | 5 | rc2 | (221, 21, 658) | 0 | 0.248 | 36.527 | 0.070 / — | — / — | 3/0/0/0 |
| chain-250 | 30 | pubgrub | (8840, 23, 117) | 8619 | 0.052 | 12.551 | — / — | — / — | 0/0/0/0 |
| chain-250 | 30 | resolvo | (5227, 22, 0) | 5006 | 0.031 | 12.297 | 0.016 / — | — / — | 0/0/0/0 |
| chain-250 | 30 | exact | (221, 21, 658) | 0 | 0.032 | 14.047 | — / — | — / — | 3/0/0/0 |
| chain-250 | 30 | hybrid | (419, 36, 501) | 198 | 0.086 | 16.301 | — / 0.017 | — / 0.020 | 0/0/0/0 |
| chain-250 | 30 | boba lock | (221, 21, 658) | 0 | 0.058 | 15.297 | — / 0.016 | 0.023 / — | 3/0/0/0 |
| chain-250 | 30 | clingo | (221, 21, 658) | 0 | 0.315 | 59.156 | 0.190 / — | — / — | 3/0/0/0 |
| chain-250 | 30 | rc2 | (221, 21, 658) | 0 | 0.247 | 36.527 | 0.070 / — | — / — | 3/0/0/0 |
| chain-1000 | 1 | pubgrub | (36351, 90, 568) | 35696 | 0.215 | 32.648 | — / — | — / — | 0/0/0/0 |
| chain-1000 | 1 | resolvo | (22318, 93, 0) | 21663 | 0.127 | 30.148 | 0.066 / — | — / — | 0/0/0/0 |
| chain-1000 | 1 | exact | (655, 105, 2643) | 0 | 0.132 | 38.898 | — / — | — / — | 3/0/0/0 |
| chain-1000 | 1 | hybrid | (22318, 93, 0) | 21663 | 0.237 | 42.648 | — / 0.073 | — / 0.095 | 0/0/0/0 |
| chain-1000 | 1 | boba lock | (655, 105, 2643) | 0 | 0.241 | 40.898 | — / 0.066 | 0.096 / — | 3/0/0/0 |
| chain-1000 | 1 | clingo | — | — | 1.010 | 146.707 | — / — | — / — | 0/0/3/0 |
| chain-1000 | 1 | rc2 | — | — | 1.005 | 60.062 | 0.257 / — | — / — | 0/0/3/0 |
| chain-1000 | 5 | pubgrub | (36351, 90, 568) | 35696 | 0.209 | 32.648 | — / — | — / — | 0/0/0/0 |
| chain-1000 | 5 | resolvo | (22318, 93, 0) | 21663 | 0.125 | 30.148 | 0.066 / — | — / — | 0/0/0/0 |
| chain-1000 | 5 | exact | (655, 105, 2643) | 0 | 0.132 | 38.648 | — / — | — / — | 3/0/0/0 |
| chain-1000 | 5 | hybrid | (1297, 167, 1917) | 642 | 0.366 | 43.777 | — / 0.067 | — / 0.083 | 0/0/0/0 |
| chain-1000 | 5 | boba lock | (655, 105, 2643) | 0 | 0.244 | 41.023 | — / 0.067 | 0.097 / — | 3/0/0/0 |
| chain-1000 | 5 | clingo | (655, 105, 2643) | 0 | 1.256 | 149.141 | 0.963 / — | — / — | 3/0/0/0 |
| chain-1000 | 5 | rc2 | (655, 105, 2643) | 0 | 1.234 | 68.004 | 0.259 / — | — / — | 3/0/0/0 |
| chain-1000 | 30 | pubgrub | (36351, 90, 568) | 35696 | 0.209 | 32.523 | — / — | — / — | 0/0/0/0 |
| chain-1000 | 30 | resolvo | (22318, 93, 0) | 21663 | 0.124 | 30.273 | 0.066 / — | — / — | 0/0/0/0 |
| chain-1000 | 30 | exact | (655, 105, 2643) | 0 | 0.131 | 38.652 | — / — | — / — | 3/0/0/0 |
| chain-1000 | 30 | hybrid | (1297, 167, 1917) | 642 | 0.377 | 43.527 | — / 0.067 | — / 0.088 | 0/0/0/0 |
| chain-1000 | 30 | boba lock | (655, 105, 2643) | 0 | 0.243 | 41.148 | — / 0.067 | 0.097 / — | 3/0/0/0 |
| chain-1000 | 30 | clingo | (655, 105, 2643) | 0 | 1.286 | 148.957 | 0.994 / — | — / — | 3/0/0/0 |
| chain-1000 | 30 | rc2 | (655, 105, 2643) | 0 | 1.235 | 68.062 | 0.260 / — | — / — | 3/0/0/0 |
| chain-4000 | 1 | pubgrub | (140766, 373, 2374) | 137795 | 0.942 | 112.309 | — / — | — / — | 0/0/0/0 |
| chain-4000 | 1 | resolvo | (89873, 341, 0) | 86902 | 0.541 | 102.309 | 0.269 / — | — / — | 0/0/0/0 |
| chain-4000 | 1 | exact | (2971, 350, 10284) | 0 | 0.612 | 136.934 | — / — | — / — | 3/0/0/0 |
| chain-4000 | 1 | hybrid | (89873, 341, 0) | 86902 | 0.946 | 150.559 | — / 0.271 | — / 0.375 | 0/0/0/0 |
| chain-4000 | 1 | boba lock | (165311, 219, 0) | 162340 | 1.011 | 120.684 | — / 0.270 | 0.451 / — | 0/3/0/0 |
| chain-4000 | 1 | clingo | — | — | 1.005 | 72.945 | — / — | — / — | 0/0/3/0 |
| chain-4000 | 1 | rc2 | — | — | 1.004 | 69.719 | — / — | — / — | 0/0/3/0 |
| chain-4000 | 5 | pubgrub | (140766, 373, 2374) | 137795 | 0.938 | 112.434 | — / — | — / — | 0/0/0/0 |
| chain-4000 | 5 | resolvo | (89873, 341, 0) | 86902 | 0.541 | 102.184 | 0.269 / — | — / — | 0/0/0/0 |
| chain-4000 | 5 | exact | (2971, 350, 10284) | 0 | 0.602 | 136.934 | — / — | — / — | 3/0/0/0 |
| chain-4000 | 5 | hybrid | (5508, 573, 7871) | 2537 | 1.702 | 153.184 | — / 0.275 | — / 0.392 | 0/0/0/0 |
| chain-4000 | 5 | boba lock | (2971, 350, 10284) | 0 | 1.121 | 143.809 | — / 0.270 | 0.446 / — | 3/0/0/0 |
| chain-4000 | 5 | clingo | — | — | 5.028 | 458.441 | — / — | — / — | 0/0/3/0 |
| chain-4000 | 5 | rc2 | — | — | 5.009 | 124.777 | 1.065 / — | — / — | 0/0/3/0 |
| chain-4000 | 30 | pubgrub | (140766, 373, 2374) | 137795 | 0.939 | 112.309 | — / — | — / — | 0/0/0/0 |
| chain-4000 | 30 | resolvo | (89873, 341, 0) | 86902 | 0.543 | 102.309 | 0.269 / — | — / — | 0/0/0/0 |
| chain-4000 | 30 | exact | (2971, 350, 10284) | 0 | 0.608 | 136.934 | — / — | — / — | 3/0/0/0 |
| chain-4000 | 30 | hybrid | (5508, 573, 7871) | 2537 | 1.772 | 153.312 | — / 0.275 | — / 0.396 | 0/0/0/0 |
| chain-4000 | 30 | boba lock | (2971, 350, 10284) | 0 | 1.126 | 143.688 | — / 0.270 | 0.450 / — | 3/0/0/0 |
| chain-4000 | 30 | clingo | (2971, 350, 10284) | 0 | 12.459 | 508.664 | 10.090 / — | — / — | 3/0/0/0 |
| chain-4000 | 30 | rc2 | (2971, 350, 10284) | 0 | 13.257 | 188.809 | 1.068 / — | — / — | 3/0/0/0 |
| diamonds-250 | 1 | pubgrub | (8975, 27, 158) | 8772 | 0.054 | 12.414 | — / — | — / — | 0/0/0/0 |
| diamonds-250 | 1 | resolvo | (5418, 27, 0) | 5215 | 0.032 | 12.051 | 0.016 / — | — / — | 0/0/0/0 |
| diamonds-250 | 1 | exact | (203, 32, 648) | 0 | 0.042 | 16.207 | — / — | — / — | 3/0/0/0 |
| diamonds-250 | 1 | hybrid | (207, 47, 581) | 4 | 0.092 | 16.086 | — / 0.017 | — / 0.020 | 0/0/0/0 |
| diamonds-250 | 1 | boba lock | (203, 32, 648) | 0 | 0.061 | 14.207 | — / 0.016 | 0.022 / — | 3/0/0/0 |
| diamonds-250 | 1 | clingo | (203, 32, 648) | 0 | 0.325 | 59.848 | 0.194 / — | — / — | 3/0/0/0 |
| diamonds-250 | 1 | rc2 | (203, 32, 648) | 0 | 0.242 | 34.922 | 0.071 / — | — / — | 3/0/0/0 |
| diamonds-250 | 5 | pubgrub | (8975, 27, 158) | 8772 | 0.053 | 12.332 | — / — | — / — | 0/0/0/0 |
| diamonds-250 | 5 | resolvo | (5418, 27, 0) | 5215 | 0.031 | 11.957 | 0.016 / — | — / — | 0/0/0/0 |
| diamonds-250 | 5 | exact | (203, 32, 648) | 0 | 0.042 | 16.211 | — / — | — / — | 3/0/0/0 |
| diamonds-250 | 5 | hybrid | (207, 47, 581) | 4 | 0.090 | 15.957 | — / 0.017 | — / 0.020 | 0/0/0/0 |
| diamonds-250 | 5 | boba lock | (203, 32, 648) | 0 | 0.061 | 14.207 | — / 0.016 | 0.022 / — | 3/0/0/0 |
| diamonds-250 | 5 | clingo | (203, 32, 648) | 0 | 0.321 | 59.973 | 0.194 / — | — / — | 3/0/0/0 |
| diamonds-250 | 5 | rc2 | (203, 32, 648) | 0 | 0.242 | 34.922 | 0.072 / — | — / — | 3/0/0/0 |
| diamonds-250 | 30 | pubgrub | (8975, 27, 158) | 8772 | 0.054 | 12.289 | — / — | — / — | 0/0/0/0 |
| diamonds-250 | 30 | resolvo | (5418, 27, 0) | 5215 | 0.031 | 11.961 | 0.016 / — | — / — | 0/0/0/0 |
| diamonds-250 | 30 | exact | (203, 32, 648) | 0 | 0.042 | 16.086 | — / — | — / — | 3/0/0/0 |
| diamonds-250 | 30 | hybrid | (207, 47, 581) | 4 | 0.093 | 15.832 | — / 0.017 | — / 0.020 | 0/0/0/0 |
| diamonds-250 | 30 | boba lock | (203, 32, 648) | 0 | 0.061 | 14.082 | — / 0.016 | 0.022 / — | 3/0/0/0 |
| diamonds-250 | 30 | clingo | (203, 32, 648) | 0 | 0.324 | 59.973 | 0.195 / — | — / — | 3/0/0/0 |
| diamonds-250 | 30 | rc2 | (203, 32, 648) | 0 | 0.244 | 34.922 | 0.071 / — | — / — | 3/0/0/0 |
| diamonds-1000 | 1 | pubgrub | (33721, 109, 666) | 33063 | 0.221 | 32.664 | — / — | — / — | 0/0/0/0 |
| diamonds-1000 | 1 | resolvo | (22222, 99, 0) | 21564 | 0.125 | 29.164 | 0.065 / — | — / — | 0/0/0/0 |
| diamonds-1000 | 1 | exact | (658, 65, 2667) | 0 | 0.210 | 47.289 | — / — | — / — | 3/0/0/0 |
| diamonds-1000 | 1 | hybrid | (22222, 99, 0) | 21564 | 0.222 | 41.164 | — / 0.066 | — / 0.087 | 0/0/0/0 |
| diamonds-1000 | 1 | boba lock | (658, 65, 2667) | 0 | 0.251 | 35.039 | — / 0.065 | 0.093 / — | 3/0/0/0 |
| diamonds-1000 | 1 | clingo | — | — | 1.010 | 148.785 | — / — | — / — | 0/0/3/0 |
| diamonds-1000 | 1 | rc2 | — | — | 1.004 | 57.258 | 0.262 / — | — / — | 0/0/3/0 |
| diamonds-1000 | 5 | pubgrub | (33721, 109, 666) | 33063 | 0.215 | 32.668 | — / — | — / — | 0/0/0/0 |
| diamonds-1000 | 5 | resolvo | (22222, 99, 0) | 21564 | 0.122 | 29.043 | 0.064 / — | — / — | 0/0/0/0 |
| diamonds-1000 | 5 | exact | (658, 65, 2667) | 0 | 0.211 | 47.289 | — / — | — / — | 3/0/0/0 |
| diamonds-1000 | 5 | hybrid | (860, 149, 2221) | 202 | 0.373 | 42.289 | — / 0.066 | — / 0.085 | 0/0/0/0 |
| diamonds-1000 | 5 | boba lock | (658, 65, 2667) | 0 | 0.252 | 35.164 | — / 0.065 | 0.094 / — | 3/0/0/0 |
| diamonds-1000 | 5 | clingo | (658, 65, 2667) | 0 | 1.318 | 151.035 | 1.020 / — | — / — | 3/0/0/0 |
| diamonds-1000 | 5 | rc2 | (658, 65, 2667) | 0 | 1.132 | 59.789 | 0.263 / — | — / — | 3/0/0/0 |
| diamonds-1000 | 30 | pubgrub | (33721, 109, 666) | 33063 | 0.216 | 32.664 | — / — | — / — | 0/0/0/0 |
| diamonds-1000 | 30 | resolvo | (22222, 99, 0) | 21564 | 0.122 | 29.164 | 0.064 / — | — / — | 0/0/0/0 |
| diamonds-1000 | 30 | exact | (658, 65, 2667) | 0 | 0.209 | 47.164 | — / — | — / — | 3/0/0/0 |
| diamonds-1000 | 30 | hybrid | (860, 149, 2221) | 202 | 0.378 | 42.414 | — / 0.066 | — / 0.087 | 0/0/0/0 |
| diamonds-1000 | 30 | boba lock | (658, 65, 2667) | 0 | 0.250 | 35.168 | — / 0.064 | 0.093 / — | 3/0/0/0 |
| diamonds-1000 | 30 | clingo | (658, 65, 2667) | 0 | 1.291 | 150.973 | 0.996 / — | — / — | 3/0/0/0 |
| diamonds-1000 | 30 | rc2 | (658, 65, 2667) | 0 | 1.135 | 59.789 | 0.270 / — | — / — | 3/0/0/0 |
| diamonds-4000 | 1 | pubgrub | — | — | 1.008 | 111.480 | — / — | — / — | 0/0/3/0 |
| diamonds-4000 | 1 | resolvo | (90830, 369, 0) | 88248 | 0.581 | 97.730 | 0.274 / — | — / — | 0/0/0/0 |
| diamonds-4000 | 1 | exact | — | — | 1.010 | 154.609 | — / — | — / — | 0/0/3/0 |
| diamonds-4000 | 1 | hybrid | (90830, 369, 0) | 88248 | 0.954 | 145.355 | — / 0.278 | — / 0.363 | 0/1/0/0 |
| diamonds-4000 | 1 | boba lock | (168350, 221, 0) | 165768 | 1.011 | 116.355 | — / 0.274 | 0.473 / — | 0/3/0/0 |
| diamonds-4000 | 1 | clingo | — | — | 1.005 | 69.020 | — / — | — / — | 0/0/3/0 |
| diamonds-4000 | 1 | rc2 | — | — | 1.004 | 69.137 | — / — | — / — | 0/0/3/0 |
| diamonds-4000 | 5 | pubgrub | (142564, 375, 2594) | 139982 | 1.066 | 111.355 | — / — | — / — | 0/0/0/0 |
| diamonds-4000 | 5 | resolvo | (90830, 369, 0) | 88248 | 0.583 | 97.730 | 0.274 / — | — / — | 0/0/0/0 |
| diamonds-4000 | 5 | exact | (2582, 336, 10541) | 0 | 1.573 | 170.609 | — / — | — / — | 3/0/0/0 |
| diamonds-4000 | 5 | hybrid | (3587, 604, 8681) | 1005 | 1.641 | 148.109 | — / 0.273 | — / 0.367 | 0/0/0/0 |
| diamonds-4000 | 5 | boba lock | (2582, 336, 10541) | 0 | 1.277 | 119.730 | — / 0.274 | 0.472 / — | 3/0/0/0 |
| diamonds-4000 | 5 | clingo | — | — | 5.029 | 464.281 | — / — | — / — | 0/0/3/0 |
| diamonds-4000 | 5 | rc2 | — | — | 5.009 | 115.891 | 1.127 / — | — / — | 0/0/3/0 |
| diamonds-4000 | 30 | pubgrub | (142564, 375, 2594) | 139982 | 1.046 | 111.484 | — / — | — / — | 0/0/0/0 |
| diamonds-4000 | 30 | resolvo | (90830, 369, 0) | 88248 | 0.571 | 97.605 | 0.272 / — | — / — | 0/0/0/0 |
| diamonds-4000 | 30 | exact | (2582, 336, 10541) | 0 | 1.582 | 170.484 | — / — | — / — | 3/0/0/0 |
| diamonds-4000 | 30 | hybrid | (3587, 604, 8681) | 1005 | 1.638 | 148.109 | — / 0.272 | — / 0.365 | 0/0/0/0 |
| diamonds-4000 | 30 | boba lock | (2582, 336, 10541) | 0 | 1.271 | 119.980 | — / 0.274 | 0.471 / — | 3/0/0/0 |
| diamonds-4000 | 30 | clingo | (2582, 336, 10541) | 0 | 14.045 | 515.633 | 11.610 / — | — / — | 3/0/0/0 |
| diamonds-4000 | 30 | rc2 | (2582, 336, 10541) | 0 | 12.438 | 162.457 | 1.123 / — | — / — | 3/0/0/0 |
| hubs-250 | 1 | pubgrub | (9792, 21, 210) | 9633 | 0.078 | 16.383 | — / — | — / — | 0/0/0/0 |
| hubs-250 | 1 | resolvo | (5646, 18, 0) | 5487 | 0.042 | 12.832 | 0.021 / — | — / — | 0/0/0/0 |
| hubs-250 | 1 | exact | (159, 16, 598) | 0 | 0.067 | 21.535 | — / — | — / — | 3/0/0/0 |
| hubs-250 | 1 | hybrid | (610, 26, 402) | 451 | 0.094 | 17.453 | — / 0.021 | — / 0.025 | 0/0/0/0 |
| hubs-250 | 1 | boba lock | (159, 16, 598) | 0 | 0.106 | 23.457 | — / 0.021 | 0.034 / — | 3/0/0/0 |
| hubs-250 | 1 | clingo | (159, 16, 598) | 0 | 0.578 | 85.082 | 0.412 / — | — / — | 3/0/0/0 |
| hubs-250 | 1 | rc2 | (159, 16, 598) | 0 | 0.300 | 34.516 | 0.132 / — | — / — | 3/0/0/0 |
| hubs-250 | 5 | pubgrub | (9792, 21, 210) | 9633 | 0.080 | 16.262 | — / — | — / — | 0/0/0/0 |
| hubs-250 | 5 | resolvo | (5646, 18, 0) | 5487 | 0.043 | 12.953 | 0.021 / — | — / — | 0/0/0/0 |
| hubs-250 | 5 | exact | (159, 16, 598) | 0 | 0.068 | 21.406 | — / — | — / — | 3/0/0/0 |
| hubs-250 | 5 | hybrid | (190, 28, 519) | 31 | 0.109 | 17.332 | — / 0.021 | — / 0.025 | 0/0/0/0 |
| hubs-250 | 5 | boba lock | (159, 16, 598) | 0 | 0.105 | 23.332 | — / 0.021 | 0.033 / — | 3/0/0/0 |
| hubs-250 | 5 | clingo | (159, 16, 598) | 0 | 0.563 | 84.141 | 0.401 / — | — / — | 3/0/0/0 |
| hubs-250 | 5 | rc2 | (159, 16, 598) | 0 | 0.300 | 34.516 | 0.131 / — | — / — | 3/0/0/0 |
| hubs-250 | 30 | pubgrub | (9792, 21, 210) | 9633 | 0.082 | 16.383 | — / — | — / — | 0/0/0/0 |
| hubs-250 | 30 | resolvo | (5646, 18, 0) | 5487 | 0.043 | 12.832 | 0.021 / — | — / — | 0/0/0/0 |
| hubs-250 | 30 | exact | (159, 16, 598) | 0 | 0.069 | 21.535 | — / — | — / — | 3/0/0/0 |
| hubs-250 | 30 | hybrid | (190, 28, 519) | 31 | 0.107 | 17.332 | — / 0.022 | — / 0.024 | 0/0/0/0 |
| hubs-250 | 30 | boba lock | (159, 16, 598) | 0 | 0.109 | 23.453 | — / 0.021 | 0.034 / — | 3/0/0/0 |
| hubs-250 | 30 | clingo | (159, 16, 598) | 0 | 0.648 | 85.223 | 0.480 / — | — / — | 3/0/0/0 |
| hubs-250 | 30 | rc2 | (159, 16, 598) | 0 | 0.305 | 34.520 | 0.133 / — | — / — | 3/0/0/0 |
| hubs-1000 | 1 | pubgrub | (34230, 95, 793) | 33722 | 0.359 | 49.383 | — / — | — / — | 0/0/0/0 |
| hubs-1000 | 1 | resolvo | (22744, 85, 0) | 22236 | 0.173 | 32.512 | 0.085 / — | — / — | 0/0/0/0 |
| hubs-1000 | 1 | exact | (508, 65, 2407) | 0 | 0.365 | 69.512 | — / — | — / — | 3/0/0/0 |
| hubs-1000 | 1 | hybrid | (22744, 85, 0) | 22236 | 0.280 | 45.945 | — / 0.085 | — / 0.107 | 0/0/0/0 |
| hubs-1000 | 1 | boba lock | (22744, 85, 0) | 22236 | 0.461 | 48.070 | — / 0.085 | 0.154 / 0.120 | 0/0/0/0 |
| hubs-1000 | 1 | clingo | — | — | 1.009 | 142.355 | — / — | — / — | 0/0/3/0 |
| hubs-1000 | 1 | rc2 | — | — | 1.004 | 52.906 | 0.519 / — | — / — | 0/0/3/0 |
| hubs-1000 | 5 | pubgrub | (34230, 95, 793) | 33722 | 0.380 | 49.383 | — / — | — / — | 0/0/0/0 |
| hubs-1000 | 5 | resolvo | (22744, 85, 0) | 22236 | 0.171 | 32.762 | 0.085 / — | — / — | 0/0/0/0 |
| hubs-1000 | 5 | exact | (508, 65, 2407) | 0 | 0.370 | 69.387 | — / — | — / — | 3/0/0/0 |
| hubs-1000 | 5 | hybrid | (643, 119, 2086) | 135 | 0.435 | 47.320 | — / 0.085 | — / 0.105 | 0/0/0/0 |
| hubs-1000 | 5 | boba lock | (508, 65, 2407) | 0 | 0.542 | 73.191 | — / 0.085 | 0.154 / — | 3/0/0/0 |
| hubs-1000 | 5 | clingo | (508, 65, 2407) | 0 | 2.855 | 253.484 | 2.334 / — | — / — | 3/0/0/0 |
| hubs-1000 | 5 | rc2 | (508, 65, 2407) | 0 | 1.217 | 57.285 | 0.519 / — | — / — | 3/0/0/0 |
| hubs-1000 | 30 | pubgrub | (34230, 95, 793) | 33722 | 0.378 | 49.387 | — / — | — / — | 0/0/0/0 |
| hubs-1000 | 30 | resolvo | (22744, 85, 0) | 22236 | 0.179 | 32.762 | 0.085 / — | — / — | 0/0/0/0 |
| hubs-1000 | 30 | exact | (508, 65, 2407) | 0 | 0.372 | 69.137 | — / — | — / — | 3/0/0/0 |
| hubs-1000 | 30 | hybrid | (643, 119, 2086) | 135 | 0.436 | 47.195 | — / 0.084 | — / 0.104 | 0/0/0/0 |
| hubs-1000 | 30 | boba lock | (508, 65, 2407) | 0 | 0.558 | 72.691 | — / 0.086 | 0.160 / — | 3/0/0/0 |
| hubs-1000 | 30 | clingo | (508, 65, 2407) | 0 | 3.036 | 253.488 | 2.502 / — | — / — | 3/0/0/0 |
| hubs-1000 | 30 | rc2 | (508, 65, 2407) | 0 | 1.274 | 57.281 | 0.539 / — | — / — | 3/0/0/0 |
| hubs-4000 | 1 | pubgrub | — | — | 1.009 | 147.000 | — / — | — / — | 0/0/3/0 |
| hubs-4000 | 1 | resolvo | (93393, 340, 0) | 91530 | 0.803 | 113.496 | 0.345 / — | — / — | 0/0/0/0 |
| hubs-4000 | 1 | exact | — | — | 1.011 | 169.996 | — / — | — / — | 0/0/3/0 |
| hubs-4000 | 1 | hybrid | (164890, 203, 0) | 163027 | 1.017 | 113.750 | — / 0.339 | — / — | 0/3/0/0 |
| hubs-4000 | 1 | boba lock | (164890, 203, 0) | 163027 | 1.017 | 137.168 | — / 0.347 | — / — | 0/3/0/0 |
| hubs-4000 | 1 | clingo | — | — | 1.005 | 77.902 | — / — | — / — | 0/0/3/0 |
| hubs-4000 | 1 | rc2 | — | — | 1.006 | 77.895 | — / — | — / — | 0/0/3/0 |
| hubs-4000 | 5 | pubgrub | (133434, 392, 3796) | 131571 | 1.562 | 183.816 | — / — | — / — | 0/0/0/0 |
| hubs-4000 | 5 | resolvo | (93393, 340, 0) | 91530 | 0.716 | 113.246 | 0.339 / — | — / — | 0/0/0/0 |
| hubs-4000 | 5 | exact | (1863, 234, 9320) | 0 | 2.659 | 257.250 | — / — | — / — | 3/0/0/0 |
| hubs-4000 | 5 | hybrid | (3602, 479, 7145) | 1739 | 1.718 | 165.668 | — / 0.340 | — / 0.444 | 0/0/0/0 |
| hubs-4000 | 5 | boba lock | (1863, 234, 9320) | 0 | 3.414 | 268.797 | — / 0.340 | 0.655 / — | 3/0/0/0 |
| hubs-4000 | 5 | clingo | — | — | 5.050 | 701.551 | — / — | — / — | 0/0/3/0 |
| hubs-4000 | 5 | rc2 | — | — | 5.012 | 122.371 | 2.109 / — | — / — | 0/0/3/0 |
| hubs-4000 | 30 | pubgrub | (133434, 392, 3796) | 131571 | 1.560 | 183.941 | — / — | — / — | 0/0/0/0 |
| hubs-4000 | 30 | resolvo | (93393, 340, 0) | 91530 | 0.709 | 113.621 | 0.337 / — | — / — | 0/0/0/0 |
| hubs-4000 | 30 | exact | (1863, 234, 9320) | 0 | 2.635 | 256.746 | — / — | — / — | 3/0/0/0 |
| hubs-4000 | 30 | hybrid | (2024, 492, 8319) | 161 | 1.858 | 165.922 | — / 0.340 | — / 0.441 | 0/0/0/0 |
| hubs-4000 | 30 | boba lock | (1863, 234, 9320) | 0 | 3.379 | 268.293 | — / 0.338 | 0.642 / — | 3/0/0/0 |
| hubs-4000 | 30 | clingo | (1863, 234, 9320) | 0 | 22.753 | 940.000 | 19.817 / — | — / — | 3/0/0/0 |
| hubs-4000 | 30 | rc2 | (1863, 234, 9320) | 0 | 9.462 | 148.094 | 2.102 / — | — / — | 3/0/0/0 |
| modular-250 | 1 | pubgrub | (9424, 22, 122) | 8717 | 0.083 | 16.168 | — / — | — / — | 0/0/0/0 |
| modular-250 | 1 | resolvo | (5481, 28, 0) | 4774 | 0.045 | 13.301 | 0.023 / — | — / — | 0/0/0/0 |
| modular-250 | 1 | exact | (707, 37, 640) | 0 | 0.498 | 50.379 | — / — | — / — | 3/0/0/0 |
| modular-250 | 1 | hybrid | (2838, 33, 133) | 2131 | 0.097 | 17.055 | — / 0.024 | — / 0.029 | 0/0/0/0 |
| modular-250 | 1 | boba lock | (707, 37, 640) | 0 | 0.144 | 19.805 | — / 0.023 | 0.037 / — | 3/0/0/0 |
| modular-250 | 1 | clingo | — | — | 1.007 | 102.562 | 0.493 / — | — / — | 0/0/3/0 |
| modular-250 | 1 | rc2 | — | — | 1.006 | 89.066 | 0.159 / — | — / — | 0/0/3/0 |
| modular-250 | 5 | pubgrub | (9424, 22, 122) | 8717 | 0.083 | 16.164 | — / — | — / — | 0/0/0/0 |
| modular-250 | 5 | resolvo | (5481, 28, 0) | 4774 | 0.045 | 13.426 | 0.023 / — | — / — | 0/0/0/0 |
| modular-250 | 5 | exact | (707, 37, 640) | 0 | 0.486 | 50.316 | — / — | — / — | 3/0/0/0 |
| modular-250 | 5 | hybrid | (1283, 38, 349) | 576 | 0.148 | 17.426 | — / 0.024 | — / 0.029 | 0/0/0/0 |
| modular-250 | 5 | boba lock | (707, 37, 640) | 0 | 0.142 | 19.676 | — / 0.023 | 0.037 / — | 3/0/0/0 |
| modular-250 | 5 | clingo | (707, 37, 640) | 0 | 1.484 | 104.379 | 0.485 / — | — / — | 3/0/0/0 |
| modular-250 | 5 | rc2 | — | — | 5.020 | 278.062 | 0.160 / — | — / — | 0/0/3/0 |
| modular-250 | 30 | pubgrub | (9424, 22, 122) | 8717 | 0.083 | 16.164 | — / — | — / — | 0/0/0/0 |
| modular-250 | 30 | resolvo | (5481, 28, 0) | 4774 | 0.045 | 13.301 | 0.023 / — | — / — | 0/0/0/0 |
| modular-250 | 30 | exact | (707, 37, 640) | 0 | 0.496 | 50.492 | — / — | — / — | 3/0/0/0 |
| modular-250 | 30 | hybrid | (1283, 38, 349) | 576 | 0.147 | 17.305 | — / 0.024 | — / 0.028 | 0/0/0/0 |
| modular-250 | 30 | boba lock | (707, 37, 640) | 0 | 0.143 | 19.801 | — / 0.023 | 0.037 / — | 3/0/0/0 |
| modular-250 | 30 | clingo | (707, 37, 640) | 0 | 1.493 | 104.379 | 0.489 / — | — / — | 3/0/0/0 |
| modular-250 | 30 | rc2 | — | — | 30.058 | 696.426 | 0.160 / — | — / — | 0/0/3/0 |
| modular-1000 | 1 | pubgrub | (38106, 81, 398) | 35934 | 0.343 | 46.395 | — / — | — / — | 0/0/0/0 |
| modular-1000 | 1 | resolvo | (23233, 89, 0) | 21061 | 0.185 | 34.668 | 0.094 / — | — / — | 0/0/0/0 |
| modular-1000 | 1 | exact | — | — | 1.019 | 303.793 | — / — | — / — | 0/0/3/0 |
| modular-1000 | 1 | hybrid | (23233, 89, 0) | 21061 | 0.327 | 46.168 | — / 0.098 | — / 0.124 | 0/0/0/0 |
| modular-1000 | 1 | boba lock | (2172, 145, 2589) | 0 | 0.634 | 52.668 | — / 0.094 | 0.162 / — | 3/0/0/0 |
| modular-1000 | 1 | clingo | — | — | 1.009 | 131.301 | — / — | — / — | 0/0/3/0 |
| modular-1000 | 1 | rc2 | — | — | 1.005 | 63.637 | 0.622 / — | — / — | 0/0/3/0 |
| modular-1000 | 5 | pubgrub | (38106, 81, 398) | 35934 | 0.343 | 46.398 | — / — | — / — | 0/0/0/0 |
| modular-1000 | 5 | resolvo | (23233, 89, 0) | 21061 | 0.185 | 34.793 | 0.094 / — | — / — | 0/0/0/0 |
| modular-1000 | 5 | exact | — | — | 5.031 | 438.668 | — / — | — / — | 0/0/3/0 |
| modular-1000 | 5 | hybrid | (5054, 155, 1423) | 2882 | 0.610 | 47.293 | — / 0.096 | — / 0.124 | 0/0/0/0 |
| modular-1000 | 5 | boba lock | (2172, 145, 2589) | 0 | 0.639 | 52.668 | — / 0.094 | 0.162 / — | 3/0/0/0 |
| modular-1000 | 5 | clingo | (2172, 145, 2589) | 0 | 4.425 | 313.035 | 2.608 / — | — / — | 3/0/0/0 |
| modular-1000 | 5 | rc2 | — | — | 5.014 | 176.758 | 0.620 / — | — / — | 0/0/3/0 |
| modular-1000 | 30 | pubgrub | (38106, 81, 398) | 35934 | 0.340 | 46.398 | — / — | — / — | 0/0/0/0 |
| modular-1000 | 30 | resolvo | (23233, 89, 0) | 21061 | 0.185 | 34.797 | 0.093 / — | — / — | 0/0/0/0 |
| modular-1000 | 30 | exact | — | — | 30.034 | 438.797 | — / — | — / — | 0/0/3/0 |
| modular-1000 | 30 | hybrid | (5054, 155, 1423) | 2882 | 0.600 | 47.172 | — / 0.095 | — / 0.122 | 0/0/0/0 |
| modular-1000 | 30 | boba lock | (2172, 145, 2589) | 0 | 0.639 | 52.668 | — / 0.093 | 0.163 / — | 3/0/0/0 |
| modular-1000 | 30 | clingo | (2172, 145, 2589) | 0 | 4.423 | 313.020 | 2.607 / — | — / — | 3/0/0/0 |
| modular-1000 | 30 | rc2 | — | — | 30.037 | 440.301 | 0.615 / — | — / — | 0/0/3/0 |
| modular-4000 | 1 | pubgrub | — | — | 1.010 | 142.875 | — / — | — / — | 0/0/3/0 |
| modular-4000 | 1 | resolvo | (90544, 366, 0) | 79982 | 0.812 | 120.000 | 0.380 / — | — / — | 0/0/0/0 |
| modular-4000 | 1 | exact | — | — | 1.016 | 245.750 | — / — | — / — | 0/0/3/0 |
| modular-4000 | 1 | hybrid | (162515, 227, 0) | 151953 | 0.988 | 120.875 | — / 0.405 | — / — | 0/3/0/0 |
| modular-4000 | 1 | boba lock | (162515, 227, 0) | 151953 | 1.018 | 121.125 | — / 0.380 | — / — | 0/3/0/0 |
| modular-4000 | 1 | clingo | — | — | 1.008 | 98.113 | — / — | — / — | 0/0/3/0 |
| modular-4000 | 1 | rc2 | — | — | 1.008 | 98.113 | — / — | — / — | 0/0/3/0 |
| modular-4000 | 5 | pubgrub | (145929, 317, 1568) | 135367 | 1.567 | 165.129 | — / — | — / — | 0/0/0/0 |
| modular-4000 | 5 | resolvo | (90544, 366, 0) | 79982 | 0.814 | 119.879 | 0.380 / — | — / — | 0/0/0/0 |
| modular-4000 | 5 | exact | — | — | 5.020 | 262.750 | — / — | — / — | 0/0/3/0 |
| modular-4000 | 5 | hybrid | (43654, 442, 2312) | 33092 | 1.839 | 165.629 | — / 0.398 | — / 0.527 | 0/0/0/0 |
| modular-4000 | 5 | boba lock | (10562, 569, 10295) | 0 | 3.213 | 169.379 | — / 0.380 | 0.759 / — | 3/0/0/0 |
| modular-4000 | 5 | clingo | — | — | 5.040 | 606.199 | — / — | — / — | 0/0/3/0 |
| modular-4000 | 5 | rc2 | — | — | 5.015 | 151.070 | 2.563 / — | — / — | 0/0/3/0 |
| modular-4000 | 30 | pubgrub | (145929, 317, 1568) | 135367 | 1.566 | 165.129 | — / — | — / — | 0/0/0/0 |
| modular-4000 | 30 | resolvo | (90544, 366, 0) | 79982 | 0.809 | 119.875 | 0.380 / — | — / — | 0/0/0/0 |
| modular-4000 | 30 | exact | — | — | 30.462 | 7367.930 | — / — | — / — | 0/0/3/0 |
| modular-4000 | 30 | hybrid | (21883, 551, 5339) | 11321 | 2.734 | 166.879 | — / 0.401 | — / 0.530 | 0/0/0/0 |
| modular-4000 | 30 | boba lock | (10562, 569, 10295) | 0 | 3.216 | 169.250 | — / 0.379 | 0.765 / — | 3/0/0/0 |
| modular-4000 | 30 | clingo | — | — | 30.092 | 1157.680 | 20.031 / — | — / — | 0/0/3/0 |
| modular-4000 | 30 | rc2 | — | — | 30.031 | 386.570 | 2.614 / — | — / — | 0/0/3/0 |
| conflicts-250 | 1 | pubgrub | (10868, 13, 1750) | 4754 | 0.149 | 31.734 | — / — | — / — | 0/0/0/0 |
| conflicts-250 | 1 | resolvo | (6114, 21, 1750) | 0 | 0.088 | 24.062 | 0.045 / — | — / — | 0/0/0/0 |
| conflicts-250 | 1 | exact | (6114, 21, 1750) | 0 | 0.090 | 27.805 | — / — | — / — | 3/0/0/0 |
| conflicts-250 | 1 | hybrid | (6114, 21, 1750) | 0 | 0.157 | 24.852 | — / 0.048 | — / 0.054 | 0/0/0/0 |
| conflicts-250 | 1 | boba lock | (6114, 21, 1750) | 0 | 0.160 | 30.227 | — / 0.044 | 0.065 / — | 3/0/0/0 |
| conflicts-250 | 1 | clingo | — | — | 1.008 | 125.605 | — / — | — / — | 0/0/3/0 |
| conflicts-250 | 1 | rc2 | (6114, 21, 1750) | 0 | 0.737 | 35.723 | 0.558 / — | — / — | 3/0/0/0 |
| conflicts-250 | 5 | pubgrub | (10868, 13, 1750) | 4754 | 0.153 | 31.609 | — / — | — / — | 0/0/0/0 |
| conflicts-250 | 5 | resolvo | (6114, 21, 1750) | 0 | 0.088 | 24.184 | 0.045 / — | — / — | 0/0/0/0 |
| conflicts-250 | 5 | exact | (6114, 21, 1750) | 0 | 0.090 | 27.805 | — / — | — / — | 3/0/0/0 |
| conflicts-250 | 5 | hybrid | (6114, 21, 1750) | 0 | 0.155 | 24.848 | — / 0.048 | — / 0.054 | 0/0/0/0 |
| conflicts-250 | 5 | boba lock | (6114, 21, 1750) | 0 | 0.161 | 30.473 | — / 0.044 | 0.065 / — | 3/0/0/0 |
| conflicts-250 | 5 | clingo | (6114, 21, 1750) | 0 | 1.219 | 126.617 | 1.029 / — | — / — | 3/0/0/0 |
| conflicts-250 | 5 | rc2 | (6114, 21, 1750) | 0 | 0.735 | 35.727 | 0.558 / — | — / — | 3/0/0/0 |
| conflicts-250 | 30 | pubgrub | (10868, 13, 1750) | 4754 | 0.149 | 31.605 | — / — | — / — | 0/0/0/0 |
| conflicts-250 | 30 | resolvo | (6114, 21, 1750) | 0 | 0.087 | 24.184 | 0.044 / — | — / — | 0/0/0/0 |
| conflicts-250 | 30 | exact | (6114, 21, 1750) | 0 | 0.087 | 27.930 | — / — | — / — | 3/0/0/0 |
| conflicts-250 | 30 | hybrid | (6114, 21, 1750) | 0 | 0.156 | 24.848 | — / 0.048 | — / 0.054 | 0/0/0/0 |
| conflicts-250 | 30 | boba lock | (6114, 21, 1750) | 0 | 0.157 | 30.473 | — / 0.044 | 0.064 / — | 3/0/0/0 |
| conflicts-250 | 30 | clingo | (6114, 21, 1750) | 0 | 1.208 | 126.500 | 1.023 / — | — / — | 3/0/0/0 |
| conflicts-250 | 30 | rc2 | (6114, 21, 1750) | 0 | 0.734 | 35.742 | 0.557 / — | — / — | 3/0/0/0 |
| conflicts-1000 | 1 | pubgrub | (41376, 54, 7000) | 18033 | 0.740 | 111.746 | — / — | — / — | 0/0/0/0 |
| conflicts-1000 | 1 | resolvo | (23343, 80, 7000) | 0 | 0.391 | 80.574 | 0.191 / — | — / — | 0/0/0/0 |
| conflicts-1000 | 1 | exact | (23343, 80, 7000) | 0 | 0.406 | 94.199 | — / — | — / — | 3/0/0/0 |
| conflicts-1000 | 1 | hybrid | (23343, 80, 7000) | 0 | 0.732 | 80.824 | — / 0.210 | — / 0.257 | 0/0/0/0 |
| conflicts-1000 | 1 | boba lock | (23343, 80, 7000) | 0 | 0.749 | 101.520 | — / 0.191 | 0.303 / — | 3/0/0/0 |
| conflicts-1000 | 1 | clingo | — | — | 1.004 | 55.184 | — / — | — / — | 0/0/3/0 |
| conflicts-1000 | 1 | rc2 | — | — | 1.004 | 55.176 | — / — | — / — | 0/0/3/0 |
| conflicts-1000 | 5 | pubgrub | (41376, 54, 7000) | 18033 | 0.737 | 111.742 | — / — | — / — | 0/0/0/0 |
| conflicts-1000 | 5 | resolvo | (23343, 80, 7000) | 0 | 0.389 | 80.453 | 0.190 / — | — / — | 0/0/0/0 |
| conflicts-1000 | 5 | exact | (23343, 80, 7000) | 0 | 0.406 | 94.441 | — / — | — / — | 3/0/0/0 |
| conflicts-1000 | 5 | hybrid | (23343, 80, 7000) | 0 | 0.745 | 80.699 | — / 0.207 | — / 0.256 | 0/0/0/0 |
| conflicts-1000 | 5 | boba lock | (23343, 80, 7000) | 0 | 0.749 | 102.148 | — / 0.190 | 0.304 / — | 3/0/0/0 |
| conflicts-1000 | 5 | clingo | — | — | 5.029 | 425.848 | 4.805 / — | — / — | 0/0/3/0 |
| conflicts-1000 | 5 | rc2 | (23343, 80, 7000) | 0 | 2.836 | 62.836 | 2.271 / — | — / — | 3/0/0/0 |
| conflicts-1000 | 30 | pubgrub | (41376, 54, 7000) | 18033 | 0.742 | 111.746 | — / — | — / — | 0/0/0/0 |
| conflicts-1000 | 30 | resolvo | (23343, 80, 7000) | 0 | 0.394 | 80.453 | 0.191 / — | — / — | 0/0/0/0 |
| conflicts-1000 | 30 | exact | (23343, 80, 7000) | 0 | 0.404 | 94.570 | — / — | — / — | 3/0/0/0 |
| conflicts-1000 | 30 | hybrid | (23343, 80, 7000) | 0 | 0.753 | 80.824 | — / 0.208 | — / 0.259 | 0/0/0/0 |
| conflicts-1000 | 30 | boba lock | (23343, 80, 7000) | 0 | 0.755 | 102.398 | — / 0.191 | 0.304 / — | 3/0/0/0 |
| conflicts-1000 | 30 | clingo | (23343, 80, 7000) | 0 | 5.386 | 427.094 | 4.824 / — | — / — | 3/0/0/0 |
| conflicts-1000 | 30 | rc2 | (23343, 80, 7000) | 0 | 2.839 | 62.832 | 2.280 / — | — / — | 3/0/0/0 |
| conflicts-4000 | 1 | pubgrub | — | — | 1.017 | 267.148 | — / — | — / — | 0/0/3/0 |
| conflicts-4000 | 1 | resolvo | — | — | 1.017 | 257.273 | — / — | — / — | 0/0/3/0 |
| conflicts-4000 | 1 | exact | — | — | 1.020 | 305.898 | — / — | — / — | 0/0/3/0 |
| conflicts-4000 | 1 | hybrid | (166315, 210, 28000) | 74450 | 2.013 | 311.898 | — / 0.897 | — / — | 0/3/0/0 |
| conflicts-4000 | 1 | boba lock | (166315, 210, 28000) | 74450 | 1.806 | 312.023 | — / 0.844 | — / — | 0/3/0/0 |
| conflicts-4000 | 1 | clingo | — | — | 1.011 | 139.336 | — / — | — / — | 0/0/3/0 |
| conflicts-4000 | 1 | rc2 | — | — | 1.010 | 139.336 | — / — | — / — | 0/0/3/0 |
| conflicts-4000 | 5 | pubgrub | (166315, 210, 28000) | 74450 | 3.609 | 391.523 | — / — | — / — | 0/0/0/0 |
| conflicts-4000 | 5 | resolvo | (91865, 345, 28000) | 0 | 1.886 | 311.527 | 0.824 / — | — / — | 0/0/0/0 |
| conflicts-4000 | 5 | exact | (91865, 345, 28000) | 0 | 1.963 | 360.801 | — / — | — / — | 3/0/0/0 |
| conflicts-4000 | 5 | hybrid | (91865, 345, 28000) | 0 | 3.591 | 312.023 | — / 0.892 | — / 1.223 | 0/0/0/0 |
| conflicts-4000 | 5 | boba lock | (91865, 345, 28000) | 0 | 3.752 | 386.191 | — / 0.819 | 1.482 / — | 3/0/0/0 |
| conflicts-4000 | 5 | clingo | — | — | 5.015 | 163.211 | — / — | — / — | 0/0/3/0 |
| conflicts-4000 | 5 | rc2 | — | — | 5.012 | 163.086 | — / — | — / — | 0/0/3/0 |
| conflicts-4000 | 30 | pubgrub | (166315, 210, 28000) | 74450 | 3.612 | 391.523 | — / — | — / — | 0/0/0/0 |
| conflicts-4000 | 30 | resolvo | (91865, 345, 28000) | 0 | 1.930 | 311.648 | 0.826 / — | — / — | 0/0/0/0 |
| conflicts-4000 | 30 | exact | (91865, 345, 28000) | 0 | 1.952 | 360.676 | — / — | — / — | 3/0/0/0 |
| conflicts-4000 | 30 | hybrid | (91865, 345, 28000) | 0 | 3.239 | 311.898 | — / 0.832 | — / 1.154 | 0/0/0/0 |
| conflicts-4000 | 30 | boba lock | (91865, 345, 28000) | 0 | 3.756 | 386.188 | — / 0.818 | 1.483 / — | 3/0/0/0 |
| conflicts-4000 | 30 | clingo | — | — | 30.131 | 1615.617 | — / — | — / — | 0/0/3/0 |
| conflicts-4000 | 30 | rc2 | (91865, 345, 28000) | 0 | 15.181 | 186.332 | 9.490 / — | — / — | 3/0/0/0 |
| vcpkg-1000 | 1 | pubgrub | (35967, 101, 529) | 30549 | 0.214 | 31.430 | — / — | — / — | 0/0/0/0 |
| vcpkg-1000 | 1 | resolvo | (23662, 100, 0) | 18244 | 0.107 | 22.148 | 0.052 / — | — / — | 0/0/0/0 |
| vcpkg-1000 | 1 | exact | (5418, 99, 1456) | 0 | 0.170 | 34.273 | — / — | — / — | 3/0/0/0 |
| vcpkg-1000 | 1 | hybrid | (23566, 100, 2) | 18148 | 0.167 | 31.270 | — / 0.052 | — / 0.060 | 0/0/0/0 |
| vcpkg-1000 | 1 | boba lock | (5418, 99, 1456) | 0 | 0.224 | 34.270 | — / 0.052 | 0.073 / — | 3/0/0/0 |
| vcpkg-1000 | 1 | clingo | (5418, 184, 1932) | 0 | 1.007 | 115.031 | 0.724 / — | — / — | 0/0/3/0 |
| vcpkg-1000 | 1 | rc2 | — | — | 1.005 | 73.859 | 0.170 / — | — / — | 0/0/3/0 |
| vcpkg-1000 | 5 | pubgrub | (35967, 101, 529) | 30549 | 0.203 | 31.309 | — / — | — / — | 0/0/0/0 |
| vcpkg-1000 | 5 | resolvo | (23662, 100, 0) | 18244 | 0.106 | 22.270 | 0.052 / — | — / — | 0/0/0/0 |
| vcpkg-1000 | 5 | exact | (5418, 99, 1456) | 0 | 0.167 | 34.520 | — / — | — / — | 3/0/0/0 |
| vcpkg-1000 | 5 | hybrid | (5568, 148, 1260) | 150 | 0.280 | 31.898 | — / 0.051 | — / 0.060 | 0/0/0/0 |
| vcpkg-1000 | 5 | boba lock | (5418, 99, 1456) | 0 | 0.218 | 34.148 | — / 0.051 | 0.071 / — | 3/0/0/0 |
| vcpkg-1000 | 5 | clingo | (5418, 99, 1456) | 0 | 1.078 | 115.914 | 0.692 / — | — / — | 3/0/0/0 |
| vcpkg-1000 | 5 | rc2 | (5418, 99, 1456) | 0 | 1.204 | 85.113 | 0.170 / — | — / — | 3/0/0/0 |
| vcpkg-1000 | 30 | pubgrub | (35967, 101, 529) | 30549 | 0.206 | 31.309 | — / — | — / — | 0/0/0/0 |
| vcpkg-1000 | 30 | resolvo | (23662, 100, 0) | 18244 | 0.104 | 22.148 | 0.051 / — | — / — | 0/0/0/0 |
| vcpkg-1000 | 30 | exact | (5418, 99, 1456) | 0 | 0.161 | 34.520 | — / — | — / — | 3/0/0/0 |
| vcpkg-1000 | 30 | hybrid | (5568, 148, 1260) | 150 | 0.280 | 31.898 | — / 0.051 | — / 0.060 | 0/0/0/0 |
| vcpkg-1000 | 30 | boba lock | (5418, 99, 1456) | 0 | 0.214 | 34.395 | — / 0.051 | 0.070 / — | 3/0/0/0 |
| vcpkg-1000 | 30 | clingo | (5418, 99, 1456) | 0 | 1.070 | 116.789 | 0.682 / — | — / — | 3/0/0/0 |
| vcpkg-1000 | 30 | rc2 | (5418, 99, 1456) | 0 | 1.237 | 85.129 | 0.169 / — | — / — | 3/0/0/0 |
| spack-1000 | 1 | pubgrub | (35591, 73, 354) | 24127 | 0.158 | 25.637 | — / — | — / — | 0/0/0/0 |
| spack-1000 | 1 | resolvo | (22254, 73, 13) | 10790 | 0.082 | 18.672 | 0.038 / — | — / — | 0/0/0/0 |
| spack-1000 | 1 | exact | (11464, 76, 808) | 0 | 0.114 | 26.047 | — / — | — / — | 3/0/0/0 |
| spack-1000 | 1 | hybrid | (16384, 81, 242) | 4920 | 0.141 | 24.633 | — / 0.038 | — / 0.043 | 0/0/0/0 |
| spack-1000 | 1 | boba lock | (11464, 76, 808) | 0 | 0.143 | 25.137 | — / 0.038 | 0.047 / — | 3/0/0/0 |
| spack-1000 | 1 | clingo | (11464, 76, 808) | 0 | 0.449 | 68.609 | 0.295 / — | — / — | 3/0/0/0 |
| spack-1000 | 1 | rc2 | (11464, 76, 808) | 0 | 0.335 | 33.938 | 0.082 / — | — / — | 3/0/0/0 |
| spack-1000 | 5 | pubgrub | (35591, 73, 354) | 24127 | 0.164 | 25.762 | — / — | — / — | 0/0/0/0 |
| spack-1000 | 5 | resolvo | (22254, 73, 13) | 10790 | 0.083 | 18.672 | 0.038 / — | — / — | 0/0/0/0 |
| spack-1000 | 5 | exact | (11464, 76, 808) | 0 | 0.114 | 26.047 | — / — | — / — | 3/0/0/0 |
| spack-1000 | 5 | hybrid | (11464, 106, 746) | 0 | 0.187 | 25.137 | — / 0.038 | — / 0.043 | 0/0/0/0 |
| spack-1000 | 5 | boba lock | (11464, 76, 808) | 0 | 0.147 | 25.137 | — / 0.038 | 0.048 / — | 3/0/0/0 |
| spack-1000 | 5 | clingo | (11464, 76, 808) | 0 | 0.462 | 68.609 | 0.306 / — | — / — | 3/0/0/0 |
| spack-1000 | 5 | rc2 | (11464, 76, 808) | 0 | 0.341 | 33.934 | 0.082 / — | — / — | 3/0/0/0 |
| spack-1000 | 30 | pubgrub | (35591, 73, 354) | 24127 | 0.166 | 25.762 | — / — | — / — | 0/0/0/0 |
| spack-1000 | 30 | resolvo | (22254, 73, 13) | 10790 | 0.084 | 18.551 | 0.039 / — | — / — | 0/0/0/0 |
| spack-1000 | 30 | exact | (11464, 76, 808) | 0 | 0.119 | 26.051 | — / — | — / — | 3/0/0/0 |
| spack-1000 | 30 | hybrid | (11464, 106, 746) | 0 | 0.187 | 25.008 | — / 0.038 | — / 0.043 | 0/0/0/0 |
| spack-1000 | 30 | boba lock | (11464, 76, 808) | 0 | 0.151 | 25.008 | — / 0.039 | 0.049 / — | 3/0/0/0 |
| spack-1000 | 30 | clingo | (11464, 76, 808) | 0 | 0.473 | 68.605 | 0.315 / — | — / — | 3/0/0/0 |
| spack-1000 | 30 | rc2 | (11464, 76, 808) | 0 | 0.344 | 33.934 | 0.083 / — | — / — | 3/0/0/0 |

## Earlier comparisons (not rerun)

[Earlier baseline report](research/2026-12-05-linux-x86_64-solver-baselines.md) and [raw trials](research/2026-12-05-linux-x86_64-solver-baselines.json):
Z3, CP-SAT, Exact PB and native Spack used a 60 s limit and five repeats,
not these 1/5/30 s cells. Timing and RSS reflect that earlier run's concurrency and setup.
Native Spack used its own reuse objective and was scored afterward; it is distinct from
the Spack metadata graph above. See the linked report for the full rows and fixture context.
Earlier result provenance: Z3 / CP-SAT / Exact PB report commit `e704254e4ecae589359933311e914bc1fb4bd35dfd4f953d3a9d2fadcd2d88a4`; native Spack report commit `3a4dcd99e626b62a9d9f687c6858fdb1f711ee4a6468466aec0445d09864c1ab`.

| Earlier workload | Solver | Objective | Encode s | Wall s | RSS MiB | Proofs / timeouts |
|---|---|---|---:|---:|---:|---|
| 250 / bounded | pb-exact | (926, 27, 757) | 0.152 | 59.579 | 227.512 | 0/5 |
| 250 / bounded | z3 | (273, 26, 739) | 1.333 | 39.060 | 244.426 | 5/0 |
| 250 / bounded | cp-sat | (891, 22, 508) | 0.626 | 59.493 | 134.176 | 0/5 |
| 250 / bounded | spack | — | — | 60.091 | 1507.535 | 0/5 |
| 1000 / bounded | pb-exact | (16564, 112, 3496) | 0.725 | 59.588 | 621.715 | 0/5 |
| 1000 / bounded | z3 | (4549, 163, 3316) | 5.916 | 59.583 | 285.344 | 0/5 |
| 1000 / bounded | cp-sat | (7790, 116, 5515) | 1.548 | 59.601 | 266.719 | 0/5 |
| 1000 / bounded | spack | — | — | 13.255 | 277.375 | 0/0 |
| 4000 / bounded | pb-exact | (92042, 353, 12061) | 3.255 | 60.094 | 829.570 | 0/5 |
| 4000 / bounded | z3 | (92102, 355, 2944) | 24.302 | 59.818 | 515.484 | 0/5 |
| 4000 / bounded | cp-sat | — | 5.703 | 59.728 | 394.637 | 0/5 |
| 4000 / bounded | spack | — | — | 17.480 | 346.820 | 0/0 |
