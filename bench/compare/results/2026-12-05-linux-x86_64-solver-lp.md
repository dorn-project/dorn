# LP-guided hybrid: equal-budget follow-up

315 serial Linux x86-64 trials: five modes, seven graphs, three budgets, and
three repeats per cell. All graph and cost hashes match the
[original gap report](2026-12-05-linux-x86_64-solver-gap.md). The
[raw results](2026-12-05-linux-x86_64-solver-lp.json) include every objective,
timing, peak RSS, proof flag, fallback reason and available bound.

The historical `core` and `lp` rows prepared a PubGrub fallback (two solves
and planner selection) instead of trying the same Resolvo fallback as `auto`.
Their reported setup costs, fallback locks and deadline outcomes are not
directly comparable with results from the corrected runner.

The `lp` mode charges fallback preparation, LP construction and solving,
dual certification, seed repair and any neighborhood search to the same
process-wall deadline. Resolvo prefers the largest-positive LP weight per
package (ties go to newer releases). A disagreement neighborhood frees the
center and the incumbent dependencies and parents that prevent a more
strongly supported release. The historical LP rows used the smaller legacy
work allowance (180,000 work units per requested second), not the static
blocker allowance. The current research runner uses the same size caps and
static work allowance for LP and blocker hybrid (`core`); the historical rows
have not been rerun. The wall limit discards unfinished optimization.

The primal objective is a floating-point estimate. For a sound stop, the
solver checks the dual prices in fixed-point integer arithmetic: it sums
their signed right-hand-side contributions and adds the minimum remaining
reduced cost over each variable's [0, 1] interval. The resulting lower
bound can be rounded up per component because compile-miss cost is integral.
The sum of component ceilings can exceed the ceiling of the summed LP
estimate (10,065 versus 10,046 on modular). Equality
with a feasible incumbent proves **compile-miss optimality only**.
`miss-optimal` does not mean the ABI or version objectives are optimal.

## Takeaways

- **Diamonds, 5 s:** LP closed the 24,917-miss blocker gap in 2.341 s and
  154.10 MiB; Clingo and RC2 had no incumbent. Auto proved the full
  objective in 2.363 s and used 129.72 MiB.
- **Hubs, 30 s:** LP closed the 161-miss blocker gap in 6.522 s, versus
  7.257 s for blockers, but used 325.30 MiB versus 186.18 MiB. Both
  references proved a better lexicographic result. LP fell back 3/3
  on hubs, modular and conflicts at 5 s, and on chain at 5 and 30 s.
  These fallbacks did not reach the event emitted after certification and
  seed repair; they do not isolate which preparation stage exceeded budget.
- **Modular, 30 s:** LP reduced the blocker gap from 15,419 to 1,666
  misses, but auto proved the full optimum with less time and memory.
- **Real fixtures:** LP reached the miss optimum at 1 s on both
  vcpkg and Spack. Auto reached the full optimum in comparable time
  and with lower RSS. LP did not replace either production path.

Overall, LP search returned 30 miss-optimal locks, three other feasible
locks, 15 fallbacks and 15 timeouts. It is a research mode, not a general
replacement for production hybrid. Peak RSS varies by algorithm: it is
not enough to compare only runs where the references finish.

## Complete results

Gap is the median available compile-miss cost minus the original proven
optimum, including fallback locks when available. Wall and RSS are medians
of all attempts; process teardown can run a few milliseconds past the
deadline. A dash means no usable incumbent. `optimal` in this table is a
proof of the full lexicographic objective.

