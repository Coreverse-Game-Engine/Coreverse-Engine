//! Writes a small trace to look at in <https://ui.perfetto.dev>:
//! `cargo run -p profiler --example sample_trace -- trace.json`.

use std::thread;
use std::time::Duration;

use profiler::{FrameHistory, NameId, Profiler, ProfilerConfig, zone};

fn work(milliseconds: u64) {
    thread::sleep(Duration::from_millis(milliseconds));
}

fn main() -> std::io::Result<()> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "trace.json".to_owned());
    let profiler = Profiler::new(ProfilerConfig::new().with_recording(true));
    profiler.set_thread_name("main");
    let mut history = FrameHistory::new(16);
    let entities = NameId::intern("entities");

    for frame in 0..8_u32 {
        thread::scope(|scope| {
            let _frame = zone!(profiler, "tick");
            scope.spawn(|| {
                profiler.set_thread_name("loader");
                let _load = zone!(profiler, "load");
                work(3);
            });
            {
                let _update = zone!(profiler, "update");
                work(if frame == 5 { 12 } else { 2 });
            }
            profiler.counter(entities, f64::from(100 + frame * 10));
            let _render = zone!(profiler, "render");
            work(4);
        });
        history.extend(profiler.end_frame());
    }
    history.save_chrome_trace(&path)?;
    println!("{path}");
    Ok(())
}
