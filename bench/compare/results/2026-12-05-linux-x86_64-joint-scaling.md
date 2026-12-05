# Exact joint optimization

Linux-first benchmark: Linux-6.8.0-1060-aws-x86_64-with-glibc2.35.
5 measured processes per row; median [min, max]. Objective is (miss cost, ABI relaxations, version distance).
Timeout: 60 seconds per process. Timings and RSS summarize completed trials only.

| Workload | Solver | Solve + plan (ms) | Wall (s) | Peak RSS (MiB) | Objective | Completed |
|---|---|---|---|---|---|---|
| small / lower-only | pubgrub | 1.540 [1.529, 1.638] | 0.008 [0.008, 0.008] | 4.500 [4.500, 4.500] | (308, 0, 0) | 5/5 |
| small / lower-only | exact | 0.745 [0.739, 0.779] | 0.004 [0.003, 0.004] | 4.625 [4.500, 4.625] | (25, 0, 9) | 5/5 |
| small / bounded | pubgrub | 1.641 [1.615, 1.731] | 0.008 [0.008, 0.008] | 4.500 [4.500, 4.625] | (141, 0, 6) | 5/5 |
| small / bounded | exact | 0.737 [0.697, 0.775] | 0.004 [0.003, 0.004] | 4.500 [4.500, 4.625] | (25, 0, 9) | 5/5 |
| medium / lower-only | pubgrub | 4.787 [4.734, 4.847] | 0.008 [0.008, 0.008] | 4.875 [4.875, 5.000] | (537, 2, 14) | 5/5 |
| medium / lower-only | exact | 3.055 [3.001, 3.063] | 0.008 [0.008, 0.008] | 5.375 [5.250, 5.375] | (53, 2, 55) | 5/5 |
| medium / bounded | pubgrub | 4.837 [4.755, 6.337] | 0.008 [0.008, 0.016] | 5.000 [5.000, 5.000] | (719, 1, 16) | 5/5 |
| medium / bounded | exact | 2.970 [2.912, 3.059] | 0.008 [0.008, 0.008] | 5.250 [5.250, 5.375] | (53, 2, 55) | 5/5 |
| large / lower-only | pubgrub | 15.135 [14.777, 15.795] | 0.032 [0.032, 0.032] | 6.500 [6.500, 6.500] | (2707, 3, 48) | 5/5 |
| large / lower-only | exact | 18.638 [17.906, 19.018] | 0.032 [0.032, 0.032] | 7.875 [7.750, 7.875] | (79, 10, 221) | 5/5 |
| large / bounded | pubgrub | 14.991 [14.652, 15.246] | 0.032 [0.032, 0.032] | 6.332 [6.328, 6.332] | (2541, 3, 53) | 5/5 |
| large / bounded | exact | 18.712 [18.222, 19.232] | 0.032 [0.032, 0.032] | 7.875 [7.875, 8.000] | (79, 10, 222) | 5/5 |
| 250 / lower-only | pubgrub | 61.037 [59.752, 67.472] | 0.115 [0.114, 0.115] | 12.184 [12.180, 12.309] | (8447, 20, 145) | 5/5 |
| 250 / lower-only | exact | 328.543 [327.399, 402.970] | 0.365 [0.365, 0.415] | 26.254 [26.254, 26.379] | (273, 26, 739) | 5/5 |
| 250 / bounded | pubgrub | 62.474 [60.343, 64.923] | 0.115 [0.114, 0.115] | 12.211 [12.211, 12.211] | (8333, 21, 156) | 5/5 |
| 250 / bounded | exact | 328.387 [325.670, 345.389] | 0.365 [0.365, 0.366] | 26.254 [26.133, 26.254] | (273, 26, 739) | 5/5 |
| 1000 / lower-only | pubgrub | 307.343 [281.234, 460.059] | 0.365 [0.315, 0.516] | 35.672 [35.668, 35.797] | (36738, 83, 678) | 5/5 |
| 1000 / lower-only | exact | 7215.983 [7027.376, 7919.759] | 7.282 [7.082, 7.953] | 61.605 [61.480, 61.609] | (1153, 126, 2943) | 5/5 |
| 1000 / bounded | pubgrub | 267.470 [261.578, 285.783] | 0.315 [0.315, 0.315] | 35.699 [35.695, 35.824] | (36738, 83, 678) | 5/5 |
| 1000 / bounded | exact | 7791.031 [7036.322, 8137.895] | 7.858 [7.080, 8.215] | 60.480 [60.234, 60.734] | (1153, 126, 2943) | 5/5 |
| 4000 / lower-only | pubgrub | 1239.298 [1193.385, 1320.646] | 1.377 [1.318, 1.472] | 129.836 [129.832, 129.957] | (140904, 340, 2507) | 5/5 |
| 4000 / lower-only | exact | — | — | — | — | 0/5 |
| 4000 / bounded | pubgrub | 1240.718 [1194.962, 1261.667] | 1.368 [1.318, 1.372] | 128.223 [128.219, 128.348] | (140751, 337, 2545) | 5/5 |
| 4000 / bounded | exact | — | — | — | — | 0/5 |

