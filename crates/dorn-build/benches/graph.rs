use std::{collections::BTreeMap, hint::black_box};

use criterion::{Criterion, criterion_group, criterion_main};
use dorn_build::{BuildGraph, BuildUnit};
use dorn_cache::{BuildKey, BuildKeyInput};
use dorn_core::{Digest, PackageId, SourceId, Version};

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

criterion_group!(benches, topological_order);
criterion_main!(benches);
