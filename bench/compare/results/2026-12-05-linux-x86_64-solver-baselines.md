# Joint solver baselines

5 repeats, 60 s wall limit; independent exact trials used up to 8 concurrent isolated processes. Times and RSS are medians; objectives are lexicographic median-low among available incumbents.
Bounds shown for timeouts are median-low in their native units. Solve times for externally stopped runs are cutoff estimates. A dash means not measured or no incumbent/proof.
PubGrub, ExactSolver, and LNS rows come from the earlier serial LNS benchmark; their in-process times do not isolate encoding.

The independent exact trials overlapped a build-suite refresh. Treat time comparisons as indicative, not controlled serial speedups.
The 60 s watchdog requests termination; maximum measured wall including scheduling and teardown was 60.660 s.
Resolvo ran serially, newest-first, and did not optimize the joint objective. Its encoding counts candidate releases and requirements.
Spack ran serially and used its native objective with metadata-only cache markers; the shared objective and gap are scored afterward. See also the Spack breakdown.
Spack process errors are counted separately from timeouts below; the raw JSON records their diagnostics.
Cost-guided LNS experiment: guided-lns rows and rows suffixed -serial are new isolated runs, interleaved in a fixed solver order with five repeats per workload and no parallel solver jobs. The original rows are unchanged.
The guided version starts from the newest-first Resolvo lock and picks the least-cost variant for every selected release. It frees high miss-cost centers and their one-hop dependency and dependent neighbors (up to 16 packages), never retries the same free set, and uses the same exact subproblems, fixed boundary, lexicographic acceptance, and budget as existing LNS.
Equal-budget result across 12 workload/budget pairs (lexicographic median-low): 6 wins, 6 losses, 0 ties; kept as a benchmark-only strategy. The seed and neighborhood changed together, so the measurements do not isolate their effects.
In-process SAT experiment: 30 new serial BatSat 0.6.0 runs (RustSAT and rustsat-batsat 0.7.3), compared with previously recorded ExactSolver, guided LNS, and serial Clingo/RC2 samples on the same fixtures. Some trials overlapped ancillary verification on separate CPU cores; these are not controlled speedup measurements.
The SAT model represents one choice per mandatory package release, with each release reduced to its best build variant under the exact and ABI-relaxed cache rules. The optimizer searches dynamic polynomial watchdog PB upper bounds one objective component at a time, fixing each proved level before optimizing the next. The incumbent starts from a 1 s guided-LNS run, whose time counts against every checkpoint and the 60 s watchdog.
The first 4000-package pilots were externally stopped before returning a final result. The ten recorded 4000-package trials flush validated incumbent snapshots and use an external watchdog at 59 s that lets the measuring process reap the solver and record RSS; process wall includes teardown. The 250/1000-package runs returned normally following an in-process interruption near the 60 s limit.
Against guided LNS at the 1 s/5 s checkpoints: 0 wins, 8 losses, 4 ties, 0 unavailable (lexicographic median-low). SAT proved 0/30 optima and did not beat Clingo on time or memory with a proof at 1000 or 4000 packages. The prototype was dropped; only the results are retained.

