//! What a profiler records and what draining it returns.

use crate::name::NameId;

/// What an [`Event`] is.
#[derive(Copy, Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum EventKind {
    /// A span of time that starts at [`Event::time_ns`].
    Zone {
        /// How long it lasted, in nanoseconds.
        duration_ns: u64,
    },
    /// Something that happened at [`Event::time_ns`].
    Instant,
    /// The value of a counter at [`Event::time_ns`].
    Counter {
        /// The value.
        value: f64,
    },
}

/// One recorded event.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Event {
    /// What it is called.
    pub name: NameId,
    /// When it happened (a zone: when it started), in nanoseconds since the
    /// origin of the profiler's time source.
    pub time_ns: u64,
    /// What it is.
    pub kind: EventKind,
}

/// The events of one thread.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadCapture {
    /// Numbers the threads of a profiler from 0, in the order they first
    /// appeared. Never reused.
    pub thread: u64,
    /// The name of the thread.
    pub name: String,
    /// The events in the order they were **recorded**. A zone is recorded when
    /// it ends, so an inner zone comes before the zone around it; sort by
    /// [`Event::time_ns`] for the order of the starts.
    pub events: Vec<Event>,
    /// How many events were lost since the previous drain because the buffer
    /// was full.
    pub dropped: u64,
}

/// Everything a drain took out of a profiler.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Capture {
    /// The threads that recorded or lost something since the previous drain,
    /// ordered by [`ThreadCapture::thread`].
    pub threads: Vec<ThreadCapture>,
}

impl Capture {
    /// The number of events of all threads.
    #[must_use]
    pub fn event_count(&self) -> usize {
        self.threads.iter().map(|t| t.events.len()).sum()
    }

    /// The number of lost events of all threads.
    #[must_use]
    pub fn dropped_count(&self) -> u64 {
        self.threads.iter().map(|t| t.dropped).sum()
    }
}
