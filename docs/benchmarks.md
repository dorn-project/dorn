# Package Manager Performance

## Overview

These Linux x86-64 measurements use the production Dorn, Conan, vcpkg, and
Spack CLIs. Read the [full raw samples](../bench/results/compare/2026-12-05-linux-x86_64.json)
or the [generated report](../bench/results/compare/2026-12-05-linux-x86_64.md)
for ranges, fixture provenance, and tool versions. The separate
[solver report](solver.md) compares optimization engines on a normalized
objective, not package-manager commands.

## Dependency Resolution

![Median resolution time across lower-only graph sizes](../bench/charts/resolution.svg)

Median wall time in seconds, five trials per fixture. A conflict is a rejected
satisfiable graph, not a successful timing. “Unsupported” means the constraint
could not be expressed.

| Fixture | Dorn | Conan | vcpkg | Spack |
| --- | ---: | ---: | ---: | ---: |
| 8 packages, lower-only | 0.004 | 0.331 | 2.155 | 16.864 |
| 24 packages, lower-only | 0.011 | 0.388 | 4.556 | 16.276 |
| 64 packages, lower-only | 0.147 | 1.073 | 10.239 | 17.527 |
| 8 packages, bounded | 0.004 | Conflict | Unsupported | 16.056 |
| 24 packages, bounded | 0.011 | Conflict | Unsupported | 15.420 |
| 64 packages, bounded | 0.059 | Conflict | Unsupported | 19.026 |
| 40 packages, vcpkg projection | 0.007 | 0.435 | 7.072 | 15.990 |
| 40 packages, ConanCenter projection | 0.012 | Conflict | Unsupported | 20.886 |

Dorn had the lowest median wall time among successful tools in these fixtures.

## Memory Consumption

![Peak RSS on the 64-package lower-only and bounded fixtures](../bench/charts/resolution-memory.svg)

Median process peak RSS in MiB; cold-build columns show different workloads.

| Tool | Resolve: 64 lower-only | Resolve: 64 bounded | Cold build: 3 libraries | Cold build: 20 requested (one run) |
| --- | ---: | ---: | ---: | ---: |
| Dorn | 14.00 | 14.00 | 205.61 | 397.59 |
| Conan | 58.07 | Conflict | 205.66 | 403.44 |
| vcpkg | 21.32 | Unsupported | 205.82 | 427.51 |
| Spack | 850.41 | 874.86 | 760.98 | 922.60 |

Dorn used the least peak process memory on the charted resolution fixtures;
three tools were near 206 MiB during the three-library cold build.

## Cold Build

![Cold build wall time for zlib, fmt, and LZ4](../bench/charts/cold-build.svg)

Wall seconds, excluding the separate consumer compile. The larger fixture
requests 20 libraries; it is a single run per tool and resolves different
numbers of build units.

| Tool | 3 libraries (median of 3) | 20 requested (one run) | Builds in large run |
| --- | ---: | ---: | ---: |
| Dorn | 4.168 | 54.740 | 20 |
| Conan | 11.174 | 133.581 | 23 |
| vcpkg | 13.508 | 141.037 | 23 |
| Spack | 27.174 | 309.346 | 30 |

Dorn finished first in these workflows, but the numbers are not timings of
identical compiler invocations.

## Binary Cache Reuse

![Wall time to reuse cached binaries for zlib, fmt, and LZ4](../bench/charts/binary-reuse.svg)

| Tool | 3 libraries (median seconds) | 20 requested (one run, seconds) |
| --- | ---: | ---: |
| Dorn | 0.010 | 0.063 |
| Conan | 0.333 | 0.468 |
| vcpkg | 1.790 | 2.770 |
| Spack | 1.921 | 4.348 |

Cache hits took less time than cold builds for every tool. Dorn and Conan
reuse local artifacts; vcpkg and Spack restore into fresh stores.

## Installation

![Separate installation or deployment time for zlib, fmt, and LZ4](../bench/charts/installation.svg)

| Tool | 3 libraries (median seconds) | 20 requested (one run, seconds) |
| --- | ---: | ---: |
| Dorn | 0.014 | 0.143 |
| Conan | 0.331 | 0.556 |
| vcpkg | Not measured separately | Not measured separately |
| Spack | 1.239 | 8.827 |

vcpkg populates its prefix during binary restore; it has no standalone
installation timing in this comparison.

## Storage Efficiency

![Stacked logical cache and installation bytes for zlib, fmt, and LZ4](../bench/charts/storage.svg)

Each cell is cache/work/store plus installed-prefix size in MiB.

| Tool | 3 libraries (median) | 20 requested (one run) |
| --- | ---: | ---: |
| Dorn | 18.20 + 1.24 | 255.66 + 28.67 |
| Conan | 26.02 + 1.39 | 312.97 + 26.81 |
| vcpkg | 34.87 + 4.71 | 76.97 + 133.79 |
| Spack | 62.49 + 1.95 | 345.02 + 68.04 |

