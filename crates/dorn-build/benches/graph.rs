use std::{collections::BTreeMap, hint::black_box};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use dorn_build::{BuildGraph, BuildUnit, staging::stage_source};
use dorn_cache::{BuildKey, BuildKeyInput};
use dorn_cas::LocalCas;
use dorn_core::{Digest, PackageId, SourceId, Version};
use flate2::{Compression, write::GzEncoder};

fn topological_order(criterion: &mut Criterion) {
    let package = PackageId {
        name: "benchmark".parse().unwrap(),
        version: Version::new(1, 0, 0),
        source: SourceId::path("source").unwrap(),
    };
    let key = BuildKey::compute(&BuildKeyInput {
        package: package.clone(),
        source_checksum: Digest::of(b"source"),
        abi_fingerprint: Digest::of(b"abi"),
        options: BTreeMap::new(),
        dependency_keys: Vec::new(),
    });
    let graph = BuildGraph {
        units: (0..10_000)
            .map(|index| BuildUnit {
                package: package.clone(),
                key,
                deps: if index < 100 {
                    Vec::new()
                } else {
                    let previous_layer = (index / 100 - 1) * 100;
                    let column = index % 100;
                    vec![previous_layer + column, previous_layer + (column + 1) % 100]
                },
            })
            .collect(),
    };
    criterion.bench_function("build/topological_order/10000", |bench| {
        bench.iter(|| black_box(&graph).topological_order().unwrap());
    });
}

fn stage_source_tar_gz(criterion: &mut Criterion) {
    let dir = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(dir.path().join("cas")).unwrap();
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    {
        let mut builder = tar::Builder::new(&mut encoder);
        let payload = vec![b'x'; 20 * 1024];
        for i in 0..50 {
            let mut header = tar::Header::new_gnu();
            header.set_size(payload.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(1_700_000_000);
            header.set_cksum();
            builder
                .append_data(
                    &mut header,
                    format!("pkg-1.0.0/include/header_{i:02}.h"),
                    payload.as_slice(),
                )
                .unwrap();
        }
        builder.finish().unwrap();
    }
    let archive_bytes = encoder.finish().unwrap();
    let digest = cas.put_bytes(&archive_bytes).unwrap();

    let mut group = criterion.benchmark_group("build/stage_source");
    group.throughput(Throughput::Bytes(50 * 20 * 1024));
    group.bench_function("tar_gz_50_files", |bench| {
        bench.iter_batched(
            || tempfile::tempdir().unwrap(),
            |work| {
                let dest = work.path().join("src");
                let staged = stage_source(&cas, &digest, &dest).unwrap();
                (work, staged)
            },
            BatchSize::PerIteration,
        );
    });
    group.finish();
}

criterion_group!(benches, topological_order, stage_source_tar_gz);
criterion_main!(benches);
