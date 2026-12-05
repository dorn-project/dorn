# Equal-budget joint solver gaps

Linux: Linux-6.8.0-1060-aws-x86_64-with-glibc2.35; seed 20261204; 3 serial repeats.
All solvers have the same outer process wall deadline including startup and input loading.
Wall time includes teardown; objectives and signed gaps are lexicographic (miss cost, ABI relaxations, version distance).
Reference is the best proven optimum across all budgets, or the strongest available lower bound; a gap to a lower bound is not an observed optimality gap.
Hybrid/auto use the production work cap, safety fallback, and auto estimator with synthetic variant/cache inputs. The process budget charges preparation of the fallback as well as optimization. The fallback is the benchmark PubGrub + JointPlanner candidate rather than a real binary-cache plan. Fixtures and cache costs are not real installations.

## Findings

- **At 30 s, hubs had the largest hybrid gap (+131,571 compile-miss cost).**
  All three attempts hit the process deadline and returned the PubGrub/JointPlanner
  fallback, which scored worse than standalone Resolvo. Among 4,000-package
  runs where hybrid completed at 30 s, the chain had the largest gap (+9,211),
  followed by diamonds (+7,992) and modular (+6,459). Hybrid matched the
  RC2-proven optimum on dense conflicts; its Resolvo seed already scored that well.
- **Auto picked the worse mode** on the 4,000-package chain at 30 s (hybrid
  instead of exact) and on 250-package conflicts at 5 and 30 s (exact instead
  of hybrid). On the Spack projection at 1 s, auto picked exact but fell back;
  direct exact proved the optimum in 0.527 s median. This is a miss on the auto
  path, not evidence that the estimator should have chosen hybrid.
- **No auto decision was emitted** before the deadline on the 4,000-package
  chain at 1 s, diamonds and modular at 5 s, and vcpkg at 1 s, although direct
  hybrid returned an incumbent in at least one repeat in each of those cells.
  The chain result at 1 s is a single fallback, not evidence of optimization.
- **Decomposition helped on modular-4000:** auto proved the optimum in
  11.694 s and 177.24 MiB median; monolithic ExactSolver, Clingo and RC2
  timed out in every 30 s repeat. No other solver independently proved that
  fixture's optimum within these budgets.
- **ExactSolver reported infeasibility on the satisfiable 250-package
  conflicts graph** in all three 30 s trials, while Clingo and RC2 agreed on
  an optimum. The raw data retains the errors; their root cause was not
  investigated in this benchmark.

## Workloads

| Graph | Packages | Releases | Release edges | Fixture SHA-256 | Reference |
|---|---:|---:|---:|---|---|
| chain-250 | 250 | 2000 | 1992 | `92d65441b49b217074911dd309e881f1fd296ed6a10fd84ccbdaef759649c435` | proven optimum (221, 21, 658) |
| chain-4000 | 4000 | 32000 | 31992 | `c785693e08ae817701df6577ae5aeab34f1e38dcc013b3d281cf9c49dd2d85d2` | proven optimum (2971, 350, 10284) |
| diamonds-250 | 250 | 2000 | 1992 | `9289d7cde58bcf39900ea63e1b7a136567f57e8fa4686f26badf2c7e414c4382` | proven optimum (203, 32, 648) |
| diamonds-4000 | 4000 | 32000 | 32000 | `3753e003348818faff71e0f905db9655d685e0167fa08e7655452d717fdcc91d` | proven optimum (2582, 336, 10541) |
| hubs-250 | 250 | 2000 | 5376 | `a3f55a4a9f8ee38ac2dad46a903c05ceb5862a9a4caf515d4d5cd0be9d652b85` | proven optimum (159, 16, 598) |
| hubs-4000 | 4000 | 32000 | 86880 | `8551081f28fc37518fe9651e6239e6f083ba1502f93c7d4181df743885db8251` | proven optimum (1863, 234, 9320) |
| modular-250 | 250 | 2000 | 7368 | `ede4743d1b91d73452eddcf7f40754259048495704dc7d0dee74f7b01838d383` | proven optimum (707, 37, 640) |
| modular-4000 | 4000 | 32000 | 118128 | `47d2aefc9d23345827f087ffbf5e94c2e0d81b1fa84b792edeed508419a5ad8e` | proven optimum (10562, 569, 10295) |
| conflicts-250 | 250 | 2000 | 19560 | `cace64f7caec585577bab6be3638944bb24cc046d1e675d09d022ea6426e2c2f` | proven optimum (6114, 21, 1750) |
| conflicts-4000 | 4000 | 32000 | 319560 | `3f8990a6ebb9dac3b84d4da33c16203845b05cc30a843f71b4ce27758ccb45d1` | proven optimum (91865, 345, 28000) |
| vcpkg-1000 | 999 | 5001 | 5221 | `b2795e07158e0f1ddcc86fb15e36d5ffcd067b063782e98dc248e961dfe29694` | proven optimum (5418, 99, 1456) |
| spack-1000 | 961 | 3246 | 1225 | `7de1a9c5c5f0d538cf6b4af3dc602ca2474c66a422bfe739f3dd4c488f4c4533` | proven optimum (11464, 76, 808) |

- **vcpkg-1000:** commit `ce613c41372b23b1f51333815feb3edd87ef8a8b`, 6001 inputs, input hash `33f8904b71810442b9812f5f1341f3a31ee28a665c595f5450a2cb4fa0a9ce1a`, extraction hash `358602e2fc9cd286b0a8fef1fe9d9987b33d59794f7e9ae498c8e3777cb60073`. Omissions: {"conditional_or_host_omitted": 7436, "cycle_edge_omitted": 13, "minimum_outside_sample": 147, "missing_historical_tree": 6, "no_manifest": 811, "optional_features_omitted": 7957, "outside_sample_or_virtual": 8221}.

