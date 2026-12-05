# Short-budget auto follow-up

Linux x86-64, comparing `3313ffe` with this change at 1 and 5 s.
Runs were serial on the same CPU and used the same fixture and cost hashes.
Five repeats per hubs cell, three per cell for each other family.
The [raw trials](2026-12-05-linux-x86_64-solver-short-budget.json) include
objective tuples, phase timings, and optimized lock/variant checksums for
the new build.

## Budget policy

The prior 5 s hubs profiles spent about 1.8–3.0 s on project inputs,
fallback, features, and neighborhood setup before spending any work units.
Timed neighborhood throughput ranged from about 0.59 to 0.98 million
units/s, not counting work between solves or lock reconstruction. The old
180,000 units per requested second charged none of the setup against work.

Deterministic guided and blocker search now takes the smaller of the old
limit and 320,000 units per estimated available second. Available time is
the requested time minus 750 ms, 40 µs per loaded release and 50 µs per root
dependency. The fixed allowance includes finish time; these are conservative
calibration constants, not runtime timers. At 5 s, the 32,000-release hubs
catalog gets 890,240 work units instead of 900,000. Charging only by release
count also cut work on chain and worsened its gap by 454 in a diagnostic
run; the root dependency term distinguishes the two fixtures.
Projection indexes the root requirements once instead
of cloning and filtering the entire root per round; projected root
requirements retain their original order. The wall cap remains a guard:
it discards partial search rather than publishing a time-dependent incumbent.

The CLI already finishes a valid fallback before checking whether there is
time to optimize. The old benchmark killed the entire worker at the 1 s
deadline, even when no lock had been emitted. The new benchmark uses the
same optimization deadline, but lets an unfinished fallback complete and
reports its actual wall time. It retains a separate 60 s grace watchdog
for a stuck benchmark process. Invalid inputs still report errors.

## Hubs at 5 s

Both builds returned the same objective `(36330, 402, 2843)` in 5/5
attempts. The prior dense rerun had one deadline fallback, but it did not
recur in the fresh baseline. All five new outputs matched byte-for-byte
(lock and build variants). Both builds finished the same 894 neighborhoods,
charging 884,160 units. The new build's slowest run finished in 2.557 s,
leaving at least 2.443 s before the wall cap in this set.

| Phase | Before, median s | After, median s |
|---|---:|---:|
| Baseline lock | 0.620 | 0.580 |
| Feature preparation | 0.633 | 0.628 |
| Neighborhood setup | 0.456 | 0.491 |
| Timed neighborhood rounds (projection and solve) | 0.914 | 0.170 |
| Whole process | 3.081 | 2.275 |

## Where the first second goes

Median seconds in the new build. The seed's encoding, solving and build
order checks are included in the baseline column, not additive. Seed
assembly and lock emission account for additional baseline time. Phase
medians only include completed phases; chain and diamonds finished the
feature scan in two of three 1 s trials each. A dash marks no completions.

| Workload | Inputs | Resolvo encoding | Resolvo solving | Build order | Baseline lock | Features | Prepared exact |
|---|---:|---:|---:|---:|---:|---:|---:|
| Chain 4,000 | 0.034 | 0.278 | 0.072 | 0.009 | 0.485 | 0.458 | — |
| Conflicts 4,000 | 0.035 | 0.903 | 0.492 | 0.117 | 1.886 | — | — |
| Diamonds 4,000 | 0.037 | 0.282 | 0.068 | 0.008 | 0.443 | 0.441 | — |
| Hubs 4,000 | 0.068 | 0.443 | 0.097 | 0.088 | 0.863 | — | — |
| Modular 4,000 | 0.034 | 0.398 | 0.131 | 0.051 | 0.734 | — | — |
| Spack 1,000 | 0.007 | 0.039 | 0.005 | 0.001 | 0.059 | 0.049 | 0.025 |
| vcpkg 1,000 | 0.009 | 0.053 | 0.007 | 0.002 | 0.078 | 0.072 | 0.054 |

No 4,000-package trial returned an optimized lock at 1 s. Diamonds is
closest: its fastest 5 s trial completed
in 1.240 s, so there is a plausible target with further setup savings.
Conflicts needs longer than 1 s even for the seed; all three late seeds
were delivered without starting optimization. Spack and vcpkg proved the
optimum in every 1 s trial.

## Before and after

Miss gap is compile-miss cost above the historical proven optimum; wall
and RSS are medians of all attempts. F/T gives fallback/no-lock timeout
counts. The before harness had a hard deadline even before the baseline
was ready. The after harness includes all time spent finishing a late
baseline. The 5 s comparisons have no such overruns.

| Workload | Budget, s | Miss gap | F/T | Wall, s | Peak RSS, MiB |
|---|---:|---:|---:|---:|---:|
| Chain 4,000 | 1 | 162,340 → 162,340 | 3/0 → 3/0 | 1.008 → 1.016 | 120.6 → 120.7 |
| | 5 | 25,742 → 25,742 | 0/0 → 0/0 | 1.842 → 1.843 | 153.9 → 153.9 |
| Conflicts 4,000 | 1 | — → 74,450 | 0/3 → 3/0 | 1.011 → 1.958 | 257.4 → 311.5 |
| | 5 | 0 → 0 | 0/0 → 0/0 | 3.943 → 4.212 | 386.2 → 386.2 |
| Diamonds 4,000 | 1 | 165,768 → 165,768 | 3/0 → 3/0 | 1.007 → 1.013 | 114.4 → 114.2 |
| | 5 | 0 → 0 | 0/0 → 0/0 | 1.217 → 1.263 | 119.4 → 119.4 |
| Hubs 4,000 | 1 | 163,296 → 163,296 | 5/0 → 5/0 | 1.010 → 1.029 | 146.0 → 113.7 |
| | 5 | 34,736 → 34,736 | 0/0 → 0/0 | 3.081 → 2.275 | 167.7 → 167.7 |
| Modular 4,000 | 1 | 151,953 → 151,953 | 3/0 → 3/0 | 1.009 → 1.019 | 120.8 → 120.8 |
| | 5 | 57,108 → 57,108 | 0/0 → 0/0 | 2.491 → 2.529 | 167.9 → 167.8 |
| Spack 1,000 | 1 | 0 → 0 | 0/0 → 0/0 | 0.151 → 0.153 | 24.9 → 25.0 |
| | 5 | 0 → 0 | 0/0 → 0/0 | 0.151 → 0.153 | 24.8 → 24.9 |
| vcpkg 1,000 | 1 | 0 → 0 | 0/0 → 0/0 | 0.222 → 0.233 | 33.9 → 34.1 |
| | 5 | 0 → 0 | 0/0 → 0/0 | 0.222 → 0.229 | 33.9 → 33.9 |