| Workload | Solver | Encode s | Variables / rows | Solve s | Wall s | RSS MiB | First s | Objective | Proved / timeout | Timeout bound | Gap |
|---|---|---:|---:|---:|---:|---:|---:|---|---:|---|---|
| small / lower-only | pubgrub | — | — | 0.001 | 0.004 | 4.750 | — | (308, 0, 0) | 0 / 0 | — | (283, 0, -9) |
| small / lower-only | exact | — | — | 0.001 | 0.003 | 4.750 | — | (25, 0, 9) | 5 / 0 | — | (0, 0, 0) |
| small / lower-only | lns-5s | — | — | 0.009 | 0.011 | 5.125 | — | (25, 0, 9) | 0 / 0 | — | (0, 0, 0) |
| small / lower-only | clingo | 0.018 | 24 / 53 | 0.004 | 0.165 | 27.625 | 0.001 | (25, 0, 9) | 5 / 0 | — | (0, 0, 0) |
| small / lower-only | rc2 | 0.021 | 24 / 95 | 0.001 | 0.212 | 25.707 | 0.000 | (25, 0, 9) | 5 / 0 | — | (0, 0, 0) |
| small / lower-only | pb-exact | 0.004 | 24 / 50 | 0.001 | 0.120 | 24.961 | 0.000 | (25, 0, 9) | 5 / 0 | — | (0, 0, 0) |
| small / lower-only | z3 | 0.069 | 24 / 50 | 0.031 | 0.325 | 53.828 | 0.003 | (25, 0, 9) | 5 / 0 | — | (0, 0, 0) |
| small / lower-only | cp-sat | 0.460 | 24 / 50 | 0.004 | 0.660 | 93.797 | 0.004 | (25, 0, 9) | 5 / 0 | — | (0, 0, 0) |
| small / lower-only | resolvo | 0.000 | 24 / 42 | 0.000 | 0.003 | 4.750 | 0.000 | (281, 0, 0) | 0 / 0 | — | (256, 0, -9) |
| small / lower-only | spack | 7.352 | — | 4.677 | 18.744 | 765.188 | — | (308, 0, 0) | 0 / 0 | — | (283, 0, -9) |
| small / bounded | pubgrub | — | — | 0.002 | 0.004 | 4.750 | — | (141, 0, 6) | 0 / 0 | — | (116, 0, -3) |
| small / bounded | exact | — | — | 0.001 | 0.003 | 4.750 | — | (25, 0, 9) | 5 / 0 | — | (0, 0, 0) |
| small / bounded | lns-5s | — | — | 0.009 | 0.011 | 5.125 | — | (25, 0, 9) | 0 / 0 | — | (0, 0, 0) |
| small / bounded | clingo | 0.025 | 24 / 53 | 0.002 | 0.191 | 27.625 | 0.001 | (25, 0, 9) | 5 / 0 | — | (0, 0, 0) |
| small / bounded | rc2 | 0.025 | 24 / 95 | 0.001 | 0.184 | 25.703 | 0.000 | (25, 0, 9) | 5 / 0 | — | (0, 0, 0) |
| small / bounded | pb-exact | 0.004 | 24 / 50 | 0.001 | 0.167 | 24.957 | 0.000 | (25, 0, 9) | 5 / 0 | — | (0, 0, 0) |
| small / bounded | z3 | 0.069 | 24 / 50 | 0.026 | 0.253 | 53.887 | 0.003 | (25, 0, 9) | 5 / 0 | — | (0, 0, 0) |
| small / bounded | cp-sat | 0.486 | 24 / 50 | 0.004 | 0.730 | 94.023 | 0.003 | (25, 0, 9) | 5 / 0 | — | (0, 0, 0) |
| small / bounded | resolvo | 0.000 | 24 / 42 | 0.000 | 0.003 | 4.750 | 0.000 | (232, 0, 3) | 0 / 0 | — | (207, 0, -6) |
| small / bounded | spack | 7.250 | — | 5.302 | 18.968 | 791.387 | — | (259, 0, 3) | 0 / 0 | — | (234, 0, -6) |
| medium / lower-only | pubgrub | — | — | 0.005 | 0.007 | 5.125 | — | (537, 2, 14) | 0 / 0 | — | (484, 0, -41) |
| medium / lower-only | exact | — | — | 0.003 | 0.005 | 5.625 | — | (53, 2, 55) | 5 / 0 | — | (0, 0, 0) |
| medium / lower-only | lns-5s | — | — | 0.056 | 0.059 | 6.000 | — | (53, 2, 55) | 0 / 0 | — | (0, 0, 0) |
| medium / lower-only | clingo | 0.047 | 120 / 255 | 0.004 | 0.240 | 29.203 | 0.002 | (53, 2, 55) | 5 / 0 | — | (0, 0, 0) |
| medium / lower-only | rc2 | 0.022 | 120 / 608 | 0.005 | 0.193 | 26.031 | 0.004 | (53, 2, 55) | 5 / 0 | — | (0, 0, 0) |
| medium / lower-only | pb-exact | 0.015 | 120 / 252 | 0.003 | 0.202 | 25.051 | 0.001 | (53, 2, 55) | 5 / 0 | — | (0, 0, 0) |
| medium / lower-only | z3 | 0.165 | 120 / 252 | 0.361 | 0.628 | 56.984 | 0.006 | (53, 2, 55) | 5 / 0 | — | (0, 0, 0) |
| medium / lower-only | cp-sat | 0.459 | 120 / 252 | 0.016 | 0.705 | 96.129 | 0.009 | (53, 2, 55) | 5 / 0 | — | (0, 0, 0) |
| medium / lower-only | resolvo | 0.000 | 120 / 228 | 0.000 | 0.005 | 5.125 | 0.000 | (611, 3, 0) | 0 / 0 | — | (558, 1, -55) |
| medium / lower-only | spack | 7.815 | — | 5.472 | 20.981 | 824.441 | — | (1116, 2, 0) | 0 / 0 | — | (1063, 0, -55) |
| medium / bounded | pubgrub | — | — | 0.005 | 0.007 | 5.250 | — | (719, 1, 16) | 0 / 0 | — | (666, -1, -39) |
| medium / bounded | exact | — | — | 0.003 | 0.005 | 5.500 | — | (53, 2, 55) | 5 / 0 | — | (0, 0, 0) |
| medium / bounded | lns-5s | — | — | 0.056 | 0.059 | 6.000 | — | (53, 2, 55) | 0 / 0 | — | (0, 0, 0) |
| medium / bounded | clingo | 0.030 | 120 / 255 | 0.004 | 0.218 | 29.203 | 0.002 | (53, 2, 55) | 5 / 0 | — | (0, 0, 0) |
| medium / bounded | rc2 | 0.015 | 120 / 608 | 0.004 | 0.183 | 26.219 | 0.004 | (53, 2, 55) | 5 / 0 | — | (0, 0, 0) |
| medium / bounded | pb-exact | 0.009 | 120 / 252 | 0.004 | 0.174 | 25.125 | 0.001 | (53, 2, 55) | 5 / 0 | — | (0, 0, 0) |
| medium / bounded | z3 | 0.129 | 120 / 252 | 0.230 | 0.563 | 56.605 | 0.006 | (53, 2, 55) | 5 / 0 | — | (0, 0, 0) |
| medium / bounded | cp-sat | 0.460 | 120 / 252 | 0.017 | 0.664 | 96.117 | 0.009 | (53, 2, 55) | 5 / 0 | — | (0, 0, 0) |
| medium / bounded | resolvo | 0.000 | 120 / 228 | 0.000 | 0.004 | 5.125 | 0.000 | (729, 2, 4) | 0 / 0 | — | (676, 0, -51) |
| medium / bounded | spack | 7.848 | — | 5.829 | 21.590 | 849.746 | — | (1270, 1, 4) | 0 / 0 | — | (1217, -1, -51) |
| large / lower-only | pubgrub | — | — | 0.015 | 0.018 | 6.625 | — | (2707, 3, 48) | 0 / 0 | — | (2628, -7, -173) |
| large / lower-only | exact | — | — | 0.018 | 0.021 | 8.125 | — | (79, 10, 221) | 5 / 0 | — | (0, 0, 0) |
| large / lower-only | lns-5s | — | — | 0.178 | 0.182 | 7.500 | — | (101, 7, 145) | 0 / 0 | — | (22, -3, -76) |
| large / lower-only | clingo | 0.147 | 512 / 1070 | 0.021 | 0.287 | 38.742 | 0.004 | (79, 10, 221) | 5 / 0 | — | (0, 0, 0) |
| large / lower-only | rc2 | 0.036 | 512 / 3358 | 0.025 | 0.230 | 29.961 | 0.021 | (79, 10, 221) | 5 / 0 | — | (0, 0, 0) |
| large / lower-only | pb-exact | 0.040 | 512 / 1067 | 0.522 | 0.694 | 36.625 | 0.004 | (79, 10, 221) | 5 / 0 | — | (0, 0, 0) |
| large / lower-only | z3 | 0.405 | 512 / 1067 | 2.373 | 2.898 | 76.180 | 0.020 | (79, 10, 221) | 5 / 0 | — | (0, 0, 0) |
| large / lower-only | cp-sat | 0.436 | 512 / 1067 | 0.362 | 1.060 | 99.660 | 0.031 | (79, 10, 221) | 5 / 0 | — | (0, 0, 0) |
| large / lower-only | resolvo | 0.000 | 512 / 1003 | 0.001 | 0.010 | 6.250 | 0.001 | (1662, 5, 0) | 0 / 0 | — | (1583, -5, -221) |
| large / lower-only | spack | 9.222 | — | 8.985 | 27.851 | 932.277 | — | (2696, 2, 0) | 0 / 0 | — | (2617, -8, -221) |
| large / bounded | pubgrub | — | — | 0.015 | 0.019 | 6.594 | — | (2541, 3, 53) | 0 / 0 | — | (2462, -7, -169) |
| large / bounded | exact | — | — | 0.019 | 0.023 | 8.125 | — | (79, 10, 222) | 5 / 0 | — | (0, 0, 0) |
| large / bounded | lns-5s | — | — | 0.193 | 0.198 | 7.594 | — | (101, 7, 148) | 0 / 0 | — | (22, -3, -74) |
| large / bounded | clingo | 0.081 | 512 / 1070 | 0.020 | 0.289 | 38.848 | 0.005 | (79, 10, 222) | 5 / 0 | — | (0, 0, 0) |
| large / bounded | rc2 | 0.035 | 512 / 3358 | 0.025 | 0.220 | 29.941 | 0.021 | (79, 10, 222) | 5 / 0 | — | (0, 0, 0) |
| large / bounded | pb-exact | 0.041 | 512 / 1067 | 0.606 | 0.813 | 38.500 | 0.003 | (79, 10, 222) | 5 / 0 | — | (0, 0, 0) |
| large / bounded | z3 | 0.392 | 512 / 1067 | 1.669 | 2.180 | 71.051 | 0.020 | (79, 10, 222) | 5 / 0 | — | (0, 0, 0) |
| large / bounded | cp-sat | 0.444 | 512 / 1067 | 0.217 | 0.934 | 99.438 | 0.032 | (79, 10, 222) | 5 / 0 | — | (0, 0, 0) |
| large / bounded | resolvo | 0.000 | 512 / 1003 | 0.001 | 0.010 | 6.250 | 0.001 | (1654, 5, 6) | 0 / 0 | — | (1575, -5, -216) |
| large / bounded | spack | 9.031 | — | 9.420 | 27.956 | 955.359 | — | (2607, 2, 7) | 0 / 0 | — | (2528, -8, -215) |
| 250 / lower-only | pubgrub | — | — | 0.061 | 0.069 | 12.441 | — | (8447, 20, 145) | 0 / 0 | — | (8174, -6, -594) |
| 250 / lower-only | exact | — | — | 0.337 | 0.347 | 26.508 | — | (273, 26, 739) | 5 / 0 | — | (0, 0, 0) |
| 250 / lower-only | lns-5s | — | — | 1.071 | 1.079 | 13.191 | — | (311, 27, 588) | 0 / 0 | — | (38, 1, -151) |
| 250 / lower-only | clingo | 0.411 | 2000 / 4232 | 2.623 | 3.181 | 91.086 | 0.564 | (273, 26, 739) | 5 / 0 | — | (0, 0, 0) |
| 250 / lower-only | rc2 | 0.109 | 2000 / 13169 | 0.342 | 0.581 | 57.961 | 0.316 | (273, 26, 739) | 5 / 0 | — | (0, 0, 0) |
| 250 / lower-only | pb-exact | 0.158 | 2000 / 4229 | 59.832 | 60.027 | 218.531 | 0.020 | (5591, 23, 836) | 0 / 5 | 14943041 weighted | (5318, -3, 97) |
| 250 / lower-only | z3 | 1.264 | 2000 / 4229 | 58.042 | 59.464 | 308.102 | 0.081 | (273, 26, 742) | 0 / 5 | 273 compile_cost | (0, 0, 3) |
| 250 / lower-only | cp-sat | 0.550 | 2000 / 4229 | 58.715 | 59.525 | 133.465 | 0.135 | (979, 19, 640) | 0 / 5 | 34735180 weighted | (706, -7, -99) |
| 250 / lower-only | resolvo | 0.001 | 2000 / 3979 | 0.004 | 0.033 | 10.273 | 0.004 | (5246, 27, 0) | 0 / 0 | — | (4973, 1, -739) |
| 250 / lower-only | spack | 15.593 | — | 13.251 | 58.524 | 1493.699 | — | (9221, 14, 0) | 0 / 1 | — | (8948, -12, -739) |
| 250 / lower-only | lns-1s-serial | — | — | 0.902 | 0.910 | 13.953 | — | (311, 27, 588) | 0 / 0 | — | (38, 1, -151) |
| 250 / lower-only | guided-lns-1s | — | — | 0.499 | 0.508 | 11.621 | — | (357, 24, 572) | 0 / 0 | — | (84, -2, -167) |
| 250 / lower-only | lns-5s-serial | — | — | 1.656 | 1.664 | 13.953 | — | (311, 27, 588) | 0 / 0 | — | (38, 1, -151) |
| 250 / lower-only | guided-lns-5s | — | — | 0.501 | 0.510 | 11.777 | — | (357, 24, 572) | 0 / 0 | — | (84, -2, -167) |
| 250 / lower-only | clingo-serial | 0.303 | 2000 / 4232 | 2.092 | 2.505 | 91.648 | 0.422 | (273, 26, 739) | 5 / 0 | — | (0, 0, 0) |
| 250 / lower-only | rc2-serial | 0.105 | 2000 / 13169 | 0.291 | 0.504 | 58.395 | 0.268 | (273, 26, 739) | 5 / 0 | — | (0, 0, 0) |
| 250 / lower-only | sat-batsat | 0.022 | 15942 / 240628 | 58.951 | 59.516 | 79.660 | 0.527 | (357, 24, 572) | 0 / 5 | — | (84, -2, -167) |
| 250 / bounded | pubgrub | — | — | 0.060 | 0.067 | 12.461 | — | (8333, 21, 156) | 0 / 0 | — | (8060, -5, -583) |
| 250 / bounded | exact | — | — | 0.328 | 0.336 | 26.508 | — | (273, 26, 739) | 5 / 0 | — | (0, 0, 0) |
| 250 / bounded | lns-5s | — | — | 1.109 | 1.117 | 13.211 | — | (311, 27, 588) | 0 / 0 | — | (38, 1, -151) |
| 250 / bounded | clingo | 0.442 | 2000 / 4232 | 1.980 | 2.471 | 91.066 | 0.529 | (273, 26, 739) | 5 / 0 | — | (0, 0, 0) |
| 250 / bounded | rc2 | 0.134 | 2000 / 13169 | 0.336 | 0.608 | 57.137 | 0.293 | (273, 26, 739) | 5 / 0 | — | (0, 0, 0) |
| 250 / bounded | pb-exact | 0.152 | 2000 / 4229 | 59.239 | 59.579 | 227.512 | 0.018 | (926, 27, 757) | 0 / 5 | 14943041 weighted | (653, 1, 18) |
| 250 / bounded | z3 | 1.333 | 2000 / 4229 | 37.638 | 39.060 | 244.426 | 0.077 | (273, 26, 739) | 5 / 0 | — | (0, 0, 0) |
| 250 / bounded | cp-sat | 0.626 | 2000 / 4229 | 58.639 | 59.493 | 134.176 | 0.153 | (891, 22, 508) | 0 / 5 | 34735189 weighted | (618, -4, -231) |
| 250 / bounded | resolvo | 0.001 | 2000 / 3979 | 0.004 | 0.034 | 10.648 | 0.004 | (5157, 28, 6) | 0 / 0 | — | (4884, 2, -733) |
| 250 / bounded | spack | — | — | — | 60.091 | 1507.535 | — | — | 0 / 5 | — | — |
| 250 / bounded | lns-1s-serial | — | — | 0.902 | 0.911 | 13.848 | — | (311, 27, 588) | 0 / 0 | — | (38, 1, -151) |
| 250 / bounded | guided-lns-1s | — | — | 0.498 | 0.507 | 11.777 | — | (339, 24, 571) | 0 / 0 | — | (66, -2, -168) |
| 250 / bounded | lns-5s-serial | — | — | 1.659 | 1.667 | 13.852 | — | (311, 27, 588) | 0 / 0 | — | (38, 1, -151) |
| 250 / bounded | guided-lns-5s | — | — | 0.497 | 0.506 | 11.898 | — | (339, 24, 571) | 0 / 0 | — | (66, -2, -168) |
| 250 / bounded | clingo-serial | 0.304 | 2000 / 4232 | 1.496 | 1.911 | 91.645 | 0.357 | (273, 26, 739) | 5 / 0 | — | (0, 0, 0) |
| 250 / bounded | rc2-serial | 0.105 | 2000 / 13169 | 0.284 | 0.498 | 57.520 | 0.261 | (273, 26, 739) | 5 / 0 | — | (0, 0, 0) |
| 250 / bounded | sat-batsat | 0.022 | 16753 / 289908 | 58.972 | 59.514 | 82.645 | 0.506 | (339, 24, 571) | 0 / 5 | — | (66, -2, -168) |
| 1000 / lower-only | pubgrub | — | — | 0.273 | 0.296 | 35.922 | — | (36738, 83, 678) | 0 / 0 | — | (35585, -43, -2265) |
| 1000 / lower-only | exact | — | — | 7.151 | 7.177 | 61.734 | — | (1153, 126, 2943) | 5 / 0 | — | (0, 0, 0) |
| 1000 / lower-only | lns-5s | — | — | 4.763 | 4.789 | 37.297 | — | (1612, 123, 2385) | 0 / 0 | — | (459, -3, -558) |
| 1000 / lower-only | clingo | 2.662 | 8000 / 16982 | 0.607 | 3.357 | 208.516 | 0.317 | (1153, 126, 2943) | 5 / 0 | — | (0, 0, 0) |
| 1000 / lower-only | rc2 | 0.775 | 8000 / 52744 | 3.544 | 4.442 | 105.906 | 3.449 | (1153, 126, 2943) | 5 / 0 | — | (0, 0, 0) |
| 1000 / lower-only | pb-exact | 0.935 | 8000 / 16979 | 58.919 | 60.049 | 632.652 | 0.165 | (21517, 80, 3489) | 0 / 5 | 728832111 weighted | (20364, -46, 546) |
| 1000 / lower-only | z3 | 6.397 | 8000 / 16979 | 52.977 | 59.636 | 268.773 | 0.488 | (4646, 167, 3338) | 0 / 5 | 398 compile_cost | (3493, 41, 395) |
| 1000 / lower-only | cp-sat | 2.106 | 8000 / 16979 | 57.176 | 59.792 | 233.941 | 0.937 | (7280, 90, 3034) | 0 / 5 | 3518473262 weighted | (6127, -36, 91) |
| 1000 / lower-only | resolvo | 0.005 | 8000 / 15979 | 0.017 | 0.135 | 28.500 | 0.017 | (23247, 97, 0) | 0 / 0 | — | (22094, -29, -2943) |
| 1000 / lower-only | spack | — | — | — | 13.091 | 277.375 | — | — | 0 / 0 | — | — |
| 1000 / lower-only | lns-1s-serial | — | — | 0.913 | 0.939 | 37.191 | — | (3623, 120, 1870) | 0 / 0 | — | (2470, -6, -1073) |
| 1000 / lower-only | guided-lns-1s | — | — | 0.907 | 0.933 | 29.746 | — | (2961, 118, 1871) | 0 / 0 | — | (1808, -8, -1072) |
| 1000 / lower-only | lns-5s-serial | — | — | 4.762 | 4.789 | 37.691 | — | (1612, 123, 2385) | 0 / 0 | — | (459, -3, -558) |
| 1000 / lower-only | guided-lns-5s | — | — | 2.070 | 2.097 | 29.746 | — | (1951, 113, 2336) | 0 / 0 | — | (798, -13, -607) |
| 1000 / lower-only | clingo-serial | 1.697 | 8000 / 16982 | 0.354 | 2.173 | 209.055 | 0.188 | (1153, 126, 2943) | 5 / 0 | — | (0, 0, 0) |
| 1000 / lower-only | rc2-serial | 0.404 | 8000 / 52744 | 2.073 | 2.593 | 106.492 | 1.994 | (1153, 126, 2943) | 5 / 0 | — | (0, 0, 0) |
| 1000 / lower-only | sat-batsat | 0.094 | 86838 / 5896503 | 58.501 | 59.566 | 329.258 | 0.907 | (2991, 119, 1854) | 0 / 5 | — | (1838, -7, -1089) |
| 1000 / bounded | pubgrub | — | — | 0.266 | 0.289 | 35.957 | — | (36738, 83, 678) | 0 / 0 | — | (35585, -43, -2265) |
| 1000 / bounded | exact | — | — | 7.533 | 7.562 | 61.109 | — | (1153, 126, 2943) | 5 / 0 | — | (0, 0, 0) |
| 1000 / bounded | lns-5s | — | — | 4.594 | 4.619 | 36.707 | — | (1612, 123, 2385) | 0 / 0 | — | (459, -3, -558) |
| 1000 / bounded | clingo | 2.448 | 8000 / 16982 | 0.524 | 3.084 | 208.750 | 0.246 | (1153, 126, 2943) | 5 / 0 | — | (0, 0, 0) |
| 1000 / bounded | rc2 | 0.438 | 8000 / 52744 | 2.685 | 3.272 | 105.941 | 2.592 | (1153, 126, 2943) | 5 / 0 | — | (0, 0, 0) |
| 1000 / bounded | pb-exact | 0.725 | 8000 / 16979 | 58.704 | 59.588 | 621.715 | 0.116 | (16564, 112, 3496) | 0 / 5 | 728832111 weighted | (15411, -14, 553) |
| 1000 / bounded | z3 | 5.916 | 8000 / 16979 | 53.401 | 59.583 | 285.344 | 0.548 | (4549, 163, 3316) | 0 / 5 | 398 compile_cost | (3396, 37, 373) |
| 1000 / bounded | cp-sat | 1.548 | 8000 / 16979 | 57.754 | 59.601 | 266.719 | 1.013 | (7790, 116, 5515) | 0 / 5 | 3518473262 weighted | (6637, -10, 2572) |
| 1000 / bounded | resolvo | 0.005 | 8000 / 15979 | 0.017 | 0.134 | 28.500 | 0.017 | (23290, 97, 5) | 0 / 0 | — | (22137, -29, -2938) |
| 1000 / bounded | spack | — | — | — | 13.255 | 277.375 | — | — | 0 / 0 | — | — |
| 1000 / bounded | lns-1s-serial | — | — | 0.913 | 0.939 | 37.219 | — | (3567, 119, 1880) | 0 / 0 | — | (2414, -7, -1063) |
| 1000 / bounded | guided-lns-1s | — | — | 0.908 | 0.935 | 29.625 | — | (2922, 117, 1883) | 0 / 0 | — | (1769, -9, -1060) |
| 1000 / bounded | lns-5s-serial | — | — | 4.763 | 4.789 | 37.719 | — | (1612, 123, 2385) | 0 / 0 | — | (459, -3, -558) |
| 1000 / bounded | guided-lns-5s | — | — | 2.089 | 2.116 | 29.750 | — | (1951, 113, 2336) | 0 / 0 | — | (798, -13, -607) |
| 1000 / bounded | clingo-serial | 1.713 | 8000 / 16982 | 0.369 | 2.189 | 209.055 | 0.197 | (1153, 126, 2943) | 5 / 0 | — | (0, 0, 0) |
| 1000 / bounded | rc2-serial | 0.400 | 8000 / 52744 | 2.042 | 2.561 | 106.570 | 1.967 | (1153, 126, 2943) | 5 / 0 | — | (0, 0, 0) |
| 1000 / bounded | sat-batsat | 0.096 | 86838 / 5896503 | 58.499 | 59.569 | 328.379 | 0.907 | (3002, 116, 1863) | 0 / 5 | — | (1849, -10, -1080) |
| 4000 / lower-only | pubgrub | — | — | 1.354 | 1.447 | 128.336 | — | (140904, 340, 2507) | 0 / 0 | — | (136445, -124, -8604) |
| 4000 / lower-only | exact | — | — | — | 60.000 | — | — | — | 0 / 5 | — | — |
| 4000 / lower-only | lns-5s | — | — | 4.818 | 4.912 | 129.465 | — | (10747, 410, 7750) | 0 / 0 | — | (6288, -54, -3361) |
| 4000 / lower-only | clingo | 20.129 | 32000 / 67982 | 7.823 | 29.345 | 754.484 | 6.084 | (4459, 464, 11111) | 5 / 0 | — | (0, 0, 0) |
| 4000 / lower-only | rc2 | 1.973 | 32000 / 211032 | 56.278 | 59.040 | 328.695 | 54.342 | (4459, 464, 11111) | 4 / 1 | 498555295914 weighted | (0, 0, 0) |
| 4000 / lower-only | pb-exact | 3.046 | 32000 / 67979 | 56.954 | 60.075 | 829.637 | 0.365 | (91578, 352, 12040) | 0 / 5 | 32713344350 weighted | (87119, -112, 929) |
| 4000 / lower-only | z3 | 21.748 | 32000 / 67979 | 38.252 | 60.048 | 515.242 | 2.512 | (68839, 372, 12993) | 0 / 5 | 0 compile_cost | (64380, -92, 1882) |
| 4000 / lower-only | cp-sat | 4.469 | 32000 / 67979 | 54.897 | 59.742 | 395.516 | — | — | 0 / 5 | 203455944009 weighted | — |
| 4000 / lower-only | resolvo | 0.026 | 32000 / 63979 | 0.081 | 0.579 | 99.879 | 0.081 | (92852, 335, 0) | 0 / 0 | — | (88393, -129, -11111) |
| 4000 / lower-only | spack | — | — | — | 18.174 | 346.699 | — | — | 0 / 0 | — | — |
| 4000 / lower-only | lns-1s-serial | — | — | 1.223 | 1.319 | 128.852 | — | (140904, 340, 2507) | 0 / 0 | — | (136445, -124, -8604) |
| 4000 / lower-only | guided-lns-1s | — | — | 0.930 | 1.046 | 100.883 | — | (71827, 339, 1123) | 0 / 0 | — | (67368, -125, -9988) |
| 4000 / lower-only | lns-5s-serial | — | — | 4.833 | 4.941 | 130.102 | — | (14757, 389, 7046) | 0 / 0 | — | (10298, -75, -4065) |
| 4000 / lower-only | guided-lns-5s | — | — | 4.786 | 4.909 | 101.508 | — | (12554, 389, 6873) | 0 / 0 | — | (8095, -75, -4238) |
| 4000 / lower-only | clingo-serial | 17.138 | 32000 / 67982 | 4.410 | 21.709 | 758.684 | 2.906 | (4459, 464, 11111) | 5 / 0 | — | (0, 0, 0) |
| 4000 / lower-only | rc2-serial | 1.685 | 32000 / 211032 | 31.173 | 33.077 | 329.605 | 30.822 | (4459, 464, 11111) | 5 / 0 | — | (0, 0, 0) |
| 4000 / lower-only | sat-batsat | — | — | — | 59.557 | 6364.141 | 0.935 | (74892, 337, 955) | 0 / 5 | — | (70433, -127, -10156) |
| 4000 / bounded | pubgrub | — | — | 1.236 | 1.332 | 128.477 | — | (140751, 337, 2545) | 0 / 0 | — | (136277, -128, -8572) |
| 4000 / bounded | exact | — | — | — | 60.000 | — | — | — | 0 / 5 | — | — |
| 4000 / bounded | lns-5s | — | — | 4.825 | 4.928 | 129.352 | — | (10896, 408, 7707) | 0 / 0 | — | (6422, -57, -3410) |
| 4000 / bounded | clingo | 23.509 | 32000 / 67982 | 13.344 | 37.114 | 760.398 | 10.121 | (4474, 465, 11117) | 5 / 0 | — | (0, 0, 0) |
| 4000 / bounded | rc2 | 2.266 | 32000 / 211032 | 57.734 | 60.031 | 293.641 | — | — | 0 / 5 | 499899735947 weighted | — |
| 4000 / bounded | pb-exact | 3.255 | 32000 / 67979 | 56.324 | 60.094 | 829.570 | 0.483 | (92042, 353, 12061) | 0 / 5 | 30808800328 weighted | (87568, -112, 944) |
| 4000 / bounded | z3 | 24.302 | 32000 / 67979 | 35.698 | 59.818 | 515.484 | 2.447 | (92102, 355, 2944) | 0 / 5 | 0 compile_cost | (87628, -110, -8173) |
| 4000 / bounded | cp-sat | 5.703 | 32000 / 67979 | 53.670 | 59.728 | 394.637 | — | — | 0 / 5 | 203455944011 weighted | — |
| 4000 / bounded | resolvo | 0.026 | 32000 / 63979 | 0.083 | 0.588 | 99.883 | 0.083 | (92854, 335, 5) | 0 / 0 | — | (88380, -130, -11112) |
| 4000 / bounded | spack | — | — | — | 17.480 | 346.820 | — | — | 0 / 0 | — | — |
| 4000 / bounded | lns-1s-serial | — | — | 1.251 | 1.356 | 129.000 | — | (140751, 337, 2545) | 0 / 0 | — | (136277, -128, -8572) |
| 4000 / bounded | guided-lns-1s | — | — | 0.933 | 1.044 | 100.883 | — | (71967, 339, 1124) | 0 / 0 | — | (67493, -126, -9993) |
| 4000 / bounded | lns-5s-serial | — | — | 4.834 | 4.938 | 129.754 | — | (14297, 388, 7128) | 0 / 0 | — | (9823, -77, -3989) |
| 4000 / bounded | guided-lns-5s | — | — | 4.787 | 4.914 | 101.383 | — | (11729, 398, 7150) | 0 / 0 | — | (7255, -67, -3967) |
| 4000 / bounded | clingo-serial | 16.866 | 32000 / 67982 | 4.813 | 21.850 | 761.066 | 2.969 | (4474, 465, 11117) | 5 / 0 | — | (0, 0, 0) |
| 4000 / bounded | rc2-serial | 1.693 | 32000 / 211032 | 34.571 | 36.384 | 331.410 | 34.223 | (4474, 465, 11117) | 5 / 0 | — | (0, 0, 0) |
| 4000 / bounded | sat-batsat | — | — | — | 59.524 | 4928.891 | 0.935 | (78767, 340, 731) | 0 / 5 | — | (74293, -125, -10386) |

