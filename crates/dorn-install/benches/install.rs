use std::{fs, hint::black_box};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use dorn_cache::ArtifactManifest;
use dorn_cas::LocalCas;
use dorn_core::{PackageId, SourceId, Version};
use dorn_install::{InstallRequest, LinkStrategy, install, verify};

fn build_fixture(
    count: usize,
    file_size: usize,
) -> (tempfile::TempDir, LocalCas, ArtifactManifest) {
    let dir = tempfile::tempdir().unwrap();
    let stage = dir.path().join("stage");
    let inc = stage.join("include/pkg");
    let lib = stage.join("lib");
    fs::create_dir_all(&inc).unwrap();
    fs::create_dir_all(&lib).unwrap();
    for i in 0..count {
        let mut data = vec![(i as u8).wrapping_mul(17); file_size];
        data[0] = b'/';
        data[1] = b'/';
        fs::write(inc.join(format!("header_{i:03}.h")), &data).unwrap();
    }
    fs::write(lib.join("libpkg.a"), vec![0x42u8; 256 * 1024]).unwrap();
    let cas = LocalCas::open(dir.path().join("cas")).unwrap();
    let manifest = ArtifactManifest::capture(&cas, &stage).unwrap();
    (dir, cas, manifest)
}

fn install_benches(criterion: &mut Criterion) {
    let count = 50;
    let file_size = 16 * 1024;
    let total_bytes = (count * file_size + 256 * 1024) as u64;
    let (fixture_dir, cas, manifest) = build_fixture(count, file_size);
    let package = PackageId {
        name: "bench-pkg".parse().unwrap(),
        version: Version::new(1, 0, 0),
        source: SourceId::path("local").unwrap(),
    };
    let cache_root = fixture_dir.path().join("cache");

    let mut group = criterion.benchmark_group("install/materialize");
    group.throughput(Throughput::Bytes(total_bytes));
    for (label, strategies) in [
        ("copy_50_files", vec![LinkStrategy::Copy]),
        ("hardlink_50_files", vec![LinkStrategy::Hardlink]),
    ] {
        group.bench_function(label, |bench| {
            bench.iter_batched(
                || tempfile::tempdir().unwrap(),
                |dest| {
                    let req = InstallRequest {
                        prefix: dest.path().join("prefix"),
                        cache_root: cache_root.clone(),
                        packages: vec![(package.clone(), manifest.clone())],
                        strategies: strategies.clone(),
                    };
                    let receipts = install(&cas, &req).unwrap();
                    (dest, receipts)
                },
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();

    let installed_dir = tempfile::tempdir().unwrap();
    let prefix = installed_dir.path().join("prefix");
    install(
        &cas,
        &InstallRequest {
            prefix: prefix.clone(),
            cache_root: cache_root.clone(),
            packages: vec![(package, manifest)],
            strategies: vec![LinkStrategy::Copy],
        },
    )
    .unwrap();

    let mut verify_group = criterion.benchmark_group("install/verify");
    verify_group.throughput(Throughput::Bytes(total_bytes));
    verify_group.bench_function("50_files", |bench| {
        bench.iter(|| verify(black_box(&prefix), black_box(&cache_root)).unwrap());
    });
    verify_group.finish();
}

criterion_group!(benches, install_benches);
criterion_main!(benches);