From 250 to 1000 packages (4×), median ExactSolver time grew 22.0–23.7×.
It returned no lock at 4000 packages. PubGrub + JointPlanner completed every
trial, but its compile-miss cost was about 30× higher at 250 and 1000 packages.

## Decomposition and pinning

The dependency chain puts every workload in one connected component. In the
scaling workloads, every package can reach a compatible cache candidate except
the terminal `bench-lib3999` at size 4000. No decomposition was possible at
250 or 1000. A follow-up trial pinned that leaf to the PubGrub + JointPlanner
version via the manifest (8.0.0 lower-only; 6.0.0 bounded). Both pinned
workloads, like their unpinned counterparts above, timed out in all five trials
and reported no objective or RSS. The version pin is not guaranteed to preserve
the optimum: a cache miss still has a version-dependent compile cost.

| Workload | Connected components | Cache-irrelevant packages | Exact completed, before → after pin |
|---|---:|---:|---|
| 250 / both | 1 | 0 | 5/5 → not applicable |
| 1000 / both | 1 | 0 | 5/5 → not applicable |
| 4000 / lower-only | 1 | 1 | 0/5 → 0/5 |
| 4000 / bounded | 1 | 1 | 0/5 → 0/5 |

## Upper bound from PubGrub + JointPlanner

These are the exact trials with one objective-cutoff constraint; time includes
finding the incumbent. The unchanged PubGrub measurements for this run are
included in the companion `*-upper-bound.json`. Both benchmark runs shared the
host during part of the experiment, so small timing differences are not treated
as improvements.

| Workload | Solve + plan (ms) | Wall (s) | Peak RSS (MiB) | Objective | Completed |
|---|---:|---:|---:|---:|---:|
| small / lower-only | 2.090 [2.064, 2.474] | 0.008 [0.008, 0.008] | 4.625 [4.500, 4.625] | (25, 0, 9) | 5/5 |
| small / bounded | 2.143 [2.136, 2.195] | 0.008 [0.008, 0.008] | 4.625 [4.500, 4.625] | (25, 0, 9) | 5/5 |
| medium / lower-only | 7.525 [7.433, 7.553] | 0.016 [0.016, 0.016] | 5.500 [5.375, 5.500] | (53, 2, 55) | 5/5 |
| medium / bounded | 7.476 [7.417, 7.631] | 0.016 [0.016, 0.016] | 5.500 [5.500, 5.500] | (53, 2, 55) | 5/5 |
| large / lower-only | 32.878 [32.422, 33.436] | 0.064 [0.064, 0.064] | 8.250 [8.250, 8.250] | (79, 10, 221) | 5/5 |
| large / bounded | 33.007 [32.726, 33.998] | 0.064 [0.064, 0.064] | 8.336 [8.211, 8.336] | (79, 10, 222) | 5/5 |
| 250 / lower-only | 395.339 [390.479, 574.394] | 0.415 [0.415, 0.621] | 24.688 [24.684, 24.812] | (273, 26, 739) | 5/5 |
| 250 / bounded | 393.506 [388.717, 401.456] | 0.415 [0.415, 0.415] | 24.832 [24.703, 24.832] | (273, 26, 739) | 5/5 |
| 1000 / lower-only | 8145.088 [7626.452, 8658.988] | 8.190 [7.686, 8.699] | 64.789 [64.664, 64.789] | (1153, 126, 2943) | 5/5 |
| 1000 / bounded | 7730.239 [7637.240, 8727.512] | 7.787 [7.685, 8.804] | 64.328 [64.203, 64.453] | (1153, 126, 2943) | 5/5 |
| 4000 / lower-only | — | — | — | — | 0/5 |
| 4000 / bounded | — | — | — | — | 0/5 |

The cutoff lowered RSS by 1.4–1.6 MiB at 250 packages but took about 20% longer.
At 1000, it increased RSS by 3.2–3.8 MiB and yielded only a sub-1% median
speedup on the bounded graph, within the observed spread. Neither technique
improved 4000-package completion, so neither was retained.

## Independent OR-Tools 9.12.4544 CP-SAT verification

| Workload | ExactSolver | CP-SAT | CP-SAT seconds | Verdict |
|---|---:|---:|---:|---|
| small / lower-only | (25, 0, 9) | (25, 0, 9) | 0.011 | match |
| small / bounded | (25, 0, 9) | (25, 0, 9) | 0.007 | match |
| medium / lower-only | (53, 2, 55) | (53, 2, 55) | 0.048 | match |
| medium / bounded | (53, 2, 55) | (53, 2, 55) | 0.060 | match |
| large / lower-only | (79, 10, 221) | (79, 10, 221) | 1.297 | match |
| large / bounded | (79, 10, 222) | (79, 10, 222) | 2.754 | match |
| 250 / lower-only | (273, 26, 739) | — | 60.030 | CP-SAT timed out |
| 250 / bounded | (273, 26, 739) | — | 60.028 | CP-SAT timed out |
| 1000 / lower-only | (1153, 126, 2943) | — | 60.115 | CP-SAT timed out |
| 1000 / bounded | (1153, 126, 2943) | — | 60.103 | CP-SAT timed out |
| 4000 / lower-only | — | — | 60.515 | CP-SAT timed out |
| 4000 / bounded | — | — | 60.601 | CP-SAT timed out |