## Spack breakdown

Native timers and spec counts are medians over completed trials. Builds count non-external, non-reused nodes (including the root, marker misses, and any non-external implicit specs). Reuse counts marker hashes found in the synthetic DB. No actual binaries were built or installed.

| Workload | Completed / attempted | Errors | Setup s | Load s | Ground s | Solve s | Construct specs s | Builds | Reused markers | Marker builds | Implicit specs |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| small / lower-only | 5 / 5 | 0 | 7.352 | 0.652 | 3.510 | 4.677 | 0.903 | 16 | 2 | 6 | 2 |
| small / bounded | 5 / 5 | 0 | 7.250 | 0.606 | 3.520 | 5.302 | 0.903 | 15 | 3 | 5 | 2 |
| medium / lower-only | 5 / 5 | 0 | 7.815 | 0.637 | 3.698 | 5.472 | 1.191 | 44 | 6 | 18 | 2 |
| medium / bounded | 5 / 5 | 0 | 7.848 | 0.684 | 3.662 | 5.829 | 1.196 | 46 | 4 | 20 | 2 |
| large / lower-only | 5 / 5 | 0 | 9.222 | 0.755 | 4.366 | 8.985 | 2.481 | 123 | 7 | 57 | 2 |
| large / bounded | 5 / 5 | 0 | 9.031 | 0.762 | 4.143 | 9.420 | 2.470 | 121 | 9 | 55 | 2 |
| 250 / lower-only | 4 / 5 | 0 | 15.593 | 1.422 | 7.502 | 13.251 | 15.899 | 454.0 | 48.0 | 202.0 | 2.0 |
| 250 / bounded | 0 / 5 | 0 | — | — | — | — | — | — | — | — | — |
| 1000 / lower-only | 0 / 5 | 5 | — | — | — | — | — | — | — | — | — |
| 1000 / bounded | 0 / 5 | 5 | — | — | — | — | — | — | — | — | — |
| 4000 / lower-only | 0 / 1 | 1 | — | — | — | — | — | — | — | — | — |
| 4000 / bounded | 0 / 1 | 1 | — | — | — | — | — | — | — | — | — |

