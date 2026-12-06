# Dorn Benchmarks

This document describes Dorn's reproducible Linux benchmark suite, comparative results against Conan 2, vcpkg, and Spack, Criterion microbenchmarks, and measured runtime optimizations.

Solver and performance benchmarks are published on **Linux x86-64 only**. Windows and macOS are used for correctness validation, not comparative performance numbers.

## Methodology

- **Pinned tool versions:** Comparator versions and commits are pinned in `bench/compare/versions.toml` (Conan `2.17.1`, vcpkg `ce613c41372b`, Spack `2bfcc69fa870`, Conan Center Index `81d301e3de9c`, `clingo 5.7.1`, `blake3 1.0.8`).
- **Production release binary:** Dorn runs the final release CLI (`cargo build --release --locked -p dorn-cli`) with its built-in automatic adaptive solver and internal five-second budget (no user-facing solver flags).
- **Controlled environment:** Each run records host CPU, RAM, OS, kernel, and tool versions in raw JSON (`bench/results/compare/2026-12-05-linux-x86_64.json`). Network fetches are eliminated from timed phases by pre-staging local registries and verified source archives. Peak resident memory is measured with `/usr/bin/time -v`.
- **Repeated runs:** Resolution uses 5 repeats; real-package builds use 3 repeats. Tables report `median [min, max]`.
- **Fairness notes:** Where tool phases differ (for example, vcpkg has no dependency upper bounds and merges install into build, while Conan 2 rejects bounded diamond graphs that require backtracking), the table marks the status explicitly instead of dropping the workload. See `bench/compare/README.md` for full details.

## Reproducing the Benchmarks

```bash
# 1. Build the release dorn CLI
cargo build --release --locked -p dorn-cli

# 2. Run the comparative resolution suite (5 repeats, all 4 tools, small/medium/large)
PYTHONDONTWRITEBYTECODE=1 /path/to/tools/venv/bin/python \
  bench/compare/run.py --suite resolve --repeat 5 \
  --tools-dir /path/to/tools --results bench/results/compare

# 2b. Run the real-ecosystem solution-quality suite (5 repeats, vcpkg + ConanCenter 40-pkg graphs)
PYTHONDONTWRITEBYTECODE=1 /path/to/tools/venv/bin/python \
  bench/compare/run.py --suite ecosystem --repeat 5 \
  --tools-dir /path/to/tools --results bench/results/compare

# 3. Run the comparative real-package build suite (3 repeats, all 4 tools)
PYTHONDONTWRITEBYTECODE=1 /path/to/tools/venv/bin/python \
  bench/compare/run.py --suite build --repeat 3 \
  --tools-dir /path/to/tools --results bench/results/compare

# 3b. Run the scaled 20-package deep-graph build suite (all 4 tools)
PYTHONDONTWRITEBYTECODE=1 /path/to/tools/venv/bin/python \
  bench/compare/run.py --suite build-large --repeat 1 \
  --tools-dir /path/to/tools --results bench/results/compare

# 3c. Run the Git-registry suite against a local checkout of dorn-project/registry (5 repeats)
PYTHONDONTWRITEBYTECODE=1 /path/to/tools/venv/bin/python \
  bench/compare/run.py --suite git-registry --tools dorn --repeat 5 \
  --registry-repo /path/to/registry --tools-dir /path/to/tools --results bench/results/compare

# 4. Run Criterion microbenchmarks for CAS, cache, install, and staging hot paths
cargo bench --locked --bench cas --bench graph --bench cache --bench install \
  -- --warm-up-time 2 --measurement-time 5 --sample-size 50
```

## Comparative Results (Linux x86-64, 2026-12-05)

Host: Ubuntu Linux x86-64, 8-core Intel Xeon, 31 GiB RAM. Raw JSON: [`bench/results/compare/2026-12-05-linux-x86_64.json`](../bench/results/compare/2026-12-05-linux-x86_64.json). Generated report: [`bench/results/compare/2026-12-05-linux-x86_64.md`](../bench/results/compare/2026-12-05-linux-x86_64.md).

### Dependency Resolution (5 repeats)

