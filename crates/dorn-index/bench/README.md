# Git registry v2 scale check

One local run on Linux x86-64 (Intel Xeon, 8 logical CPUs, ext4), Git 2.56.0,
Python 3.12.16 and zstd 1.4.8. Each package has three releases and up to
three dependencies per release, spread across 100 namespaces. These are
metadata-only inputs with synthetic pins and no recipe sidecars or archives.
The update cases yank one release in one package, then one release each in
100 other packages across all 100 namespaces. Timings are for the release
binary and include filesystem I/O; they are not averaged.

Reproduce with GNU time, Python, Git with SHA-256 support and zstd:

```sh
work="$HOME/dorn-registry-v2-checks"
mkdir -p "$work"
cargo build --release --locked -p dorn-index --target-dir "$work/release-target"
PYTHONDONTWRITEBYTECODE=1 python3 crates/dorn-index/bench/registry_scale.py \
  --bin "$work/release-target/release/dorn-index" --work-dir "$work"
```

| Packages | Initial build (wall / peak RSS) | Initial verify (wall / peak RSS) | Manifest raw | gzip-9 | zstd-3 | Standalone Git pack |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 10,000 | 0.97 s / 73,216 KiB | 0.86 s / 76,844 KiB | 1,000,135 B | 426,314 B | 395,923 B | 425,725 B |
| 50,000 | 6.13 s / 351,232 KiB | 5.75 s / 375,144 KiB | 5,000,135 B | 2,118,565 B | 1,999,890 B | 2,124,780 B |

| Packages | Changed | Rebuild (wall / peak RSS) | Thin Git pack | Manifest entry |
| ---: | ---: | ---: | ---: | ---: |
| 10,000 | 1 | 0.92 s / 77,440 KiB | 4,940 B | 156 B |
| 10,000 | 100 | 0.84 s / 77,440 KiB | 619,816 B | 4,780 B |
| 50,000 | 1 | 4.53 s / 373,120 KiB | 19,882 B | 267 B |
| 50,000 | 100 | 4.39 s / 373,376 KiB | 2,899,525 B | 4,892 B |

The thin pack comes from a real SHA-256 repository with both authoring
and generated paths committed. It excludes objects reachable from the
previous commit, which models a client that can negotiate that base.
The manifest entry is the compressed object record printed by
`git verify-pack`, not an estimate from raw manifest bytes. This does not
measure HTTP latency or a server that sends a lazy blob without a delta base;
the standalone Git pack estimates the manifest transfer in the latter case.

Keep the existing wire format for now. At 50,000 packages the cold manifest
is about 2.1 MB in a Git pack, but with a negotiated base it accounts for
under 5 KB even when 100 packages across 100 namespaces change. The rest
of the 2.9 MB batch pack would not be fixed by sharding the manifest.
Measure actual shallow/partial Git transport once the client is available
before adding another manifest layout.