## SAT anytime comparison

Times to proof are medians over proved runs, measured from the same in-process start as the checkpoints, including the guided seed and SAT encoding. The main table reports process wall time and peak RSS. Gaps are against the common Clingo/RC2 proven optimum.

| Workload | SAT at 1 s | Guided LNS at 1 s | SAT at 5 s | Guided LNS at 5 s | SAT final | SAT final gap | SAT proofs | SAT time to proof s |
|---|---|---|---|---|---|---|---:|---:|
| 250 / lower-only | (357, 24, 572) | (357, 24, 572) | (357, 24, 572) | (357, 24, 572) | (357, 24, 572) | (84, -2, -167) | 0/5 | — |
| 250 / bounded | (339, 24, 571) | (339, 24, 571) | (339, 24, 571) | (339, 24, 571) | (339, 24, 571) | (66, -2, -168) | 0/5 | — |
| 1000 / lower-only | (2991, 119, 1854) | (2961, 118, 1871) | (2991, 119, 1854) | (1951, 113, 2336) | (2991, 119, 1854) | (1838, -7, -1089) | 0/5 | — |
| 1000 / bounded | (3002, 116, 1863) | (2922, 117, 1883) | (3002, 116, 1863) | (1951, 113, 2336) | (3002, 116, 1863) | (1849, -10, -1080) | 0/5 | — |
| 4000 / lower-only | (74892, 337, 955) | (71827, 339, 1123) | (74892, 337, 955) | (12554, 389, 6873) | (74892, 337, 955) | (70433, -127, -10156) | 0/5 | — |
| 4000 / bounded | (78767, 340, 731) | (71967, 339, 1124) | (78767, 340, 731) | (11729, 398, 7150) | (78767, 340, 731) | (74293, -125, -10386) | 0/5 | — |

