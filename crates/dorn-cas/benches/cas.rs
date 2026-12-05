use std::hint::black_box;

use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use dorn_cas::LocalCas;

fn put_bytes(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("cas/put_bytes");
    for size in [4 * 1024, 1024 * 1024] {
        group.throughput(Throughput::Bytes(size as u64));
        group.bench_with_input(
            BenchmarkId::from_parameter(size),
            &vec![42u8; size],
            |bench, bytes| {
                bench.iter_batched(
                    || {
                        let dir = tempfile::tempdir().unwrap();
                        let cas = LocalCas::open(dir.path()).unwrap();
                        (dir, cas)
                    },
                    |(dir, cas)| {
                        let digest = cas.put_bytes(bytes).unwrap();
                        (dir, cas, digest)
                    },
                    BatchSize::PerIteration,
                );
            },
        );
    }
    group.finish();
}

fn put_bytes_dedup(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("cas/put_bytes_dedup");
    for size in [4 * 1024, 1024 * 1024] {
        let dir = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(dir.path()).unwrap();
        let bytes = vec![42u8; size];
        cas.put_bytes(&bytes).unwrap();
        group.throughput(Throughput::Bytes(size as u64));
        group.bench_with_input(BenchmarkId::from_parameter(size), &bytes, |bench, bytes| {
            bench.iter(|| black_box(cas.put_bytes(black_box(bytes)).unwrap()));
        });
    }
    group.finish();
}

fn read_and_verify(criterion: &mut Criterion) {
    let fixtures: Vec<_> = [4 * 1024, 1024 * 1024]
        .into_iter()
        .map(|size| {
            let dir = tempfile::tempdir().unwrap();
            let cas = LocalCas::open(dir.path()).unwrap();
            let digest = cas.put_bytes(&vec![42u8; size]).unwrap();
            (size, dir, cas, digest)
        })
        .collect();
    let mut read_group = criterion.benchmark_group("cas/read");
    for (size, _dir, cas, digest) in &fixtures {
        read_group.throughput(Throughput::Bytes(*size as u64));
        read_group.bench_with_input(BenchmarkId::from_parameter(size), digest, |bench, d| {
            bench.iter(|| black_box(cas.read(black_box(d)).unwrap()));
        });
    }
    read_group.finish();

    let mut verify_group = criterion.benchmark_group("cas/verify");
    for (size, _dir, cas, digest) in &fixtures {
        verify_group.throughput(Throughput::Bytes(*size as u64));
        verify_group.bench_with_input(BenchmarkId::from_parameter(size), digest, |bench, d| {
            bench.iter(|| cas.verify(black_box(d)).unwrap());
        });
    }
    verify_group.finish();
}

criterion_group!(benches, put_bytes, put_bytes_dedup, read_and_verify);
criterion_main!(benches);
