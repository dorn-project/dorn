# Exact joint optimization

Linux-first benchmark: Linux-6.8.0-1060-aws-x86_64-with-glibc2.35.
5 measured processes per row; median [min, max]. Objective is (miss cost, ABI relaxations, version distance).

| Workload | Solver | Solve + plan (ms) | Wall (s) | Peak RSS (MiB) | Objective |
|---|---|---|---|---|---|
| small / lower-only | pubgrub | 1.580 [1.545, 1.610] | 0.008 [0.008, 0.008] | 4.500 [4.500, 4.500] | (308, 0, 0) |
| small / lower-only | exact | 0.770 [0.766, 0.778] | 0.004 [0.004, 0.004] | 4.625 [4.500, 4.625] | (25, 0, 9) |
| small / bounded | pubgrub | 1.666 [1.616, 1.894] | 0.008 [0.008, 0.008] | 4.500 [4.500, 4.625] | (141, 0, 6) |
| small / bounded | exact | 0.769 [0.743, 0.813] | 0.004 [0.004, 0.004] | 4.500 [4.500, 4.500] | (25, 0, 9) |
| medium / lower-only | pubgrub | 4.846 [4.800, 4.904] | 0.008 [0.008, 0.016] | 4.875 [4.875, 4.875] | (537, 2, 14) |
| medium / lower-only | exact | 3.131 [3.023, 3.357] | 0.008 [0.008, 0.008] | 5.250 [5.250, 5.375] | (53, 2, 55) |
| medium / bounded | pubgrub | 5.129 [4.991, 5.250] | 0.016 [0.016, 0.016] | 5.000 [5.000, 5.125] | (719, 1, 16) |
| medium / bounded | exact | 3.268 [3.213, 3.812] | 0.008 [0.008, 0.008] | 5.250 [5.250, 5.250] | (53, 2, 55) |
| large / lower-only | pubgrub | 21.966 [15.506, 44.685] | 0.054 [0.032, 0.070] | 6.375 [6.375, 6.500] | (2707, 3, 48) |
| large / lower-only | exact | 36.836 [23.667, 45.457] | 0.065 [0.033, 0.070] | 7.875 [7.875, 8.000] | (79, 10, 221) |
| large / bounded | pubgrub | 15.963 [15.685, 16.558] | 0.032 [0.032, 0.032] | 6.332 [6.332, 6.367] | (2541, 3, 53) |
| large / bounded | exact | 19.487 [19.469, 19.619] | 0.032 [0.032, 0.032] | 7.875 [7.750, 7.875] | (79, 10, 222) |