Dorn had the smallest combined logical size on the three-library fixture;
vcpkg had the smallest combined size on the single larger run.

## Solution Quality

![Dependency resolution success rate by constraint class](../bench/charts/resolution-success.svg)

Distance is the sum of ordinal steps from the newest candidate across locked
packages; lower means newer, not a better build plan. Implicit packages are
excluded. The final two columns count distinct fixtures with valid solutions.

| Tool | Lower-only distance (8 / 24 / 64 / 40 packages) | Bounded distance (8 / 24 / 64 / 40 packages) | Lower-only solved | Bounded solved |
| --- | --- | --- | ---: | ---: |
| Dorn | 0 / 0 / 0 / 0 | 3 / 4 / 6 / 5 | 4/4 | 4/4 |
| Conan | 0 / 0 / 0 / 0 | Version conflicts | 4/4 | 0/4 |
| vcpkg | 16 / 96 / 448 / 0 | Unsupported | 4/4 | Unsupported |
| Spack | 0 / 0 / 0 / 0 | 3 / 4 / 6 / 5 | 4/4 | 4/4 |

Dorn and Spack chose equally fresh solutions on these fixtures. vcpkg
selected older releases on the three generated lower-only graphs.

## Registry Performance

![Cold synchronization via local Git transport](../bench/charts/registry-cold.svg)
![Incremental synchronization from the older registry revision](../bench/charts/registry-incremental.svg)
![Offline resolution using locally cached registry metadata](../bench/charts/registry-offline.svg)

Dorn only, five trials on December 6, 2026, against local bare mirrors of
[`dorn-project/registry`](https://github.com/dorn-project/registry). The
unsigned snapshots were `7f6d2e6` (834 entries) and `c51c21a` (836 entries).
The mirrors enabled filtering for blobless partial clones. There is no
WAN or comparator measurement. Counts include transitive dependencies.

| Workload | Median wall s [min, max] | Peak RSS MiB | Locked packages | Cache MiB |
| --- | ---: | ---: | ---: | ---: |
| Cold clone, 1 requested | 0.114 [0.112, 0.120] | 10.38 | 4 | 0.34 |
| Cold clone, 20 requested | 0.134 [0.131, 0.148] | 10.75 | 28 | 0.35 |
| Incremental sync, 834 → 836 registry entries | 0.078 [0.076, 0.083] | 10.75 | 28 | 0.49 |
| Offline lock, 20 requested | 0.034 [0.033, 0.040] | 11.00 | 28 | 0.35 |

The cached 20-root resolution took 34 ms offline, versus 134 ms when
starting with an empty cache on the same fixture.

## Methodology and Limitations

- The harness pins Conan 2.17.1, vcpkg 2025.04.09 (tool `b8b513b`), and
  Spack 0.23.1; see the [pins](../bench/compare/versions.toml) and the raw
  report for the actual tool versions. Dorn 0.1.0 runs its production adaptive
  resolver, not the solver research harness.
- Resolution starts a new process after setup and initialization. It times
  startup and output as well as resolution. The 40-package workloads are
  projections into each tool's format, not live ecosystem measurements.
- Cold builds request zlib 1.3.1, fmt 11.0.2, and LZ4 1.10.0. Tools use their
  own recipes. Dorn stages verified archives before timing; comparators can
  include downloads, tool setup, or extra dependency builds. The larger
  workload uses the same requested packages, but vcpkg uses its pinned
  baseline versions. The three-library consumer is built and run as a
  correctness check; its separate compile timing is in the raw report.
- Peak RSS is GNU `time -v` maximum process RSS, not combined parallel
  resident memory. Storage is logical bytes with hard links deduplicated
  within each reported directory, not allocated disk bytes.
- Results are Linux x86-64 only. See the [comparison methodology](../bench/compare/README.md)
  for phase boundaries and [compatibility](compatibility.md) for platform checks.

## Reproduction Instructions

Use the [pinned comparator setup](../bench/compare/README.md), then run from
the repository root. Use a separate results directory to keep new runs from
overwriting the published samples.

```sh
cargo build --release --locked -p dorn-cli
out="$HOME/dorn-comparison-results"
python -B -m bench.compare.run --suite resolve --repeat 5 --results "$out"
python -B -m bench.compare.run --suite ecosystem --repeat 5 --results "$out"
python -B -m bench.compare.run --suite build --repeat 3 --results "$out"
python -B -m bench.compare.run --suite build-large --repeat 1 --results "$out"
python -B -m bench.compare.run --suite git-registry --repeat 5 --registry-repo ../registry --results "$out"
```

Regenerate the published SVGs from their committed JSON and check their bytes:

```sh
python3 -B bench/charts/generate.py
python3 -B -m unittest discover -s bench/charts
```