## Dominance presolve comparison

Five fresh serial repeats per cell; order reversed on alternating repeats. All 40 completed ExactSolver proofs (20 per mode) and 30 Clingo proofs matched the prior serial Clingo/RC2 proofs. Both exact modes timed out in all ten 4000-package runs per mode.

The prototype was dropped. It removed only 0.09–1.00% of the full exact MILP variables and did not consistently improve wall time or RSS (no pair of modes improved either by at least 5% in the median and in the same direction in at least four of five repeats). Under equal LNS budgets, it won one median-objective comparison, lost four, and tied seven. The single win was at 4000 lower-only/1 s: 13.0% lower median miss cost, but only three of five paired trials improved; one pair returned the unmodified seed in both modes.

The prototype used the existing effective ABI/cache option for each variant, then the existing lexicographically best variant per release. It did not enumerate cache artifacts and source builds as separate choices. A release could replace another release of the same package only if it met the root constraints, did no worse on any objective component, satisfied every incoming dependency that accepted the removed release, and required only packages and version sets implied by the removed release's dependencies. The prototype fixed singletons only for mandatory packages and propagated their version constraints and the loss of dependency support.

Counts are medians per trial. Before counts include one effective cache/build option per input variant on each reachable release; ExactSolver already folds variants to one objective-minimizing representative per release. Consequently the variables-before count, not the raw candidate count, is the unpresolved MILP size. After candidate counts include fixed choices, whereas after variable counts do not. LNS totals sum completed neighborhoods only, so totals across budgets need not cover the same number of subproblems. Exact timeout wall includes watchdog teardown.

