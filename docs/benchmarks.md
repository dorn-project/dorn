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

# 3. Run the comparative real-package build suite (3 repeats, all 4 tools)
PYTHONDONTWRITEBYTECODE=1 /path/to/tools/venv/bin/python \
  bench/compare/run.py --suite build --repeat 3 \
  --tools-dir /path/to/tools --results bench/results/compare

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

### Real-Package Build, Cache Reuse, Install, and Storage (3 repeats)

Workload: `zlib 1.3.1` + `fmt 11.1.4` + `lz4 1.10.0`, static release build, plus consumer C++ compilation and link.

| Tool | Cold build (s) | Binary reuse (s) | Install/deploy (s) | Cold RSS (MiB) | Cache/store (MiB) | Prefix (MiB) | Consumer compile (s) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **dorn** | **4.168** [3.629, 4.487] | **0.010** [0.009, 0.011] | **0.014** [0.012, 0.022] | 205.61 | **18.20** | **1.24** | 1.005 |
| conan | 11.174 [10.903, 12.897] | 0.333 [0.314, 0.374] | 0.331 [0.331, 0.457] | 205.66 | 26.02 | 1.39 | 0.997 |
| vcpkg | 13.508 [13.360, 14.042] | 1.790 [1.607, 1.868] | — | 205.82 | 34.87 | 4.72 | 0.832 |
| spack | 27.174 [26.597, 28.206] | 1.921 [1.896, 1.989] | 1.239 [1.111, 1.256] | 760.98 | 62.49 | 1.95 | 0.813 |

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

## Planned: Native Git Registry Benchmarks

Once the native Git registry client lands in `dorn-registry`, this suite will add large-scale Git-registry benchmarks covering cold clone, incremental sync, and offline lock latency and memory.
