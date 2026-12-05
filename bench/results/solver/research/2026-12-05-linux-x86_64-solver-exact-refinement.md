# Exact refinement after blocker exhaustion

Linux x86-64, comparing `066cd12` with this change on the same fixtures
and objective as the [decomposition rerun](2026-12-05-linux-x86_64-solver-hybrid-decomposition.md).
The [raw trials](2026-12-05-linux-x86_64-solver-exact-refinement.json)
include fixture hashes, objective tuples, phase timings, peak RSS and
lock/variant checksums. Auto was run at 5 and 30 s, five times per cell on
hubs and modular and three times on all other families. Trials were serial
within each run; some other checks ran on separate cores.

Auto keeps already proved components fixed. When blocker search exhausts
its neighborhoods with work left, auto checkpoints the blocker result and
tries to prove a strict improvement on the remaining components. The
cutoff uses the same integer weights as the exact model, with compile
misses dominating ABI relaxations and version distance. A proof that
ties, fails or misses the safety cap does not replace the blocker lock.
The outcome can therefore differ across machines that do and do not
finish the proof, but there is no clock-driven neighborhood selection.

## Controls

- **Weighted cutoff.** All five 30 s probes with it and all five without
  it proved the same hubs tuple, `(1863, 234, 9320)`. Median refinement
  time was 2.103 s with the cutoff versus 2.094 s without it; there is no
  demonstrated speedup from the cutoff itself. It stayed because it
  behaved stably on the tested workload.
- **Seeded random walk.** A fixed-seed pass tried bounded walks of up to
  eight vertices using leftover neighborhood work. It improved the
  30 s hubs checkpoint from `(2024, 492, 8319)` to `(1965, 235, 9096)`,
  but the final tuple was identical after exact and median wall time
  increased from 5.081 to 7.789 s. There was no final objective
  improvement at either budget on chain, hubs or modular. The walk
  was not retained.
- **Exact estimate.** Direct exact proved hubs in 2.716–2.877 s across
  the five 30 s probes, excluding the Resolvo baseline. Adding the
  median baseline gives a comparable 3.325 s median, far below the
  18 s dispatch allowance. A leave-one-family-out refit with
  `calibrate_auto.py`'s grid and loss made 3/21 routing errors, the
  same as the existing estimate, and did not fix held-out hubs
  (36.345 s estimated vs 22.067 s today). A fit including hubs is not
  a held-out win; the estimator is unchanged.

## Before and after

Miss gap is compile-miss cost above the proven optimum, not above a lower
bound. The previous hubs gaps of 2,008 and 430 were measured against the
1,594 miss lower bound; the proven optimum costs 1,863. F/T counts baseline
fallbacks and no-lock timeouts. Wall time and peak RSS are medians over all
attempts.

| Workload | Budget | Miss gap | F/T | Wall, s | Peak RSS, MiB |
|---|---:|---:|---:|---:|---:|
| Chain 4,000 | 5 s | 2,537 → 2,537 | 0/0 → 0/0 | 2.368 → 5.030 | 157.6 → 244.1 |
| Chain 4,000 | 30 s | 0 → 0 | 0/0 → 0/0 | 13.473 → 13.881 | 184.8 → 184.9 |
| Conflicts 4,000 | 5 s | 0 → 0 | 0/0 → 0/0 | 3.981 → 3.905 | 391.3 → 386.2 |
| Conflicts 4,000 | 30 s | 0 → 0 | 0/0 → 0/0 | 4.087 → 4.130 | 386.3 → 386.2 |
| Diamonds 4,000 | 5 s | 0 → 0 | 0/0 → 0/0 | 1.245 → 1.400 | 119.5 → 119.5 |
| Diamonds 4,000 | 30 s | 0 → 0 | 0/0 → 0/0 | 1.226 → 1.247 | 119.4 → 119.9 |
| Hubs 4,000 | 5 s | 1,739 → 1,739 | 0/0 → 0/0 | 2.482 → 2.559 | 173.5 → 284.3 |
| Hubs 4,000 | 30 s | 161 → 0 | 0/0 → 0/0 | 2.644 → 4.716 | 174.0 → 293.2 |
| Modular 4,000 | 5 s | 15,743 → 15,743 | 0/0 → 0/0 | 3.189 → 3.023 | 173.6 → 173.5 |
| Modular 4,000 | 30 s | 0 → 0 | 0/0 → 0/0 | 3.453 → 3.317 | 169.4 → 169.2 |
| Spack 1,000 | 5 s | 0 → 0 | 0/0 → 0/0 | 0.150 → 0.146 | 25.0 → 25.0 |
| Spack 1,000 | 30 s | 0 → 0 | 0/0 → 0/0 | 0.148 → 0.146 | 24.8 → 25.0 |
| vcpkg 1,000 | 5 s | 0 → 0 | 0/0 → 0/0 | 0.221 → 0.214 | 34.1 → 34.0 |
| vcpkg 1,000 | 30 s | 0 → 0 | 0/0 → 0/0 | 0.225 → 0.213 | 34.0 → 34.0 |

Hubs at 30 s proved the optimum in all five repeats. At 5 s, chain hit
the cap during refinement in all three repeats and retained the same
blocker lock. This trades wall time and RSS for a chance at proof and is
not a speed improvement. All final cells returned byte-identical locks
and variant choices across their repeats.
