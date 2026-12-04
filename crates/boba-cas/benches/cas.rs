use boba_cas::LocalCas;
use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};

fn put_bytes(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("cas/put_bytes");
    for size in [4 * 1024, 1024 * 1024] {
        group.throughput(Throughput::Bytes(size as u64));
        group.bench_with_input(
            BenchmarkId::from_parameter(size),
            &vec![42; size],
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

criterion_group!(benches, put_bytes);
criterion_main!(benches);
