//! `profiler`: records what the engine does, thread by thread.
//!
//! A [`Profiler`] is an ordinary object (there is no global one). Code records
//! into it from any thread:
//!
//! * **zones**: a span of time, from the creation of a [`ZoneGuard`] to its drop;
//! * **instant events**: something that happened at one moment;
//! * **counters**: the value of something at one moment.
//!
//! Each thread writes into a buffer of its own with a fixed capacity, so threads
//! do not contend with each other. A full buffer **drops the new event** and
//! counts it; recording never grows memory and never waits for a reader.
//! [`Profiler::drain`] takes everything recorded so far as a [`Capture`].
//!
//! A program with a main loop calls [`Profiler::end_frame`] once per iteration
//! instead and keeps the last frames in a [`FrameHistory`], which gives the
//! frame times and per zone the call count, total and self time and
//! [percentiles](Distribution).
//!
//! [`FrameHistory`] and [`Capture`] can be saved as a Chrome trace ([`trace`]),
//! and [`SlowFrameCapture`] does that by itself when a frame is too slow.
//!
//! [`PoolObserver`] puts the jobs of a `threading` pool on the timeline,
//! [`PoolSampler`] and [`MemorySampler`] add pool statistics and memory use as
//! counters.
//!
//! Recording is **off** until it is switched on ([`Profiler::set_recording`] or
//! [`ProfilerConfig::with_recording`]). Without the cargo feature `enabled`
//! (on by default) it cannot be switched on and the calls compile to nothing.
//! Cargo features are additive: one dependant that enables `enabled` enables it
//! for the whole build.
//!
//! ```
//! use profiler::{Profiler, ProfilerConfig, zone};
//!
//! let profiler = Profiler::new(ProfilerConfig::new().with_recording(true));
//! {
//!     let _frame = zone!(profiler, "frame");
//!     let _physics = zone!(profiler, "physics");
//! }
//! let capture = profiler.drain();
//! # #[cfg(feature = "enabled")]
//! assert_eq!(capture.event_count(), 2);
//! ```

mod buffer;
mod config;
mod event;
mod frame;
mod jobs;
mod memory_counters;
mod name;
mod profiler;
mod slow;
mod stats;
pub mod trace;

pub use config::ProfilerConfig;
pub use event::{Capture, Event, EventKind, ThreadCapture};
pub use frame::{Frame, FrameHistory};
pub use jobs::{PoolObserver, PoolSampler};
pub use memory_counters::MemorySampler;
pub use name::NameId;
pub use profiler::{Profiler, ZoneGuard};
pub use slow::SlowFrameCapture;
pub use stats::{Distribution, ZoneStats};

/// Starts a zone with a fixed name and returns its [`ZoneGuard`].
///
/// The name is interned once per call site, the first time the site runs while
/// recording is on. The guard must be bound to a named variable
/// (`let _zone = ...`): `let _ = ...` drops it at once.
#[macro_export]
macro_rules! zone {
    ($profiler:expr, $name:expr) => {
        $profiler.zone_with(|| {
            static NAME: ::std::sync::OnceLock<$crate::NameId> = ::std::sync::OnceLock::new();
            *NAME.get_or_init(|| $crate::NameId::intern($name))
        })
    };
}