- **spack-1000:** commit `2bfcc69fa870d3c6919be87593f22647981b648a`, 1000 inputs, input hash `6b692dfd665ac3b886ed155071f64d70bc386225b205ad055280754a81fba668`, extraction hash `4d1616bc9edc116b30a4bd580552ae7a7dcb7c96c96b2ef3098c72141b489c9d`. Omissions: {"complex_selector_omitted": 1165, "no_literal_numeric_release": 39, "outside_sample_or_virtual": 14376, "unrepresentable_range": 27}.

## Hybrid gaps and auto decisions

Auto is counted worse only if either explicit optimizer returned a strictly better median incumbent at the same budget. A tied objective, including fallback ties, is not a quality miss.

| Graph | Budget s | Hybrid gap | Hybrid fallback / attempts | Auto choice | Better explicit mode |
|---|---:|---|---:|---|---|
| chain-250 | 1 | (1636, -1, -411) | 0/3 | exact | — |
| chain-250 | 5 | (50, 1, -65) | 0/3 | exact | — |
| chain-250 | 30 | (50, 1, -65) | 0/3 | exact | — |
| chain-4000 | 1 | (137795, 23, -7910) | 1/3 | unavailable | hybrid |
| chain-4000 | 5 | (61824, 9, -8910) | 0/3 | hybrid | — |
| chain-4000 | 30 | (9211, 39, -3603) | 0/3 | hybrid | exact |
| diamonds-250 | 1 | (1599, 1, -356) | 0/3 | exact | — |
| diamonds-250 | 5 | (0, 1, -4) | 0/3 | exact | — |
| diamonds-250 | 30 | (0, 1, -4) | 0/3 | exact | — |
| diamonds-4000 | 1 | — | 0/3 | unavailable | — |
| diamonds-4000 | 5 | (62227, 44, -9053) | 0/3 | unavailable | hybrid |
| diamonds-4000 | 30 | (7992, 62, -3349) | 0/3 | exact | — |
| hubs-250 | 1 | (2073, 6, -400) | 0/3 | exact | — |
| hubs-250 | 5 | (51, -3, -41) | 0/3 | exact | — |
| hubs-250 | 30 | (29, -2, -26) | 0/3 | exact | — |
| hubs-4000 | 1 | — | 0/3 | unavailable | — |
| hubs-4000 | 5 | (131571, 158, -5524) | 3/3 | unavailable | — |
| hubs-4000 | 30 | (131571, 158, -5524) | 3/3 | unavailable | — |
| modular-250 | 1 | (919, -6, -311) | 0/3 | exact | — |
| modular-250 | 5 | (69, 2, -122) | 0/3 | exact | — |
| modular-250 | 30 | (69, 2, -122) | 0/3 | exact | — |
| modular-4000 | 1 | — | 0/3 | unavailable | — |
| modular-4000 | 5 | (48914, -155, -8406) | 0/3 | unavailable | hybrid |
| modular-4000 | 30 | (6459, -53, -3147) | 0/3 | exact | — |
| conflicts-250 | 1 | (0, 0, 0) | 0/3 | hybrid | — |
| conflicts-250 | 5 | (0, 0, 0) | 0/3 | exact | hybrid |
| conflicts-250 | 30 | (0, 0, 0) | 0/3 | exact | hybrid |
| conflicts-4000 | 1 | — | 0/3 | unavailable | — |
| conflicts-4000 | 5 | (74450, -135, 0) | 3/3 | unavailable | — |
| conflicts-4000 | 30 | (0, 0, 0) | 0/3 | hybrid | — |
| vcpkg-1000 | 1 | (13715, 2, -1304) | 0/3 | unavailable | hybrid |
| vcpkg-1000 | 5 | (4627, 5, -783) | 0/3 | exact | — |
| vcpkg-1000 | 30 | (86, 1, -59) | 0/3 | exact | — |
| spack-1000 | 1 | (8260, -1, -689) | 0/3 | exact | exact |
| spack-1000 | 5 | (3110, 5, -407) | 0/3 | exact | — |
| spack-1000 | 30 | (0, 0, 0) | 0/3 | exact | — |

## Complete results

Wall/RSS are medians of all attempts. Objectives are median-low among valid incumbents; missing incumbents are shown as dashes.

