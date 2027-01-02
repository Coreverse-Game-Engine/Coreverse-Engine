//! What recording costs: `cargo bench -p profiler`. For the cost with the
//! feature compiled out, add `--no-default-features`.
//!
//! `off` is a profiler that does not record, `on` one that does. The `on`
//! benchmarks drain now and then so the buffer does not stay full.
#![allow(missing_docs)]

use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use profiler::{NameId, Profiler, ProfilerConfig, zone};

const BATCH: usize = 1000;

fn record(c: &mut Criterion) {
    let mut group = c.benchmark_group("record_1000");
    for (label, recording) in [("off", false), ("on", true)] {
        let profiler = Profiler::new(ProfilerConfig::new().with_recording(recording));
        let counter = NameId::intern("bench.counter");
        group.bench_function(format!("zone/{label}"), |b| {
            b.iter_batched(
                || drop(profiler.drain()),
                |()| {
                    for _ in 0..BATCH {
                        let _zone = black_box(zone!(profiler, "bench.zone"));
                    }
                },
                BatchSize::PerIteration,
            );
        });
        group.bench_function(format!("counter/{label}"), |b| {
            b.iter_batched(
                || drop(profiler.drain()),
                |()| {
                    for i in 0..BATCH {
                        profiler.counter(counter, black_box(i as f64));
                    }
                },
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();
}

criterion_group!(benches, record);
criterion_main!(benches);
