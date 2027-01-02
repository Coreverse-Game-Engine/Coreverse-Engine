//! The link to `memory`: bytes in use as counters.

use memory::{MemoryTag, MemoryTracker};

use crate::name::NameId;
use crate::profiler::Profiler;

/// Records the bytes in use of a [`MemoryTracker`] as counters:
/// `memory total bytes` and `memory <tag> bytes` for every tag that has
/// allocated something. Call [`Self::sample`] once per frame, before
/// [`Profiler::end_frame`].
///
/// A tracker only knows what is reported to it, for example by a
/// [`TrackingAllocator`](memory::TrackingAllocator);
/// [`memory::global_tracker`] is the one of the process.
#[derive(Debug)]
pub struct MemorySampler {
    total: NameId,
    /// Interned when a tag is first used, in the order of `MemoryTag::ALL`.
    tags: [Option<NameId>; MemoryTag::COUNT],
}

impl MemorySampler {
    /// A new sampler.
    #[must_use]
    pub fn new() -> Self {
        Self {
            total: NameId::intern("memory total bytes"),
            tags: [None; MemoryTag::COUNT],
        }
    }

    /// Records the counters, if the profiler is recording.
    #[allow(clippy::cast_precision_loss)] // exact up to 8 PiB
    pub fn sample(&mut self, profiler: &Profiler, tracker: &MemoryTracker) {
        if !profiler.is_recording() {
            return;
        }
        profiler.counter(self.total, tracker.total().current.bytes() as f64);
        for (&tag, name) in MemoryTag::ALL.iter().zip(&mut self.tags) {
            let stats = tracker.stats(tag);
            if stats.allocations == 0 {
                continue;
            }
            let name = *name.get_or_insert_with(|| NameId::intern(&format!("memory {tag} bytes")));
            profiler.counter(name, stats.current.bytes() as f64);
        }
    }
}

impl Default for MemorySampler {
    fn default() -> Self {
        Self::new()
    }
}
