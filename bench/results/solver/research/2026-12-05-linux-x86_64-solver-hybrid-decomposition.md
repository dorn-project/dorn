# Hybrid decomposition and blocker work allowance

Linux x86-64, comparing `651c69f` with this change. Auto was run at 5 and
30 s, with five repeats for hubs and three for each other family. The
[raw trials](2026-12-05-linux-x86_64-solver-hybrid-decomposition.json)
record fixture and cost hashes, objectives, phase timings, and output
checksums. Trials within each run were serial and pinned to the same core;
some builds, diagnostics, and checks ran on other cores. Small differences
in wall time do not establish performance changes.

## What stayed

- **Partial exact solving for auto.** When full exact does not fit, auto
  reuses the prepared graph and catalog to solve independent components
  smallest first. It charges a cumulative estimate, based on release and
  edge counts, against 25% of the requested budget. The remaining
  components start from the validated Resolvo seed. Those solved exactly
  are fixed during blocker search, and blocker work is reduced in
  proportion to the fraction of packages fixed.
- **A larger static blocker allowance.** After the existing setup reserve
  (750 ms plus 40 µs per release and 50 µs per root dependency), blocker
  search gets 800,000 units per estimated available second. Explicit
  cost-guided hybrid retains its previous allowance. No elapsed time is
  used to choose the components or calculate the amount of work. The wall
  deadline is still a safety guard that discards unfinished optimization.

Chain and hubs each form one component, so their 5 s improvements come
from the larger allowance, not decomposition. Modular has 109 components.
At 5 s, partial exact fixed 2,048 of its 4,000 packages; blocker search
received 1,157,536 units for the remaining 1,952. At 30 s, full decomposed
exact still proves the optimum.

## Work-efficiency alternatives

Existing blocker search ranks centers by the center's incumbent miss cost
minus its cheapest reachable release cost. Ranking by the sum of these
gaps across each candidate neighborhood instead was worse at the old
allowance, and remained worse even with the larger allowance:

| 5 s graph | Center gap, old allowance | Neighborhood gap, old allowance | Center gap, larger allowance | Neighborhood gap, larger allowance |
|---|---:|---:|---:|---:|
| Chain 4,000 | 25,742 | 27,421 | 2,537 | 2,748 |
| Hubs 4,000 | 34,736 | 38,008 | 2,008 | 2,158 |

Values are compile-miss gaps to the proven optimum; three repeats for
chain, five for hubs. Neighborhood-wide gap ordering was dropped.

Microlp 0.2.11 constructs a fresh solver in `Problem::solve`. Its existing
solution API can add constraints or fix/unfix variables in the same
model, but cannot remove arbitrary constraints, replace variables or
objectives, or pass an integer incumbent to a different problem. Projected
neighborhoods change variable sets, boundary constraints, and encoded
objective scaling; applying the warm API to one would not solve the next.
No model-reuse patch or dependency update was retained.

## Paired results

Gap is median compile-miss cost above the historical proven optimum;
fallback locks count as incumbents. F/T counts fallbacks and no-lock
timeouts. Wall and peak RSS are medians across all attempts.

| Workload | Budget, s | Miss gap | F/T | Wall, s | Peak RSS, MiB |
|---|---:|---:|---:|---:|---:|
| Chain 4,000 | 5 | 25,742 → 2,537 | 0/0 → 0/0 | 1.732 → 2.130 | 153.9 → 157.7 |
| | 30 | 0 → 0 | 0/0 → 0/0 | 13.653 → 13.813 | 184.7 → 184.9 |
| Conflicts 4,000 | 5 | 0 → 0 | 1/0 → 0/0 | 4.852 → 3.988 | 386.0 → 391.4 |
| | 30 | 0 → 0 | 0/0 → 0/0 | 3.873 → 4.033 | 386.2 → 386.0 |
| Diamonds 4,000 | 5 | 0 → 0 | 0/0 → 0/0 | 1.195 → 1.418 | 119.5 → 119.6 |
| | 30 | 0 → 0 | 0/0 → 0/0 | 1.199 → 1.354 | 119.7 → 119.5 |
| Hubs 4,000 | 5 | 34,736 → 2,008 | 0/0 → 0/0 | 2.154 → 2.632 | 167.8 → 173.4 |
| | 30 | 430 → 430 | 0/0 → 0/0 | 3.151 → 2.686 | 169.0 → 174.0 |
| Modular 4,000 | 5 | 57,108 → 15,743 | 0/0 → 0/0 | 2.582 → 3.184 | 167.8 → 173.9 |
| | 30 | 0 → 0 | 0/0 → 0/0 | 3.435 → 3.245 | 169.3 → 169.1 |
| Spack 1,000 | 5 | 0 → 0 | 0/0 → 0/0 | 0.157 → 0.147 | 24.6 → 24.9 |
| | 30 | 0 → 0 | 0/0 → 0/0 | 0.163 → 0.149 | 24.6 → 24.9 |
| vcpkg 1,000 | 5 | 0 → 0 | 0/0 → 0/0 | 0.247 → 0.212 | 34.0 → 33.9 |
| | 30 | 0 → 0 | 0/0 → 0/0 | 0.221 → 0.213 | 34.0 → 34.0 |

Each after cell emitted the same lock and variants across repeats. Hubs
used 2,225,392 of 2,225,600 work units at 5 s and finished in at most
2.807 s across five trials. Modular was the slowest affected 5 s family.
Two additional modular runs (marked `after-validation` in the raw data,
excluded from the paired table) matched all three primary results. The
slowest of those five was 3.343 s. Conflicts still uses full exact and
does not spend any blocker work; its fresh baseline had one fallback.

At 30 s, hubs still selects blocker search: its 22.067 s exact estimate
exceeds the 18 s exact allowance. It stops after exhausting the available
blocker neighborhoods, not the work cap, and does not prove the optimum.
