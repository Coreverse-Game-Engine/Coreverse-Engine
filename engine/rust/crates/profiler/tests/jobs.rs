//! Thread pools and memory counters on the timeline.
#![cfg(feature = "enabled")]

use std::sync::Arc;

use memory::{MemoryTag, MemoryTracker};
use profiler::{
    Capture, EventKind, FrameHistory, MemorySampler, PoolObserver, PoolSampler, Profiler,
    ProfilerConfig, zone,
};
use threading::{JobPriority, PoolConfig, ThreadPool, WorkerCount};

fn profiler() -> Arc<Profiler> {
    Arc::new(Profiler::new(ProfilerConfig::new().with_recording(true)))
}

fn pool(profiler: &Arc<Profiler>, config: PoolConfig, label: &str) -> ThreadPool {
    let observer = PoolObserver::new(Arc::clone(profiler), label);
    ThreadPool::new(config.with_observer(Arc::new(observer))).expect("pool")
}

fn names_on<'a>(capture: &'a Capture, thread_prefix: &str) -> Vec<&'a str> {
    capture
        .threads
        .iter()
        .filter(|t| t.name.starts_with(thread_prefix))
        .flat_map(|t| &t.events)
        .map(|e| e.name.name())
        .collect()
}

fn counters(capture: &Capture) -> Vec<(&str, f64)> {
    capture
        .threads
        .iter()
        .flat_map(|t| &t.events)
        .filter_map(|e| match e.kind {
            EventKind::Counter { value } => Some((e.name.name(), value)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_compute_and_the_io_pool_are_told_apart() {
    let profiler = profiler();
    let config = PoolConfig::new().with_workers(WorkerCount::Exact(2));
    let compute = pool(&profiler, config, "compute");
    let io = pool(&profiler, PoolConfig::io(), "io");
    for _ in 0..8 {
        compute.spawn(|| ()).wait();
        io.spawn(|| ()).wait();
    }
    // The workers have finished their hooks when the pools are gone.
    drop((compute, io));
    let capture = profiler.drain();

    let all: Vec<&str> = capture
        .threads
        .iter()
        .flat_map(|t| &t.events)
        .map(|e| e.name.name())
        .collect();
    let count = |name: &str| all.iter().filter(|n| **n == name).count();
    assert_eq!(count("compute job"), 8);
    assert_eq!(count("io job"), 8);
    // No job of one pool on a worker of the other. (The waiting test thread
    // may have run some itself, so the workers need not hold all of them.)
    assert!(
        names_on(&capture, "cv-io")
            .iter()
            .all(|n| n.starts_with("io "))
    );
}

#[test]
fn priorities_have_their_own_names_and_zones_nest_in_their_job() {
    let profiler = profiler();
    // No workers: every job runs on this thread, in a known way.
    let pool = pool(
        &profiler,
        PoolConfig::new().with_workers(WorkerCount::Exact(0)),
        "solo",
    );
    let inner = Arc::clone(&profiler);
    pool.spawn_with_priority(JobPriority::High, move || {
        let _work = zone!(inner, "work");
        std::thread::sleep(std::time::Duration::from_millis(2));
    })
    .wait();
    pool.spawn_with_priority(JobPriority::Low, || ()).wait();
    drop(pool);

    let mut history = FrameHistory::new(1);
    history.extend(profiler.end_frame());
    let stats = history.zone_stats();
    let of = |name: &str| {
        stats
            .iter()
            .find(|s| s.name.name() == name)
            .unwrap_or_else(|| panic!("no {name}"))
    };
    assert_eq!(of("solo job (low)").calls, 1);
    let job = of("solo job (high)");
    assert_eq!(job.self_ns, job.total_ns - of("work").total_ns);
}

#[test]
fn a_pool_sample_counts_since_the_previous_one() {
    let profiler = profiler();
    // No observer, so that the counters are all that is recorded.
    let pool =
        ThreadPool::new(PoolConfig::new().with_workers(WorkerCount::Exact(0))).expect("pool");
    pool.spawn(|| ()).wait();
    let mut sampler = PoolSampler::new("sampled", &pool);

    profiler.set_recording(false);
    pool.spawn(|| ()).wait();
    sampler.sample(&profiler, &pool);
    profiler.set_recording(true);

    for _ in 0..3 {
        pool.spawn(|| ()).wait();
    }
    sampler.sample(&profiler, &pool);
    let capture = profiler.drain();
    let values = counters(&capture);
    assert_eq!(values.len(), 4);
    assert_eq!(values[0], ("sampled jobs", 3.0));
}

#[test]
fn memory_in_use_is_a_counter_per_used_tag() {
    let profiler = profiler();
    let tracker = MemoryTracker::new();
    let tag = MemoryTag::ALL[1];
    tracker.record_alloc(tag, 300);
    tracker.record_dealloc(tag, 100);
    let mut sampler = MemorySampler::new();
    sampler.sample(&profiler, &tracker);
    let capture = profiler.drain();
    let tag_name = format!("memory {tag} bytes");
    assert_eq!(
        counters(&capture),
        [("memory total bytes", 200.0), (tag_name.as_str(), 200.0)]
    );
}