| Workload | Tool | Wall (s) | Peak RSS (MiB) | Packages | Version distance | Status |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| small / lower-only | dorn | 0.004 [0.004, 0.005] | 9.75 | 8 | 0 | ok |
| small / lower-only | conan | 0.331 [0.310, 0.377] | 42.80 | 8 | 0 | ok |
| small / lower-only | vcpkg | 2.155 [2.034, 2.181] | 21.34 | 8 | 16 | ok |
| small / lower-only | spack | 16.864 [15.611, 17.723] | 759.24 | 8 | 0 | ok |
| large / lower-only | dorn | 0.147 [0.088, 0.176] | 14.00 | 64 | 0 | ok |
| large / lower-only | conan | 1.073 [1.001, 1.247] | 58.07 | 64 | 0 | ok |
| large / lower-only | vcpkg | 10.239 [10.196, 10.862] | 21.32 | 64 | 448 | ok |
| large / lower-only | spack | 17.527 [17.210, 18.271] | 850.41 | 64 | 0 | ok |
| large / bounded | dorn | 0.059 [0.057, 0.079] | 14.00 | 64 | 6 | ok |
| large / bounded | conan | 0.834 [0.664, 0.918] | 55.12 | — | — | rejected satisfiable graph |
| large / bounded | vcpkg | — | — | — | — | skipped: no upper bounds |
| large / bounded | spack | 19.026 [18.601, 20.320] | 874.86 | 64 | 6 | ok |

### Real-Ecosystem Solution Quality (40-package graphs, 5 repeats)

Extracted via seeded BFS from pinned vcpkg (`ce613c41372b`, lower-only) and Conan Center Index (`81d301e3de9c`, bounded) metadata and solved with each tool's production CLI.

| Workload | Tool | Wall (s) | Peak RSS (MiB) | Packages | Version distance | Status |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| vcpkg (40 pkgs, lower-only) | **dorn** | **0.007** [0.007, 0.007] | **10.13** | 40 | 0 | ok |
| vcpkg (40 pkgs, lower-only) | conan | 0.435 [0.374, 0.524] | 45.05 | 40 | 0 | ok |
| vcpkg (40 pkgs, lower-only) | vcpkg | 7.072 [6.955, 7.884] | 21.32 | 40 | 0 | ok |
| vcpkg (40 pkgs, lower-only) | spack | 15.990 [15.686, 16.431] | 829.98 | 40 | 0 | ok |
| conan_center_index (40 pkgs, bounded) | **dorn** | **0.012** [0.011, 0.027] | **11.25** | 40 | 5 | ok |
| conan_center_index (40 pkgs, bounded) | conan | 0.455 [0.423, 0.520] | 45.05 | — | — | rejected satisfiable graph |
| conan_center_index (40 pkgs, bounded) | vcpkg | — | — | — | — | skipped: no upper bounds |
| conan_center_index (40 pkgs, bounded) | spack | 20.886 [19.314, 22.711] | 867.84 | 40 | 5 | ok |

### Real-Package Build, Cache Reuse, Install, and Storage (3 repeats)

Workload: `zlib 1.3.1` + `fmt 11.0.2` + `lz4 1.10.0`, static release build, plus consumer C++ compilation and link.

| Tool | Cold build (s) | Binary reuse (s) | Install/deploy (s) | Cold RSS (MiB) | Cache/store (MiB) | Prefix (MiB) | Consumer compile (s) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **dorn** | **4.168** [3.629, 4.487] | **0.010** [0.009, 0.011] | **0.014** [0.012, 0.022] | 205.61 | **18.20** | **1.24** | 1.005 |
| conan | 11.174 [10.903, 12.897] | 0.333 [0.314, 0.374] | 0.331 [0.331, 0.457] | 205.66 | 26.02 | 1.39 | 0.997 |
| vcpkg | 13.508 [13.360, 14.042] | 1.790 [1.607, 1.868] | — | 205.82 | 34.87 | 4.72 | 0.832 |
| spack | 27.174 [26.597, 28.206] | 1.921 [1.896, 1.989] | 1.239 [1.111, 1.256] | 760.98 | 62.49 | 1.95 | 0.813 |

### Scaled 20-Package Deep-Graph Build, Cache Reuse, Install, and Storage

