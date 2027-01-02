//! Without the feature `enabled` nothing can be recorded.
#![cfg(not(feature = "enabled"))]

use profiler::{NameId, Profiler, ProfilerConfig, zone};

#[test]
fn recording_cannot_be_switched_on() {
    let profiler = Profiler::new(ProfilerConfig::new().with_recording(true));
    profiler.set_recording(true);
    assert!(!profiler.is_recording());
    {
        let _zone = zone!(profiler, "disabled");
        profiler.instant(NameId::intern("disabled"));
        profiler.set_thread_name("disabled");
    }
    assert!(profiler.end_frame().is_none());
    assert!(profiler.drain().threads.is_empty());
}