| Workload | Solver | Wall s | RSS MiB | Objective | Gap | Proved / timeout | Candidates before → after | Variables before → after |
|---|---|---:|---:|---|---|---:|---|---|
| 250 / lower-only | exact | 0.376 | 27.527 | (273, 26, 739) | (0, 0, 0) | 5 / 0 | — | — |
| 250 / lower-only | exact-presolve | 0.364 | 30.398 | (273, 26, 739) | (0, 0, 0) | 5 / 0 | 4000 → 1985 | 2000 → 1985 |
| 250 / lower-only | guided-lns-1s | 0.538 | 11.996 | (357, 24, 572) | (84, -2, -167) | 0 / 0 | — | — |
| 250 / lower-only | guided-lns-presolve-1s | 0.548 | 11.621 | (357, 24, 572) | (84, -2, -167) | 0 / 0 | 38652 → 8988 | 19326 → 7840 |
| 250 / lower-only | guided-lns-5s | 0.542 | 12.246 | (357, 24, 572) | (84, -2, -167) | 0 / 0 | — | — |
| 250 / lower-only | guided-lns-presolve-5s | 0.542 | 11.871 | (357, 24, 572) | (84, -2, -167) | 0 / 0 | 38652 → 8988 | 19326 → 7840 |
| 250 / lower-only | clingo | 2.687 | 91.656 | (273, 26, 739) | (0, 0, 0) | 5 / 0 | — | — |
| 250 / bounded | exact | 0.358 | 27.648 | (273, 26, 739) | (0, 0, 0) | 5 / 0 | — | — |
| 250 / bounded | exact-presolve | 0.355 | 28.523 | (273, 26, 739) | (0, 0, 0) | 5 / 0 | 3998 → 1979 | 1999 → 1979 |
| 250 / bounded | guided-lns-1s | 0.546 | 11.629 | (339, 24, 571) | (66, -2, -168) | 0 / 0 | — | — |
| 250 / bounded | guided-lns-presolve-1s | 0.574 | 11.625 | (339, 24, 571) | (66, -2, -168) | 0 / 0 | 38810 → 8987 | 19405 → 7836 |
| 250 / bounded | guided-lns-5s | 0.544 | 12.027 | (339, 24, 571) | (66, -2, -168) | 0 / 0 | — | — |
| 250 / bounded | guided-lns-presolve-5s | 0.535 | 12.125 | (339, 24, 571) | (66, -2, -168) | 0 / 0 | 38810 → 8987 | 19405 → 7836 |
| 250 / bounded | clingo | 2.012 | 91.535 | (273, 26, 739) | (0, 0, 0) | 5 / 0 | — | — |
| 1000 / lower-only | exact | 7.521 | 64.504 | (1153, 126, 2943) | (0, 0, 0) | 5 / 0 | — | — |
| 1000 / lower-only | exact-presolve | 7.464 | 66.875 | (1153, 126, 2943) | (0, 0, 0) | 5 / 0 | 16000 → 7976 | 8000 → 7976 |
| 1000 / lower-only | guided-lns-1s | 0.938 | 29.629 | (3051, 119, 1842) | (1898, -7, -1101) | 0 / 0 | — | — |
| 1000 / lower-only | guided-lns-presolve-1s | 0.939 | 29.754 | (3051, 119, 1842) | (1898, -7, -1101) | 0 / 0 | 52562 → 12656 | 26281 → 10827 |
| 1000 / lower-only | guided-lns-5s | 2.268 | 30.000 | (1951, 113, 2336) | (798, -13, -607) | 0 / 0 | — | — |
| 1000 / lower-only | guided-lns-presolve-5s | 2.223 | 30.125 | (1951, 113, 2336) | (798, -13, -607) | 0 / 0 | 153022 → 35118 | 76511 → 30498 |
| 1000 / lower-only | clingo | 2.395 | 209.004 | (1153, 126, 2943) | (0, 0, 0) | 5 / 0 | — | — |
| 1000 / bounded | exact | 7.253 | 64.375 | (1153, 126, 2943) | (0, 0, 0) | 5 / 0 | — | — |
| 1000 / bounded | exact-presolve | 7.228 | 66.875 | (1153, 126, 2943) | (0, 0, 0) | 5 / 0 | 15998 → 7971 | 7999 → 7970 |
| 1000 / bounded | guided-lns-1s | 0.936 | 29.625 | (2925, 117, 1882) | (1772, -9, -1061) | 0 / 0 | — | — |
| 1000 / bounded | guided-lns-presolve-1s | 0.937 | 29.750 | (3002, 116, 1863) | (1849, -10, -1080) | 0 / 0 | 54770 → 13167 | 27385 → 11253 |
| 1000 / bounded | guided-lns-5s | 2.144 | 30.004 | (1951, 113, 2336) | (798, -13, -607) | 0 / 0 | — | — |
| 1000 / bounded | guided-lns-presolve-5s | 2.287 | 30.129 | (1951, 113, 2336) | (798, -13, -607) | 0 / 0 | 152928 → 35055 | 76464 → 30406 |
| 1000 / bounded | clingo | 2.189 | 209.000 | (1153, 126, 2943) | (0, 0, 0) | 5 / 0 | — | — |
| 4000 / lower-only | exact | 60.018 | 211.758 | — | — | 0 / 5 | — | — |
| 4000 / lower-only | exact-presolve | 60.019 | 222.504 | — | — | 0 / 5 | 64000 → 31972 | 32000 → 31972 |
| 4000 / lower-only | guided-lns-1s | 1.041 | 101.004 | (91491, 336, 61) | (87032, -128, -11050) | 0 / 0 | — | — |
| 4000 / lower-only | guided-lns-presolve-1s | 1.069 | 101.008 | (79623, 338, 690) | (75164, -126, -10421) | 0 / 0 | 5590 → 1517 | 2795 → 1242 |
| 4000 / lower-only | guided-lns-5s | 4.913 | 101.383 | (11746, 397, 7116) | (7287, -67, -3995) | 0 / 0 | — | — |
| 4000 / lower-only | guided-lns-presolve-5s | 4.909 | 101.258 | (11794, 397, 7096) | (7335, -67, -4015) | 0 / 0 | 254394 → 61643 | 127197 → 51656 |
| 4000 / lower-only | clingo | 21.873 | 759.703 | (4459, 464, 11111) | (0, 0, 0) | 5 / 0 | — | — |
| 4000 / bounded | exact | 60.017 | 211.754 | — | — | 0 / 5 | — | — |
| 4000 / bounded | exact-presolve | 60.018 | 222.254 | — | — | 0 / 5 | 63998 → 31969 | 31999 → 31969 |
| 4000 / bounded | guided-lns-1s | 1.048 | 101.008 | (77791, 338, 777) | (73317, -127, -10340) | 0 / 0 | — | — |
| 4000 / bounded | guided-lns-presolve-1s | 1.057 | 101.012 | (78454, 339, 746) | (73980, -126, -10371) | 0 / 0 | 6090 → 1644 | 3045 → 1341 |
| 4000 / bounded | guided-lns-5s | 4.904 | 101.258 | (11771, 397, 7123) | (7297, -68, -3994) | 0 / 0 | — | — |
| 4000 / bounded | guided-lns-presolve-5s | 4.910 | 101.262 | (11846, 396, 7106) | (7372, -69, -4011) | 0 / 0 | 255418 → 61888 | 127709 → 51864 |
| 4000 / bounded | clingo | 21.766 | 761.055 | (4474, 465, 11117) | (0, 0, 0) | 5 / 0 | — | — |
