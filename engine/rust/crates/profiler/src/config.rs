//! How a profiler is set up.

/// Settings of a [`Profiler`](crate::Profiler).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ProfilerConfig {
    events_per_thread: usize,
    recording: bool,
}

impl ProfilerConfig {
    /// The default capacity of a thread's buffer, in events.
    pub const DEFAULT_EVENTS_PER_THREAD: usize = 16 * 1024;

    /// The default settings: [`Self::DEFAULT_EVENTS_PER_THREAD`], not recording.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            events_per_thread: Self::DEFAULT_EVENTS_PER_THREAD,
            recording: false,
        }
    }

    /// Sets how many events each thread can hold between two drains. The
    /// memory is allocated when a thread records for the first time.
    #[must_use]
    pub const fn with_events_per_thread(mut self, events: usize) -> Self {
        self.events_per_thread = events;
        self
    }

    /// Sets whether the profiler records from the start.
    #[must_use]
    pub const fn with_recording(mut self, recording: bool) -> Self {
        self.recording = recording;
        self
    }

    /// The capacity of a thread's buffer, in events.
    #[must_use]
    pub const fn events_per_thread(&self) -> usize {
        self.events_per_thread
    }

    /// Whether the profiler records from the start.
    #[must_use]
    pub const fn recording(&self) -> bool {
        self.recording
    }
}

impl Default for ProfilerConfig {
    fn default() -> Self {
        Self::new()
    }
}
