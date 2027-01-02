//! Writes a small trace to look at in <https://ui.perfetto.dev>:
//! `cargo run -p profiler --example sample_trace -- trace.json`.

use std::error::Error;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use memory::{MemoryTag, MemoryTracker};
use profiler::{
    FrameHistory, MemorySampler, PoolObserver, PoolSampler, Profiler, ProfilerConfig, zone,
};
use threading::{PoolConfig, ThreadPool, WorkerCount};

fn work(milliseconds: u64) {
    thread::sleep(Duration::from_millis(milliseconds));
}

fn pool(
    profiler: &Arc<Profiler>,
    config: PoolConfig,
    label: &str,
) -> Result<ThreadPool, threading::ThreadingError> {
    let observer = PoolObserver::new(Arc::clone(profiler), label);
    ThreadPool::new(config.with_observer(Arc::new(observer)))
}

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "trace.json".to_owned());
    let profiler = Arc::new(Profiler::new(ProfilerConfig::new().with_recording(true)));
    profiler.set_thread_name("main");

    let config = PoolConfig::new().with_workers(WorkerCount::Exact(3));
    let compute = pool(&profiler, config, "compute")?;
    let io = pool(&profiler, PoolConfig::io(), "io")?;
    let mut compute_counters = PoolSampler::new("compute", &compute);
    let mut io_counters = PoolSampler::new("io", &io);

    // A tracker of its own with made-up sizes, only to show the counters.
    let tracker = MemoryTracker::new();
    let mut memory_counters = MemorySampler::new();
    let mut history = FrameHistory::new(16);

    for frame in 0..8_usize {
        {
            let _tick = zone!(profiler, "tick");
            tracker.record_alloc(MemoryTag::ALL[1], 4096);
            let load = io.spawn(|| work(3));
            let jobs: Vec<_> = (0..6).map(|_| compute.spawn(|| work(2))).collect();
            {
                let _update = zone!(profiler, "update");
                work(if frame == 5 { 12 } else { 2 });
            }
            for job in jobs {
                job.wait();
            }
            load.wait();
        }
        compute_counters.sample(&profiler, &compute);
        io_counters.sample(&profiler, &io);
        memory_counters.sample(&profiler, &tracker);
        history.extend(profiler.end_frame());
    }
    history.save_chrome_trace(&path)?;
    println!("{path}");
    Ok(())
}
