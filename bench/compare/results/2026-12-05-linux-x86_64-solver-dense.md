# Dense-conflicts auto follow-up

Three paired serial repeats per cell on Linux x86-64, comparing `a169409`
with this change using the same fixture and cache costs in each pair.
The order of the two builds alternated between
repeats. The 1, 5 and 30 s limits include process startup, fallback preparation,
optimization and lock emission. Auto uses the same estimator and blocker policy
in both builds. The [raw trials](2026-12-05-linux-x86_64-solver-dense.json)
include objective tuples, provenance hashes, and per-phase measurements.
Workspace checks used separate cores during part of the run, so small time
and memory differences are not evidence of a regression or improvement.

## Conflicts phase profile

Median seconds. A dash means the phase did not complete before the deadline;
the profile records completed phases only. The baseline time includes fallback
validation and lock emission. Feature subphases are included in the feature
total.

| Phase | Before, 5 s | After, 5 s | Before, 30 s | After, 30 s |
|---|---:|---:|---:|---:|
| Project inputs | 0.036 | 0.035 | 0.035 | 0.035 |
| Baseline lock | 2.423 | 2.087 | 2.425 | 1.909 |
| Candidate graph | — | 1.230 | 1.815 | 1.263 |
| Required-domain reduction | — | 0.266 | 1.399 | 0.266 |
| Feature summary | — | 0.196 | 0.194 | 0.182 |
| Total features | — | 1.793 | 3.400 | 1.709 |
| Prepared exact and lock assembly | — | 0.424 | 2.217 | 0.420 |

## Before and after

The three 5 s conflicts trials all proved the same objective
`(91865, 345, 28000)` as the 30 s reference, instead of returning the seed.
There was no 1 s lock in either build, and peak RSS at that deadline rose.
At 5 s, the other families kept
the same median miss gaps, but one hubs trial returned its seed instead of
a blocker result. That attempt got through neighborhood setup and was
stopped while solving neighborhoods.

Miss gap is the median incumbent compile-miss cost above the historical
proven optimum; wall and peak RSS are medians over all attempts. F/T counts
fallbacks and no-lock timeouts, respectively, out of three.

| Graph | Budget, s | Miss gap | F/T | Wall, s | Peak RSS, MiB |
|---|---:|---:|---:|---:|---:|
| Conflicts 4,000 | 1 | — → — | 0/3 → 0/3 | 1.011 → 1.014 | 142.4 → 244.8 |
| Conflicts 4,000 | 5 | 74,450 → 0 | 3/0 → 0/0 | 5.029 → 4.769 | 377.6 → 386.0 |
| Conflicts 4,000 | 30 | 0 → 0 | 0/0 → 0/0 | 8.443 → 4.439 | 413.2 → 386.0 |
| Chain 4,000 | 5 | 25,742 → 25,742 | 0/0 → 0/0 | 2.104 → 2.063 | 154.1 → 153.9 |
| Diamonds 4,000 | 5 | 0 → 0 | 0/0 → 0/0 | 2.005 → 1.393 | 119.6 → 119.2 |
| Hubs 4,000 | 5 | 34,736 → 34,736 | 0/0 → 1/0 | 3.643 → 3.405 | 167.7 → 167.7 |
| Modular 4,000 | 5 | 57,108 → 57,108 | 0/0 → 0/0 | 3.041 → 3.057 | 167.9 → 167.8 |
| Spack 1,000 | 5 | 0 → 0 | 0/0 → 0/0 | 0.178 → 0.168 | 24.9 → 24.8 |
| vcpkg 1,000 | 5 | 0 → 0 | 0/0 → 0/0 | 0.258 → 0.240 | 34.0 → 34.0 |

## What changed

- Required-domain propagation now indexes reverse dependencies and checks
  precomputed release support on an integer worklist. It no longer rebuilds
  maps of dependency requirements on each visit.
- The dense model reduces to one live release per package. Exact still folds
  each release's build variants and assembles the reachable lock, but does not
  encode dependency constraints or run the integer solver when no version choice
  remains. The optimum's objective is unchanged.
- The online-sparse fallback fix initially made all Resolvo dependency access
  lazy. In an isolated 30 s diagnostic, the dense fallback seed alone took
  14.75 s. The retained version still avoids speculative online fetches but
  advertises local and offline dependency data for eager expansion; it no
  longer needs a separate up-front walk of the Resolvo closure.

## Alternatives

Auto already builds the exact candidate graph once and passes it through
features and solving. Sharing a representation with Resolvo would be separate
work; this rerun does not test a shared graph. The pinned microlp API does not
accept an external MIP incumbent. A cutoff from the Resolvo seed was not
prototyped: it would feed an upper bound to a solver the singleton closure
no longer needs on this workload.

A probe forced blocker hybrid after the same feature pass and validated seed
at 5 s. It did not finish neighborhood setup in any of three attempts; the
fallback miss gap was 74,450 each time. That routing change was discarded.

The [short-budget follow-up](2026-12-05-linux-x86_64-solver-short-budget.md)
revisits the hubs wall-cap miss and tests fallback delivery at 1 s.
