//! Frames and the history of the last frames.

use std::collections::{HashMap, VecDeque};

use crate::event::{Capture, EventKind};
use crate::name::NameId;
use crate::stats::{Distribution, ZoneStats, self_times};

/// One frame: the time between two calls of
/// [`Profiler::end_frame`](crate::Profiler::end_frame) and what was recorded
/// in it.
///
/// An event belongs to the frame in which it was **recorded**, and a zone is
/// recorded when it ends. A zone that crosses a boundary therefore counts,
/// with its whole duration, in the frame where it ends.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    /// Numbers the boundaries of a profiler from 0. A boundary that gave no
    /// frame (nothing recorded, recording off) uses up a number too.
    pub number: u64,
    /// The previous boundary (for the first one: when the profiler was made),
    /// in nanoseconds since the origin of the time source.
    pub start_ns: u64,
    /// This boundary.
    pub end_ns: u64,
    /// The events of all threads.
    pub capture: Capture,
}

impl Frame {
    /// How long the frame lasted.
    #[must_use]
    pub fn duration_ns(&self) -> u64 {
        self.end_ns.saturating_sub(self.start_ns)
    }
}

/// The values collected for one zone name while walking the frames.
#[derive(Default)]
struct Samples {
    calls: Vec<u64>,
    self_ns: u64,
    per_frame: Vec<u64>,
    in_current_frame: u64,
    seen_in_current_frame: bool,
    frames_present: usize,
}

/// The last frames, at most [`capacity`](Self::capacity) of them, and the
/// statistics over them.
///
/// ```
/// use profiler::{FrameHistory, Profiler, ProfilerConfig, zone};
///
/// let profiler = Profiler::new(ProfilerConfig::new().with_recording(true));
/// let mut history = FrameHistory::new(120);
/// for _ in 0..3 {
///     {
///         let _update = zone!(profiler, "update");
///     }
///     history.extend(profiler.end_frame());
/// }
/// # #[cfg(feature = "enabled")]
/// assert_eq!(history.zone_stats()[0].calls, 3);
/// ```
#[derive(Clone, Debug)]
pub struct FrameHistory {
    frames: VecDeque<Frame>,
    capacity: usize,
}

impl FrameHistory {
    /// A history that keeps the last `capacity` frames; 0 keeps none.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            frames: VecDeque::new(),
            capacity,
        }
    }

    /// Adds a frame and forgets the oldest one when the history is full.
    pub fn push(&mut self, frame: Frame) {
        if self.capacity == 0 {
            return;
        }
        if self.frames.len() == self.capacity {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }

    /// The frames, oldest first.
    pub fn frames(&self) -> impl ExactSizeIterator<Item = &Frame> + DoubleEndedIterator {
        self.frames.iter()
    }

    /// The newest frame.
    #[must_use]
    pub fn latest(&self) -> Option<&Frame> {
        self.frames.back()
    }

    /// The number of frames held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Whether no frame is held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// The most frames the history holds.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Forgets all frames.
    pub fn clear(&mut self) {
        self.frames.clear();
    }

    /// The durations of the frames, or `None` when there are none.
    #[must_use]
    pub fn frame_time(&self) -> Option<Distribution> {
        Distribution::of(self.frames.iter().map(Frame::duration_ns).collect())
    }

    /// Statistics of every zone name in the history, over all threads, the
    /// name with the most self time first.
    ///
    /// Computed from the stored events on each call, so ask for it when it is
    /// shown or saved, not for every zone. Events that were dropped are missing
    /// here too, and a parent whose children were dropped gets their time as
    /// its own.
    #[must_use]
    pub fn zone_stats(&self) -> Vec<ZoneStats> {
        let mut zones: HashMap<NameId, Samples> = HashMap::new();
        for (index, frame) in self.frames.iter().enumerate() {
            for thread in &frame.capture.threads {
                for (event, self_ns) in thread.events.iter().zip(self_times(&thread.events)) {
                    let EventKind::Zone { duration_ns } = event.kind else {
                        continue;
                    };
                    let samples = zones.entry(event.name).or_insert_with(|| Samples {
                        // The zone was in none of the earlier frames.
                        per_frame: vec![0; index],
                        ..Samples::default()
                    });
                    samples.calls.push(duration_ns);
                    samples.self_ns = samples.self_ns.saturating_add(self_ns);
                    samples.in_current_frame = samples.in_current_frame.saturating_add(duration_ns);
                    samples.seen_in_current_frame = true;
                }
            }
            for samples in zones.values_mut() {
                samples.per_frame.push(samples.in_current_frame);
                samples.frames_present += usize::from(samples.seen_in_current_frame);
                samples.in_current_frame = 0;
                samples.seen_in_current_frame = false;
            }
        }
        let mut stats: Vec<ZoneStats> = zones
            .into_iter()
            .filter_map(|(name, samples)| {
                let calls = samples.calls.len() as u64;
                let total_ns = samples
                    .calls
                    .iter()
                    .fold(0_u64, |sum, &d| sum.saturating_add(d));
                Some(ZoneStats {
                    name,
                    calls,
                    total_ns,
                    self_ns: samples.self_ns,
                    frames_present: samples.frames_present,
                    per_call: Distribution::of(samples.calls)?,
                    per_frame: Distribution::of(samples.per_frame)?,
                })
            })
            .collect();
        stats.sort_by(|a, b| {
            b.self_ns
                .cmp(&a.self_ns)
                .then_with(|| a.name.name().cmp(b.name.name()))
        });
        stats
    }
}

impl Extend<Frame> for FrameHistory {
    fn extend<T: IntoIterator<Item = Frame>>(&mut self, frames: T) {
        for frame in frames {
            self.push(frame);
        }
    }
}