Workload: 20 real C/C++ packages (`zlib`, `fmt`, `spdlog`, `lz4`, `zstd`, `expat`, `libpng`, `freetype`, `brotli`, `nlohmann-json`, `yaml-cpp`, `pugixml`, `pcre2`, `libuv`, `sqlite3`, `abseil`, `libjpeg-turbo`, `cjson`, `snappy`, `libogg`), including multi-level chains (`freetype -> libpng -> zlib`, `spdlog -> fmt`). Identical pinned versions in Dorn, Conan 2, and Spack; shallow vcpkg uses its `2025.04.09` baseline for the same 20 ports.

| Tool | Builds | Cold build (s) | Binary reuse (s) | Install/deploy (s) | Cold RSS (MiB) | Cache/store (MiB) | Prefix (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **dorn** | **20** | **54.740** | **0.063** | **0.143** | **397.59** | 255.66 | 28.67 |
| conan | 23 | 133.581 | 0.468 | 0.556 | 403.44 | 312.97 | 26.81 |
| vcpkg | 23 | 141.037 | 2.770 | — | 427.51 | 76.97 | 133.79 |
| spack | 30 | 309.346 | 4.348 | 8.827 | 922.60 | 345.02 | 68.04 |

Per-package Dorn cold compile times (sequential sum `81.107 s`) are recorded in `bench/results/compare/2026-12-05-linux-x86_64.md`.

### Native Git Registry Benchmarks (`dorn-project/registry`, 5 repeats)

Measured 2026-12-06 after PR #72 against local bare mirrors of real unsigned `dorn-project/registry` snapshots (`7f6d2e6` with 834 packages -> `c51c21a` with 836 packages) with `uploadpack.allowFilter=true` (true blobless partial clone), using release `dorn lock` / `dorn --offline lock`. The 20 roots resolve to 28 locked packages.

| Workload | Wall (s) | Peak RSS (MiB) | Locked pkgs | Cache (MiB) |
| --- | ---: | ---: | ---: | ---: |
| `cold-clone-1pkg (836-pkg index)` | **0.114** [0.112, 0.120] | **10.38** | 4 | **0.34** |
| `cold-clone-20pkg (836-pkg index)` | **0.134** [0.131, 0.148] | **10.75** | 28 | **0.35** |
| `incremental-sync-20pkg (834->836 pkgs)` | **0.078** [0.076, 0.083] | **10.75** | 28 | **0.49** |
| `offline-lock-20pkg (836-pkg index)` | **0.034** [0.033, 0.040] | **11.00** | 28 | **0.35** |

## Measured Hot-Path Optimizations

1. **CAS `put_bytes` dedup fast-path, 16 KiB `Digest::copy` buffer, and install directory cache** (PR #33, Criterion 50 samples):
   - `cas/put_bytes/1048576`: `740.8 µs` → `593.3 µs` (-14.5%)
   - `cas/put_bytes_dedup/4096`: `25.81 µs` → `3.73 µs` (-85.5%)
   - `cas/put_bytes_dedup/1048576`: `763.4 µs` → `253.1 µs` (-66.6%)
   - `cas/verify/1048576`: `467.7 µs` → `382.3 µs` (-22.0%)
   - `install/materialize/copy_50_files`: `3.04 ms` → `2.37 ms` (-17.7%)
   - `install/verify/50_files`: `1.09 ms` → `871.4 µs` (-14.2%)
2. **Parallel recipe compilation and independent build-graph waves** (PR #37, `bench/compare/run.py --suite build`):
   - `dorn` cold build (`zlib` + `fmt` + `lz4`): `9.279 s` → `3.594–4.168 s` (~2.2–2.6× faster).
3. **Dynamic wave-worker concurrency to prevent large-package starvation** (PR #66, `bench/compare/run.py --suite build-large`):
   - `dorn` 20-package cold build: `78.399 s` → `54.740 s` (-30.2%).
4. **Batched Git registry reads and per-wave shard prefetch** (PR #72, `bench/compare/run.py --suite git-registry`, same snapshots as above):
   - `cold-clone-20pkg`: `0.597 s` → `0.134 s` (-77.6%)
   - `incremental-sync-20pkg`: `0.229 s` → `0.078 s` (-65.9%)
   - `offline-lock-20pkg`: `0.138 s` → `0.034 s` (-75.4%)
   - `cold-clone-1pkg`: `0.163 s` → `0.114 s` (-30.1%)