| Graph | Budget s | Solver | Wall s | RSS MiB | Objective | Gap | Trial status |
|---|---:|---|---:|---:|---|---|---|
| chain-250 | 1 | pubgrub | 0.070 | 12.16 | (8840, 23, 117) | (8619, 2, -541) | feasible:3 |
| chain-250 | 1 | resolvo | 0.042 | 11.78 | (5227, 22, 0) | (5006, 1, -658) | feasible:3 |
| chain-250 | 1 | exact | 0.081 | 16.16 | (221, 21, 658) | (0, 0, 0) | optimal:3 |
| chain-250 | 1 | hybrid | 0.127 | 15.89 | (1857, 20, 247) | (1636, -1, -411) | feasible:3 |
| chain-250 | 1 | auto | 0.163 | 17.78 | (221, 21, 658) | (0, 0, 0) | optimal:3 |
| chain-250 | 1 | clingo | 0.391 | 59.12 | (221, 21, 658) | (0, 0, 0) | optimal:3 |
| chain-250 | 1 | rc2 | 0.281 | 36.43 | (221, 21, 658) | (0, 0, 0) | optimal:3 |
| chain-250 | 5 | pubgrub | 0.063 | 12.04 | (8840, 23, 117) | (8619, 2, -541) | feasible:3 |
| chain-250 | 5 | resolvo | 0.038 | 11.66 | (5227, 22, 0) | (5006, 1, -658) | feasible:3 |
| chain-250 | 5 | exact | 0.082 | 16.04 | (221, 21, 658) | (0, 0, 0) | optimal:3 |
| chain-250 | 5 | hybrid | 0.203 | 16.02 | (271, 22, 593) | (50, 1, -65) | feasible:3 |
| chain-250 | 5 | auto | 0.165 | 17.78 | (221, 21, 658) | (0, 0, 0) | optimal:3 |
| chain-250 | 5 | clingo | 0.402 | 59.11 | (221, 21, 658) | (0, 0, 0) | optimal:3 |
| chain-250 | 5 | rc2 | 0.285 | 36.42 | (221, 21, 658) | (0, 0, 0) | optimal:3 |
| chain-250 | 30 | pubgrub | 0.057 | 12.04 | (8840, 23, 117) | (8619, 2, -541) | feasible:3 |
| chain-250 | 30 | resolvo | 0.038 | 11.78 | (5227, 22, 0) | (5006, 1, -658) | feasible:3 |
| chain-250 | 30 | exact | 0.081 | 16.08 | (221, 21, 658) | (0, 0, 0) | optimal:3 |
| chain-250 | 30 | hybrid | 0.215 | 16.02 | (271, 22, 593) | (50, 1, -65) | feasible:3 |
| chain-250 | 30 | auto | 0.163 | 17.91 | (221, 21, 658) | (0, 0, 0) | optimal:3 |
| chain-250 | 30 | clingo | 0.398 | 59.24 | (221, 21, 658) | (0, 0, 0) | optimal:3 |
| chain-250 | 30 | rc2 | 0.279 | 36.37 | (221, 21, 658) | (0, 0, 0) | optimal:3 |
| chain-4000 | 1 | pubgrub | 0.998 | 110.67 | (140766, 373, 2374) | (137795, 23, -7910) | feasible:2, timeout:1 |
| chain-4000 | 1 | resolvo | 0.580 | 107.29 | (89873, 341, 0) | (86902, -9, -10284) | feasible:3 |
| chain-4000 | 1 | exact | 1.008 | 156.80 | — | — | timeout:3 |
| chain-4000 | 1 | hybrid | 1.006 | 109.79 | (140766, 373, 2374) | (137795, 23, -7910) | fallback:1, timeout:2 |
| chain-4000 | 1 | auto | 1.007 | 109.79 | — | — | timeout:3 |
| chain-4000 | 1 | clingo | 1.003 | 69.94 | — | — | timeout:3 |
| chain-4000 | 1 | rc2 | 1.003 | 69.82 | — | — | timeout:3 |
| chain-4000 | 5 | pubgrub | 0.996 | 110.79 | (140766, 373, 2374) | (137795, 23, -7910) | feasible:3 |
| chain-4000 | 5 | resolvo | 0.566 | 107.42 | (89873, 341, 0) | (86902, -9, -10284) | feasible:3 |
| chain-4000 | 5 | exact | 5.010 | 159.29 | — | — | timeout:3 |
| chain-4000 | 5 | hybrid | 1.949 | 159.62 | (64795, 359, 1374) | (61824, 9, -8910) | feasible:3 |
| chain-4000 | 5 | auto | 2.392 | 159.79 | (64795, 359, 1374) | (61824, 9, -8910) | feasible:3 |
| chain-4000 | 5 | clingo | 5.025 | 458.00 | — | — | timeout:3 |
| chain-4000 | 5 | rc2 | 5.008 | 123.18 | — | — | timeout:3 |
| chain-4000 | 30 | pubgrub | 1.013 | 110.80 | (140766, 373, 2374) | (137795, 23, -7910) | feasible:3 |
| chain-4000 | 30 | resolvo | 0.578 | 107.29 | (89873, 341, 0) | (86902, -9, -10284) | feasible:3 |
| chain-4000 | 30 | exact | 12.526 | 175.92 | (2971, 350, 10284) | (0, 0, 0) | optimal:3 |
| chain-4000 | 30 | hybrid | 2.558 | 161.19 | (12182, 389, 6681) | (9211, 39, -3603) | feasible:3 |
| chain-4000 | 30 | auto | 3.028 | 161.29 | (12182, 389, 6681) | (9211, 39, -3603) | feasible:3 |
| chain-4000 | 30 | clingo | 13.205 | 508.78 | (2971, 350, 10284) | (0, 0, 0) | optimal:3 |
| chain-4000 | 30 | rc2 | 14.046 | 188.68 | (2971, 350, 10284) | (0, 0, 0) | optimal:3 |
| diamonds-250 | 1 | pubgrub | 0.057 | 11.82 | (8975, 27, 158) | (8772, -5, -490) | feasible:3 |
| diamonds-250 | 1 | resolvo | 0.032 | 11.77 | (5418, 27, 0) | (5215, -5, -648) | feasible:3 |
| diamonds-250 | 1 | exact | 0.077 | 15.69 | (203, 32, 648) | (0, 0, 0) | optimal:3 |
| diamonds-250 | 1 | hybrid | 0.113 | 15.53 | (1802, 33, 292) | (1599, 1, -356) | feasible:3 |
| diamonds-250 | 1 | auto | 0.173 | 13.65 | (203, 32, 648) | (0, 0, 0) | optimal:3 |
| diamonds-250 | 1 | clingo | 0.328 | 59.96 | (203, 32, 648) | (0, 0, 0) | optimal:3 |
| diamonds-250 | 1 | rc2 | 0.248 | 35.00 | (203, 32, 648) | (0, 0, 0) | optimal:3 |
| diamonds-250 | 5 | pubgrub | 0.055 | 11.90 | (8975, 27, 158) | (8772, -5, -490) | feasible:3 |
| diamonds-250 | 5 | resolvo | 0.032 | 11.70 | (5418, 27, 0) | (5215, -5, -648) | feasible:3 |
| diamonds-250 | 5 | exact | 0.077 | 15.70 | (203, 32, 648) | (0, 0, 0) | optimal:3 |
| diamonds-250 | 5 | hybrid | 0.190 | 15.66 | (203, 33, 644) | (0, 1, -4) | feasible:3 |
| diamonds-250 | 5 | auto | 0.174 | 13.52 | (203, 32, 648) | (0, 0, 0) | optimal:3 |
| diamonds-250 | 5 | clingo | 0.326 | 59.98 | (203, 32, 648) | (0, 0, 0) | optimal:3 |
| diamonds-250 | 5 | rc2 | 0.250 | 34.88 | (203, 32, 648) | (0, 0, 0) | optimal:3 |
| diamonds-250 | 30 | pubgrub | 0.054 | 11.82 | (8975, 27, 158) | (8772, -5, -490) | feasible:3 |
| diamonds-250 | 30 | resolvo | 0.032 | 11.69 | (5418, 27, 0) | (5215, -5, -648) | feasible:3 |
| diamonds-250 | 30 | exact | 0.076 | 15.69 | (203, 32, 648) | (0, 0, 0) | optimal:3 |
| diamonds-250 | 30 | hybrid | 0.184 | 15.66 | (203, 33, 644) | (0, 1, -4) | feasible:3 |
| diamonds-250 | 30 | auto | 0.177 | 13.52 | (203, 32, 648) | (0, 0, 0) | optimal:3 |
| diamonds-250 | 30 | clingo | 0.324 | 59.85 | (203, 32, 648) | (0, 0, 0) | optimal:3 |
| diamonds-250 | 30 | rc2 | 0.245 | 34.88 | (203, 32, 648) | (0, 0, 0) | optimal:3 |
| diamonds-4000 | 1 | pubgrub | 1.007 | 111.84 | — | — | timeout:3 |
| diamonds-4000 | 1 | resolvo | 0.553 | 101.59 | (90830, 369, 0) | (88248, 33, -10541) | feasible:3 |
| diamonds-4000 | 1 | exact | 1.003 | 28.09 | — | — | timeout:3 |
| diamonds-4000 | 1 | hybrid | 1.006 | 111.96 | — | — | timeout:3 |
| diamonds-4000 | 1 | auto | 1.006 | 111.84 | (142564, 375, 2594) | (139982, 39, -7947) | fallback:1, timeout:2 |
| diamonds-4000 | 1 | clingo | 1.004 | 69.11 | — | — | timeout:3 |
| diamonds-4000 | 1 | rc2 | 1.004 | 69.11 | — | — | timeout:3 |
| diamonds-4000 | 5 | pubgrub | 1.126 | 111.96 | (142564, 375, 2594) | (139982, 39, -7947) | feasible:3 |
| diamonds-4000 | 5 | resolvo | 0.571 | 101.59 | (90830, 369, 0) | (88248, 33, -10541) | feasible:3 |
| diamonds-4000 | 5 | exact | 5.005 | 64.84 | — | — | timeout:3 |
| diamonds-4000 | 5 | hybrid | 2.048 | 153.18 | (64809, 380, 1488) | (62227, 44, -9053) | feasible:3 |
| diamonds-4000 | 5 | auto | 5.007 | 111.96 | (142564, 375, 2594) | (139982, 39, -7947) | fallback:3 |
| diamonds-4000 | 5 | clingo | 5.029 | 464.50 | — | — | timeout:3 |
| diamonds-4000 | 5 | rc2 | 5.008 | 116.09 | — | — | timeout:3 |
| diamonds-4000 | 30 | pubgrub | 1.101 | 111.97 | (142564, 375, 2594) | (139982, 39, -7947) | feasible:3 |
| diamonds-4000 | 30 | resolvo | 0.611 | 101.47 | (90830, 369, 0) | (88248, 33, -10541) | feasible:3 |
| diamonds-4000 | 30 | exact | 9.984 | 169.34 | (2582, 336, 10541) | (0, 0, 0) | optimal:3 |
| diamonds-4000 | 30 | hybrid | 2.965 | 154.68 | (10574, 398, 7192) | (7992, 62, -3349) | feasible:3 |
| diamonds-4000 | 30 | auto | 20.473 | 126.97 | (2582, 336, 10541) | (0, 0, 0) | optimal:3 |
| diamonds-4000 | 30 | clingo | 13.447 | 515.75 | (2582, 336, 10541) | (0, 0, 0) | optimal:3 |
| diamonds-4000 | 30 | rc2 | 13.074 | 162.21 | (2582, 336, 10541) | (0, 0, 0) | optimal:3 |
| hubs-250 | 1 | pubgrub | 0.078 | 15.87 | (9792, 21, 210) | (9633, 5, -388) | feasible:3 |
| hubs-250 | 1 | resolvo | 0.043 | 12.60 | (5646, 18, 0) | (5487, 2, -598) | feasible:3 |
| hubs-250 | 1 | exact | 0.357 | 21.02 | (159, 16, 598) | (0, 0, 0) | optimal:3 |
| hubs-250 | 1 | hybrid | 0.701 | 17.84 | (2232, 22, 198) | (2073, 6, -400) | feasible:3 |
| hubs-250 | 1 | auto | 0.767 | 22.97 | (159, 16, 598) | (0, 0, 0) | optimal:3 |
| hubs-250 | 1 | clingo | 0.567 | 84.10 | (159, 16, 598) | (0, 0, 0) | optimal:3 |
| hubs-250 | 1 | rc2 | 0.302 | 34.53 | (159, 16, 598) | (0, 0, 0) | optimal:3 |
| hubs-250 | 5 | pubgrub | 0.082 | 15.87 | (9792, 21, 210) | (9633, 5, -388) | feasible:3 |
| hubs-250 | 5 | resolvo | 0.049 | 12.60 | (5646, 18, 0) | (5487, 2, -598) | feasible:3 |
| hubs-250 | 5 | exact | 0.364 | 21.02 | (159, 16, 598) | (0, 0, 0) | optimal:3 |
| hubs-250 | 5 | hybrid | 3.339 | 17.84 | (210, 13, 557) | (51, -3, -41) | feasible:3 |
| hubs-250 | 5 | auto | 0.817 | 23.09 | (159, 16, 598) | (0, 0, 0) | optimal:3 |
| hubs-250 | 5 | clingo | 0.783 | 85.08 | (159, 16, 598) | (0, 0, 0) | optimal:3 |
| hubs-250 | 5 | rc2 | 0.321 | 34.53 | (159, 16, 598) | (0, 0, 0) | optimal:3 |
| hubs-250 | 30 | pubgrub | 0.093 | 15.87 | (9792, 21, 210) | (9633, 5, -388) | feasible:3 |
| hubs-250 | 30 | resolvo | 0.063 | 12.47 | (5646, 18, 0) | (5487, 2, -598) | feasible:3 |
| hubs-250 | 30 | exact | 0.380 | 20.89 | (159, 16, 598) | (0, 0, 0) | optimal:3 |
| hubs-250 | 30 | hybrid | 4.006 | 17.97 | (188, 14, 572) | (29, -2, -26) | feasible:3 |
| hubs-250 | 30 | auto | 0.823 | 23.09 | (159, 16, 598) | (0, 0, 0) | optimal:3 |
| hubs-250 | 30 | clingo | 0.727 | 85.11 | (159, 16, 598) | (0, 0, 0) | optimal:3 |
| hubs-250 | 30 | rc2 | 0.333 | 34.50 | (159, 16, 598) | (0, 0, 0) | optimal:3 |
| hubs-4000 | 1 | pubgrub | 1.008 | 146.86 | — | — | timeout:3 |
| hubs-4000 | 1 | resolvo | 0.759 | 115.98 | (93393, 340, 0) | (91530, 106, -9320) | feasible:3 |
| hubs-4000 | 1 | exact | 1.002 | 27.41 | — | — | timeout:3 |
| hubs-4000 | 1 | hybrid | 1.008 | 146.85 | — | — | timeout:3 |
| hubs-4000 | 1 | auto | 1.007 | 146.85 | — | — | timeout:3 |
| hubs-4000 | 1 | clingo | 1.005 | 78.25 | — | — | timeout:3 |
| hubs-4000 | 1 | rc2 | 1.005 | 78.38 | — | — | timeout:3 |
| hubs-4000 | 5 | pubgrub | 1.645 | 182.05 | (133434, 392, 3796) | (131571, 158, -5524) | feasible:3 |
| hubs-4000 | 5 | resolvo | 0.782 | 116.10 | (93393, 340, 0) | (91530, 106, -9320) | feasible:3 |
| hubs-4000 | 5 | exact | 5.003 | 27.29 | — | — | timeout:3 |
| hubs-4000 | 5 | hybrid | 5.016 | 186.55 | (133434, 392, 3796) | (131571, 158, -5524) | fallback:3 |
| hubs-4000 | 5 | auto | 5.012 | 182.30 | (133434, 392, 3796) | (131571, 158, -5524) | fallback:3 |
| hubs-4000 | 5 | clingo | 5.039 | 610.64 | — | — | timeout:3 |
| hubs-4000 | 5 | rc2 | 5.007 | 122.46 | — | — | timeout:3 |
| hubs-4000 | 30 | pubgrub | 1.667 | 182.05 | (133434, 392, 3796) | (131571, 158, -5524) | feasible:3 |
| hubs-4000 | 30 | resolvo | 0.787 | 115.98 | (93393, 340, 0) | (91530, 106, -9320) | feasible:3 |
| hubs-4000 | 30 | exact | 30.005 | 57.85 | — | — | timeout:3 |
| hubs-4000 | 30 | hybrid | 30.018 | 189.55 | (133434, 392, 3796) | (131571, 158, -5524) | fallback:3 |
| hubs-4000 | 30 | auto | 30.013 | 182.18 | (133434, 392, 3796) | (131571, 158, -5524) | fallback:3 |
| hubs-4000 | 30 | clingo | 22.652 | 939.83 | (1863, 234, 9320) | (0, 0, 0) | optimal:3 |
| hubs-4000 | 30 | rc2 | 9.442 | 148.19 | (1863, 234, 9320) | (0, 0, 0) | optimal:3 |
| modular-250 | 1 | pubgrub | 0.085 | 15.65 | (9424, 22, 122) | (8717, -15, -518) | feasible:3 |
| modular-250 | 1 | resolvo | 0.048 | 13.16 | (5481, 28, 0) | (4774, -9, -640) | feasible:3 |
| modular-250 | 1 | exact | 0.513 | 50.09 | (707, 37, 640) | (0, 0, 0) | optimal:3 |
| modular-250 | 1 | hybrid | 0.240 | 17.77 | (1626, 31, 329) | (919, -6, -311) | feasible:3 |
| modular-250 | 1 | auto | 0.271 | 19.27 | (707, 37, 640) | (0, 0, 0) | optimal:3 |
| modular-250 | 1 | clingo | 1.007 | 101.51 | — | — | timeout:3 |
| modular-250 | 1 | rc2 | 1.006 | 88.72 | — | — | timeout:3 |
| modular-250 | 5 | pubgrub | 0.089 | 15.77 | (9424, 22, 122) | (8717, -15, -518) | feasible:3 |
| modular-250 | 5 | resolvo | 0.049 | 13.16 | (5481, 28, 0) | (4774, -9, -640) | feasible:3 |
| modular-250 | 5 | exact | 0.569 | 50.10 | (707, 37, 640) | (0, 0, 0) | optimal:3 |
| modular-250 | 5 | hybrid | 0.759 | 18.65 | (776, 39, 518) | (69, 2, -122) | feasible:3 |
| modular-250 | 5 | auto | 0.318 | 19.15 | (707, 37, 640) | (0, 0, 0) | optimal:3 |
| modular-250 | 5 | clingo | 1.550 | 104.36 | (707, 37, 640) | (0, 0, 0) | optimal:3 |
| modular-250 | 5 | rc2 | 5.018 | 246.09 | — | — | timeout:3 |
| modular-250 | 30 | pubgrub | 0.088 | 15.77 | (9424, 22, 122) | (8717, -15, -518) | feasible:3 |
| modular-250 | 30 | resolvo | 0.049 | 13.16 | (5481, 28, 0) | (4774, -9, -640) | feasible:3 |
| modular-250 | 30 | exact | 0.522 | 49.97 | (707, 37, 640) | (0, 0, 0) | optimal:3 |
| modular-250 | 30 | hybrid | 0.626 | 17.65 | (776, 39, 518) | (69, 2, -122) | feasible:3 |
| modular-250 | 30 | auto | 0.254 | 19.27 | (707, 37, 640) | (0, 0, 0) | optimal:3 |
| modular-250 | 30 | clingo | 1.490 | 104.34 | (707, 37, 640) | (0, 0, 0) | optimal:3 |
| modular-250 | 30 | rc2 | 30.042 | 578.72 | — | — | timeout:3 |
| modular-4000 | 1 | pubgrub | 1.010 | 142.48 | — | — | timeout:3 |
| modular-4000 | 1 | resolvo | 0.858 | 125.23 | (90544, 366, 0) | (79982, -203, -10295) | feasible:2, timeout:1 |
| modular-4000 | 1 | exact | 1.004 | 48.98 | — | — | timeout:3 |
| modular-4000 | 1 | hybrid | 1.010 | 142.48 | — | — | timeout:3 |
| modular-4000 | 1 | auto | 1.010 | 142.36 | — | — | timeout:3 |
| modular-4000 | 1 | clingo | 1.007 | 97.89 | — | — | timeout:3 |
| modular-4000 | 1 | rc2 | 1.007 | 98.02 | — | — | timeout:3 |
| modular-4000 | 5 | pubgrub | 1.719 | 165.23 | (145929, 317, 1568) | (135367, -252, -8727) | feasible:3 |
| modular-4000 | 5 | resolvo | 0.889 | 125.86 | (90544, 366, 0) | (79982, -203, -10295) | feasible:3 |
| modular-4000 | 5 | exact | 5.017 | 248.48 | — | — | timeout:3 |
| modular-4000 | 5 | hybrid | 3.663 | 175.99 | (59476, 414, 1889) | (48914, -155, -8406) | feasible:3 |
| modular-4000 | 5 | auto | 5.013 | 165.24 | (145929, 317, 1568) | (135367, -252, -8727) | fallback:3 |
| modular-4000 | 5 | clingo | 5.035 | 606.16 | — | — | timeout:3 |
| modular-4000 | 5 | rc2 | 5.011 | 150.32 | — | — | timeout:3 |
| modular-4000 | 30 | pubgrub | 1.797 | 165.24 | (145929, 317, 1568) | (135367, -252, -8727) | feasible:3 |
| modular-4000 | 30 | resolvo | 0.986 | 125.36 | (90544, 366, 0) | (79982, -203, -10295) | feasible:3 |
| modular-4000 | 30 | exact | 30.438 | 7365.38 | — | — | timeout:3 |
| modular-4000 | 30 | hybrid | 6.303 | 179.86 | (17021, 516, 7148) | (6459, -53, -3147) | feasible:3 |
| modular-4000 | 30 | auto | 11.694 | 177.24 | (10562, 569, 10295) | (0, 0, 0) | optimal:3 |
| modular-4000 | 30 | clingo | 30.099 | 1146.66 | — | — | timeout:3 |
| modular-4000 | 30 | rc2 | 30.031 | 355.54 | — | — | timeout:3 |
| conflicts-250 | 1 | pubgrub | 0.172 | 31.34 | (10868, 13, 1750) | (4754, -8, 0) | feasible:3 |
| conflicts-250 | 1 | resolvo | 0.104 | 24.05 | (6114, 21, 1750) | (0, 0, 0) | feasible:3 |
| conflicts-250 | 1 | exact | 1.004 | 41.42 | — | — | timeout:3 |
| conflicts-250 | 1 | hybrid | 0.499 | 32.72 | (6114, 21, 1750) | (0, 0, 0) | feasible:3 |
| conflicts-250 | 1 | auto | 0.622 | 32.97 | (6114, 21, 1750) | (0, 0, 0) | feasible:3 |
| conflicts-250 | 1 | clingo | 1.008 | 116.82 | — | — | timeout:3 |
| conflicts-250 | 1 | rc2 | 0.747 | 35.70 | (6114, 21, 1750) | (0, 0, 0) | optimal:3 |
| conflicts-250 | 5 | pubgrub | 0.164 | 31.35 | (10868, 13, 1750) | (4754, -8, 0) | feasible:3 |
| conflicts-250 | 5 | resolvo | 0.103 | 24.05 | (6114, 21, 1750) | (0, 0, 0) | feasible:3 |
| conflicts-250 | 5 | exact | 5.005 | 44.74 | — | — | timeout:3 |
| conflicts-250 | 5 | hybrid | 1.288 | 32.85 | (6114, 21, 1750) | (0, 0, 0) | feasible:3 |
| conflicts-250 | 5 | auto | 5.005 | 47.09 | (10868, 13, 1750) | (4754, -8, 0) | fallback:3 |
| conflicts-250 | 5 | clingo | 1.350 | 126.59 | (6114, 21, 1750) | (0, 0, 0) | optimal:3 |
| conflicts-250 | 5 | rc2 | 0.751 | 35.72 | (6114, 21, 1750) | (0, 0, 0) | optimal:3 |
| conflicts-250 | 30 | pubgrub | 0.163 | 31.09 | (10868, 13, 1750) | (4754, -8, 0) | feasible:3 |
| conflicts-250 | 30 | resolvo | 0.099 | 24.05 | (6114, 21, 1750) | (0, 0, 0) | feasible:3 |
| conflicts-250 | 30 | exact | 7.127 | 44.96 | — | — | error:3 |
| conflicts-250 | 30 | hybrid | 1.247 | 32.85 | (6114, 21, 1750) | (0, 0, 0) | feasible:3 |
| conflicts-250 | 30 | auto | 7.503 | 47.60 | (10868, 13, 1750) | (4754, -8, 0) | fallback:3 |
| conflicts-250 | 30 | clingo | 1.320 | 126.44 | (6114, 21, 1750) | (0, 0, 0) | optimal:3 |
| conflicts-250 | 30 | rc2 | 0.739 | 35.68 | (6114, 21, 1750) | (0, 0, 0) | optimal:3 |
| conflicts-4000 | 1 | pubgrub | 1.019 | 255.39 | — | — | timeout:3 |
| conflicts-4000 | 1 | resolvo | 1.016 | 237.01 | — | — | timeout:3 |
| conflicts-4000 | 1 | exact | 1.005 | 50.76 | — | — | timeout:3 |
| conflicts-4000 | 1 | hybrid | 1.018 | 255.39 | — | — | timeout:3 |
| conflicts-4000 | 1 | auto | 1.018 | 255.13 | — | — | timeout:3 |
| conflicts-4000 | 1 | clingo | 1.011 | 139.03 | — | — | timeout:3 |
| conflicts-4000 | 1 | rc2 | 1.011 | 138.99 | — | — | timeout:3 |
| conflicts-4000 | 5 | pubgrub | 4.173 | 391.13 | (166315, 210, 28000) | (74450, -135, 0) | feasible:3 |
| conflicts-4000 | 5 | resolvo | 2.206 | 319.63 | (91865, 345, 28000) | (0, 0, 0) | feasible:3 |
| conflicts-4000 | 5 | exact | 5.015 | 172.51 | — | — | timeout:3 |
| conflicts-4000 | 5 | hybrid | 5.028 | 391.26 | (166315, 210, 28000) | (74450, -135, 0) | fallback:3 |
| conflicts-4000 | 5 | auto | 5.027 | 391.26 | (166315, 210, 28000) | (74450, -135, 0) | fallback:3 |
| conflicts-4000 | 5 | clingo | 5.014 | 162.36 | — | — | timeout:3 |
| conflicts-4000 | 5 | rc2 | 5.013 | 162.36 | — | — | timeout:3 |
| conflicts-4000 | 30 | pubgrub | 4.209 | 391.26 | (166315, 210, 28000) | (74450, -135, 0) | feasible:3 |
| conflicts-4000 | 30 | resolvo | 2.303 | 319.39 | (91865, 345, 28000) | (0, 0, 0) | feasible:3 |
| conflicts-4000 | 30 | exact | 30.047 | 552.66 | — | — | timeout:3 |
| conflicts-4000 | 30 | hybrid | 14.561 | 391.26 | (91865, 345, 28000) | (0, 0, 0) | feasible:3 |
| conflicts-4000 | 30 | auto | 25.422 | 395.56 | (91865, 345, 28000) | (0, 0, 0) | feasible:3 |
| conflicts-4000 | 30 | clingo | 30.135 | 1612.07 | — | — | timeout:3 |
| conflicts-4000 | 30 | rc2 | 15.490 | 186.12 | (91865, 345, 28000) | (0, 0, 0) | optimal:3 |
| vcpkg-1000 | 1 | pubgrub | 0.240 | 31.04 | (35967, 101, 529) | (30549, 2, -927) | feasible:3 |
| vcpkg-1000 | 1 | resolvo | 0.147 | 22.63 | (23662, 100, 0) | (18244, 1, -1456) | feasible:3 |
| vcpkg-1000 | 1 | exact | 1.002 | 17.50 | — | — | timeout:3 |
| vcpkg-1000 | 1 | hybrid | 0.398 | 33.79 | (19133, 101, 152) | (13715, 2, -1304) | feasible:3 |
| vcpkg-1000 | 1 | auto | 1.003 | 31.41 | (35967, 101, 529) | (30549, 2, -927) | fallback:3 |
| vcpkg-1000 | 1 | clingo | 1.008 | 116.21 | (5418, 99, 1930) | (0, 0, 474) | timeout:3 |
| vcpkg-1000 | 1 | rc2 | 1.006 | 73.75 | — | — | timeout:3 |
| vcpkg-1000 | 5 | pubgrub | 0.223 | 31.03 | (35967, 101, 529) | (30549, 2, -927) | feasible:3 |
| vcpkg-1000 | 5 | resolvo | 0.119 | 22.63 | (23662, 100, 0) | (18244, 1, -1456) | feasible:3 |
| vcpkg-1000 | 5 | exact | 1.770 | 34.75 | (5418, 99, 1456) | (0, 0, 0) | optimal:3 |
| vcpkg-1000 | 5 | hybrid | 0.645 | 34.04 | (10045, 104, 673) | (4627, 5, -783) | feasible:3 |
| vcpkg-1000 | 5 | auto | 3.667 | 35.91 | (5418, 99, 1456) | (0, 0, 0) | optimal:3 |
| vcpkg-1000 | 5 | clingo | 1.123 | 116.84 | (5418, 99, 1456) | (0, 0, 0) | optimal:3 |
| vcpkg-1000 | 5 | rc2 | 1.247 | 85.07 | (5418, 99, 1456) | (0, 0, 0) | optimal:3 |
| vcpkg-1000 | 30 | pubgrub | 0.214 | 30.91 | (35967, 101, 529) | (30549, 2, -927) | feasible:3 |
| vcpkg-1000 | 30 | resolvo | 0.108 | 22.63 | (23662, 100, 0) | (18244, 1, -1456) | feasible:3 |
| vcpkg-1000 | 30 | exact | 1.659 | 34.76 | (5418, 99, 1456) | (0, 0, 0) | optimal:3 |
| vcpkg-1000 | 30 | hybrid | 1.338 | 34.16 | (5504, 100, 1397) | (86, 1, -59) | feasible:3 |
| vcpkg-1000 | 30 | auto | 3.464 | 35.91 | (5418, 99, 1456) | (0, 0, 0) | optimal:3 |
| vcpkg-1000 | 30 | clingo | 1.084 | 116.93 | (5418, 99, 1456) | (0, 0, 0) | optimal:3 |
| vcpkg-1000 | 30 | rc2 | 1.229 | 85.00 | (5418, 99, 1456) | (0, 0, 0) | optimal:3 |
| spack-1000 | 1 | pubgrub | 0.164 | 24.99 | (35591, 73, 354) | (24127, -3, -454) | feasible:3 |
| spack-1000 | 1 | resolvo | 0.083 | 18.66 | (22254, 73, 13) | (10790, -3, -795) | feasible:3 |
| spack-1000 | 1 | exact | 0.527 | 25.28 | (11464, 76, 808) | (0, 0, 0) | optimal:3 |
| spack-1000 | 1 | hybrid | 0.293 | 26.62 | (19724, 75, 119) | (8260, -1, -689) | feasible:3 |
| spack-1000 | 1 | auto | 1.003 | 25.62 | (35591, 73, 354) | (24127, -3, -454) | fallback:3 |
| spack-1000 | 1 | clingo | 0.455 | 68.57 | (11464, 76, 808) | (0, 0, 0) | optimal:3 |
| spack-1000 | 1 | rc2 | 0.342 | 33.89 | (11464, 76, 808) | (0, 0, 0) | optimal:3 |
| spack-1000 | 5 | pubgrub | 0.167 | 24.87 | (35591, 73, 354) | (24127, -3, -454) | feasible:3 |
| spack-1000 | 5 | resolvo | 0.084 | 18.66 | (22254, 73, 13) | (10790, -3, -795) | feasible:3 |
| spack-1000 | 5 | exact | 0.525 | 25.29 | (11464, 76, 808) | (0, 0, 0) | optimal:3 |
| spack-1000 | 5 | hybrid | 0.381 | 26.62 | (14574, 81, 401) | (3110, 5, -407) | feasible:3 |
| spack-1000 | 5 | auto | 1.196 | 25.75 | (11464, 76, 808) | (0, 0, 0) | optimal:3 |
| spack-1000 | 5 | clingo | 0.460 | 68.57 | (11464, 76, 808) | (0, 0, 0) | optimal:3 |
| spack-1000 | 5 | rc2 | 0.345 | 34.00 | (11464, 76, 808) | (0, 0, 0) | optimal:3 |
| spack-1000 | 30 | pubgrub | 0.165 | 24.88 | (35591, 73, 354) | (24127, -3, -454) | feasible:3 |
| spack-1000 | 30 | resolvo | 0.082 | 18.66 | (22254, 73, 13) | (10790, -3, -795) | feasible:3 |
| spack-1000 | 30 | exact | 0.526 | 25.41 | (11464, 76, 808) | (0, 0, 0) | optimal:3 |
| spack-1000 | 30 | hybrid | 0.848 | 26.87 | (11464, 76, 808) | (0, 0, 0) | feasible:3 |
| spack-1000 | 30 | auto | 1.181 | 25.87 | (11464, 76, 808) | (0, 0, 0) | optimal:3 |
| spack-1000 | 30 | clingo | 0.452 | 68.57 | (11464, 76, 808) | (0, 0, 0) | optimal:3 |
| spack-1000 | 30 | rc2 | 0.340 | 33.88 | (11464, 76, 808) | (0, 0, 0) | optimal:3 |