| Graph | Budget (s) | Mode | Miss gap | Wall (s) | Peak RSS (MiB) | Outcomes |
|---|---:|---|---:|---:|---:|---|
| chain-4000 | 1 | lp | — | 1.007 | 112.18 | 3 timeout |
| chain-4000 | 1 | core | 137,795 | 1.007 | 112.05 | 1 fallback, 2 timeout |
| chain-4000 | 1 | auto | 137,795 | 1.007 | 112.18 | 1 fallback, 2 timeout |
| chain-4000 | 1 | clingo | — | 1.004 | 69.70 | 3 timeout |
| chain-4000 | 1 | rc2 | — | 1.004 | 69.69 | 3 timeout |
| chain-4000 | 5 | lp | 137,795 | 5.014 | 184.93 | 3 fallback |
| chain-4000 | 5 | core | 25,742 | 2.370 | 168.30 | 3 feasible |
| chain-4000 | 5 | auto | 36,254 | 2.761 | 168.93 | 3 feasible |
| chain-4000 | 5 | clingo | — | 5.024 | 457.91 | 3 timeout |
| chain-4000 | 5 | rc2 | — | 5.008 | 122.90 | 3 timeout |
| chain-4000 | 30 | lp | 137,795 | 30.014 | 230.55 | 3 fallback |
| chain-4000 | 30 | core | 2,537 | 2.725 | 169.43 | 3 feasible |
| chain-4000 | 30 | auto | 0 | 14.587 | 194.80 | 3 optimal |
| chain-4000 | 30 | clingo | 0 | 13.524 | 508.41 | 3 optimal |
| chain-4000 | 30 | rc2 | 0 | 13.352 | 188.78 | 3 optimal |
| diamonds-4000 | 1 | lp | — | 1.006 | 111.72 | 3 timeout |
| diamonds-4000 | 1 | core | — | 1.007 | 111.22 | 3 timeout |
| diamonds-4000 | 1 | auto | — | 1.007 | 111.35 | 3 timeout |
| diamonds-4000 | 1 | clingo | — | 1.004 | 68.98 | 3 timeout |
| diamonds-4000 | 1 | rc2 | — | 1.004 | 68.98 | 3 timeout |
| diamonds-4000 | 5 | lp | 0 | 2.341 | 154.10 | 3 miss-optimal |
| diamonds-4000 | 5 | core | 24,917 | 2.655 | 162.60 | 3 feasible |
| diamonds-4000 | 5 | auto | 0 | 2.363 | 129.72 | 3 optimal |
| diamonds-4000 | 5 | clingo | — | 5.022 | 464.09 | 3 timeout |
| diamonds-4000 | 5 | rc2 | — | 5.008 | 115.80 | 3 timeout |
| diamonds-4000 | 30 | lp | 0 | 2.508 | 154.35 | 3 miss-optimal |
| diamonds-4000 | 30 | core | 1,005 | 3.570 | 163.85 | 3 feasible |
| diamonds-4000 | 30 | auto | 0 | 2.679 | 130.10 | 3 optimal |
| diamonds-4000 | 30 | clingo | 0 | 12.847 | 515.59 | 3 optimal |
| diamonds-4000 | 30 | rc2 | 0 | 13.212 | 162.30 | 3 optimal |
| hubs-4000 | 1 | lp | — | 1.008 | 146.99 | 3 timeout |
| hubs-4000 | 1 | core | — | 1.007 | 146.99 | 3 timeout |
| hubs-4000 | 1 | auto | — | 1.008 | 146.99 | 3 timeout |
| hubs-4000 | 1 | clingo | — | 1.006 | 77.75 | 3 timeout |
| hubs-4000 | 1 | rc2 | — | 1.005 | 77.87 | 3 timeout |
| hubs-4000 | 5 | lp | 131,571 | 5.019 | 318.30 | 3 fallback |
| hubs-4000 | 5 | core | 34,467 | 4.086 | 184.80 | 3 feasible |
| hubs-4000 | 5 | auto | 69,519 | 4.344 | 185.05 | 3 feasible |
| hubs-4000 | 5 | clingo | — | 5.032 | 587.38 | 3 timeout |
| hubs-4000 | 5 | rc2 | — | 5.009 | 120.77 | 3 timeout |
| hubs-4000 | 30 | lp | 0 | 6.522 | 325.30 | 3 miss-optimal |
| hubs-4000 | 30 | core | 161 | 7.257 | 186.18 | 3 feasible |
| hubs-4000 | 30 | auto | 10,525 | 7.121 | 186.30 | 3 feasible |
| hubs-4000 | 30 | clingo | 0 | 23.273 | 939.46 | 3 optimal |
| hubs-4000 | 30 | rc2 | 0 | 9.827 | 148.21 | 3 optimal |
| modular-4000 | 1 | lp | — | 1.007 | 142.62 | 3 timeout |
| modular-4000 | 1 | core | — | 1.008 | 142.62 | 3 timeout |
| modular-4000 | 1 | auto | — | 1.006 | 142.62 | 3 timeout |
| modular-4000 | 1 | clingo | — | 1.005 | 97.52 | 3 timeout |
| modular-4000 | 1 | rc2 | — | 1.005 | 97.39 | 3 timeout |
| modular-4000 | 5 | lp | 135,367 | 5.013 | 200.37 | 3 fallback |
| modular-4000 | 5 | core | 57,108 | 3.648 | 183.62 | 3 feasible |
| modular-4000 | 5 | auto | 67,421 | 4.567 | 184.25 | 3 feasible |
| modular-4000 | 5 | clingo | — | 5.030 | 605.16 | 3 timeout |
| modular-4000 | 5 | rc2 | — | 5.011 | 146.31 | 3 timeout |
| modular-4000 | 30 | lp | 1,666 | 6.702 | 204.12 | 3 feasible |
| modular-4000 | 30 | core | 15,419 | 5.053 | 185.37 | 3 feasible |
| modular-4000 | 30 | auto | 0 | 6.141 | 180.00 | 3 optimal |
| modular-4000 | 30 | clingo | — | 30.064 | 1149.03 | 3 timeout |
| modular-4000 | 30 | rc2 | — | 30.028 | 336.94 | 3 timeout |
| conflicts-4000 | 1 | lp | — | 1.013 | 254.77 | 3 timeout |
| conflicts-4000 | 1 | core | — | 1.012 | 255.64 | 3 timeout |
| conflicts-4000 | 1 | auto | — | 1.015 | 255.64 | 3 timeout |
| conflicts-4000 | 1 | clingo | — | 1.008 | 139.18 | 3 timeout |
| conflicts-4000 | 1 | rc2 | — | 1.010 | 139.11 | 3 timeout |
| conflicts-4000 | 5 | lp | 74,450 | 5.024 | 391.39 | 3 fallback |
| conflicts-4000 | 5 | core | 74,450 | 5.023 | 391.39 | 3 fallback |
| conflicts-4000 | 5 | auto | 74,450 | 5.023 | 391.39 | 3 fallback |
| conflicts-4000 | 5 | clingo | — | 5.014 | 161.75 | 3 timeout |
| conflicts-4000 | 5 | rc2 | — | 5.013 | 161.49 | 3 timeout |
| conflicts-4000 | 30 | lp | 0 | 11.909 | 479.70 | 3 miss-optimal |
| conflicts-4000 | 30 | core | 0 | 9.025 | 397.68 | 3 feasible |
| conflicts-4000 | 30 | auto | 0 | 12.010 | 427.20 | 3 optimal |
| conflicts-4000 | 30 | clingo | — | 30.079 | 1615.38 | 3 timeout |
| conflicts-4000 | 30 | rc2 | 0 | 16.275 | 186.14 | 3 optimal |
| vcpkg-1000 | 1 | lp | 0 | 0.490 | 38.80 | 3 miss-optimal |
| vcpkg-1000 | 1 | core | 7,284 | 0.492 | 34.80 | 3 feasible |
| vcpkg-1000 | 1 | auto | 0 | 0.478 | 35.67 | 3 optimal |
| vcpkg-1000 | 1 | clingo | — | 1.008 | 113.08 | 3 timeout |
| vcpkg-1000 | 1 | rc2 | — | 1.005 | 70.88 | 3 timeout |
| vcpkg-1000 | 5 | lp | 0 | 0.486 | 38.80 | 3 miss-optimal |
| vcpkg-1000 | 5 | core | 150 | 0.675 | 35.05 | 3 feasible |
| vcpkg-1000 | 5 | auto | 0 | 0.474 | 35.92 | 3 optimal |
| vcpkg-1000 | 5 | clingo | 0 | 1.212 | 116.69 | 3 optimal |
| vcpkg-1000 | 5 | rc2 | 0 | 1.329 | 85.01 | 3 optimal |
| vcpkg-1000 | 30 | lp | 0 | 0.476 | 38.79 | 3 miss-optimal |
| vcpkg-1000 | 30 | core | 150 | 0.643 | 35.05 | 3 feasible |
| vcpkg-1000 | 30 | auto | 0 | 0.472 | 36.05 | 3 optimal |
| vcpkg-1000 | 30 | clingo | 0 | 1.211 | 116.70 | 3 optimal |
| vcpkg-1000 | 30 | rc2 | 0 | 1.275 | 85.06 | 3 optimal |
| spack-1000 | 1 | lp | 0 | 0.324 | 27.13 | 3 miss-optimal |
| spack-1000 | 1 | core | 166 | 0.413 | 27.62 | 3 feasible |
| spack-1000 | 1 | auto | 0 | 0.325 | 26.63 | 3 optimal |
| spack-1000 | 1 | clingo | 0 | 0.500 | 68.45 | 3 optimal |
| spack-1000 | 1 | rc2 | 0 | 0.363 | 33.91 | 3 optimal |
| spack-1000 | 5 | lp | 0 | 0.343 | 27.12 | 3 miss-optimal |
| spack-1000 | 5 | core | 0 | 0.466 | 27.63 | 3 feasible |
| spack-1000 | 5 | auto | 0 | 0.330 | 26.63 | 3 optimal |
| spack-1000 | 5 | clingo | 0 | 0.564 | 68.45 | 3 optimal |
| spack-1000 | 5 | rc2 | 0 | 0.393 | 33.90 | 3 optimal |
| spack-1000 | 30 | lp | 0 | 0.334 | 27.13 | 3 miss-optimal |
| spack-1000 | 30 | core | 0 | 0.442 | 27.63 | 3 feasible |
| spack-1000 | 30 | auto | 0 | 0.334 | 26.62 | 3 optimal |
| spack-1000 | 30 | clingo | 0 | 0.531 | 68.56 | 3 optimal |
| spack-1000 | 30 | rc2 | 0 | 0.354 | 33.91 | 3 optimal |
