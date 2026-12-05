use std::{collections::BTreeMap, fs, hint::black_box};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use dorn_cache::{ArtifactManifest, BinaryCache, BuildKey, BuildKeyInput, LocalBinaryCache};
use dorn_cas::LocalCas;
use dorn_core::{Digest, PackageId, SourceId, Version};

fn sample_key_input() -> BuildKeyInput {
    let mut options = BTreeMap::new();
    for i in 0..20 {
        options.insert(format!("cmake.OPTION_{i:02}"), format!("VALUE_{i:02}"));
    }
    let dependency_keys = (0..16)
        .map(|i| {
            let pkg = PackageId {
                name: format!("dep-{i:02}").parse().unwrap(),
                version: Version::new(1, i as u64, 0),
                source: SourceId::path("local").unwrap(),
            };
            BuildKey::compute(&BuildKeyInput {
                package: pkg,
                source_checksum: Digest::of(format!("dep-{i}").as_bytes()),
                abi_fingerprint: Digest::of(b"abi-v1"),
                options: BTreeMap::new(),
                dependency_keys: Vec::new(),
            })
        })
        .collect();
    BuildKeyInput {
        package: PackageId {
            name: "bench-pkg".parse().unwrap(),
            version: Version::new(1, 2, 3),
            source: SourceId::path("local").unwrap(),
        },
        source_checksum: Digest::of(b"source-archive"),
        abi_fingerprint: Digest::of(b"abi-v1"),
        options,
        dependency_keys,
    }
}

fn populate_staging(root: &std::path::Path, count: usize, file_size: usize) {
    let inc = root.join("include/pkg");
    let lib = root.join("lib");
    fs::create_dir_all(&inc).unwrap();
    fs::create_dir_all(&lib).unwrap();
    for i in 0..count {
        let mut data = vec![(i as u8).wrapping_mul(31); file_size];
        data[0] = b'/';
        data[1] = b'/';
        fs::write(inc.join(format!("header_{i:03}.h")), &data).unwrap();
    }
    fs::write(lib.join("libpkg.a"), vec![0x55u8; 256 * 1024]).unwrap();
}

fn build_key_bench(criterion: &mut Criterion) {
    let input = sample_key_input();
    criterion.bench_function("cache/build_key", |bench| {
        bench.iter(|| black_box(BuildKey::compute(black_box(&input))));
    });
}

fn capture_and_lookup_bench(criterion: &mut Criterion) {
    let stage = tempfile::tempdir().unwrap();
    let count = 50;
    let file_size = 16 * 1024;
    populate_staging(stage.path(), count, file_size);
    let total_bytes = (count * file_size + 256 * 1024) as u64;

    let mut capture_group = criterion.benchmark_group("cache/capture");
    capture_group.throughput(Throughput::Bytes(total_bytes));
    capture_group.bench_function("50_files_1MiB", |bench| {
        bench.iter_batched(
            || {
                let dir = tempfile::tempdir().unwrap();
                let cas = LocalCas::open(dir.path().join("cas")).unwrap();
                (dir, cas)
            },
            |(dir, cas)| {
                let manifest = ArtifactManifest::capture(&cas, stage.path()).unwrap();
                (dir, cas, manifest)
            },
            BatchSize::PerIteration,
        );
    });
    capture_group.finish();

    let dir = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(dir.path().join("cas")).unwrap();
    let cache = LocalBinaryCache {
        root: dir.path().join("cache"),
        cas: &cas,
    };
    let key = BuildKey::compute(&sample_key_input());
    let manifest = ArtifactManifest::capture(&cas, stage.path()).unwrap();
    cache.store(&key, &manifest).unwrap();

    criterion.bench_function("cache/lookup/50_files", |bench| {
        bench.iter(|| black_box(cache.lookup(black_box(&key)).unwrap().unwrap()));
    });

    criterion.bench_function("cache/store/50_files", |bench| {
        bench.iter_batched(
            || {
                let work = tempfile::tempdir().unwrap();
                let cas = LocalCas::open(work.path().join("cas")).unwrap();
                (work, cas)
            },
            |(work, cas)| {
                let cache = LocalBinaryCache {
                    root: work.path().join("cache"),
                    cas: &cas,
                };
                cache.store(&key, &manifest).unwrap();
                (work, cas)
            },
            BatchSize::PerIteration,
        );
    });
}

criterion_group!(benches, build_key_bench, capture_and_lookup_bench);
criterion_main!(benches);
