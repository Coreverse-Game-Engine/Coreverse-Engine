//! Statistics over recorded zones.

use crate::event::{Event, EventKind};
use crate::name::NameId;

/// A summary of a set of durations, in nanoseconds.
///
/// Percentiles use the nearest-rank method: `p95_ns` is the smallest value that
/// at least 95 % of the values are less than or equal to. Every percentile is
/// therefore one of the values.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Distribution {
    /// The smallest value.
    pub min_ns: u64,
    /// The average, rounded down.
    pub mean_ns: u64,
    /// The largest value.
    pub max_ns: u64,
    /// The median.
    pub p50_ns: u64,
    /// The 95th percentile.
    pub p95_ns: u64,
    /// The 99th percentile.
    pub p99_ns: u64,
}

impl Distribution {
    /// `None` when there are no values.
    pub(crate) fn of(mut values: Vec<u64>) -> Option<Self> {
        values.sort_unstable();
        let min_ns = *values.first()?;
        let max_ns = *values.last()?;
        let sum: u128 = values.iter().map(|&v| u128::from(v)).sum();
        let mean = sum / values.len() as u128;
        let percentile = |p: usize| values[(values.len() * p).div_ceil(100) - 1];
        Some(Self {
            min_ns,
            // The average is never larger than the largest value.
            mean_ns: u64::try_from(mean).unwrap_or(max_ns),
            max_ns,
            p50_ns: percentile(50),
            p95_ns: percentile(95),
            p99_ns: percentile(99),
        })
    }
}

/// What the zones of one name did over the frames of a
/// [`FrameHistory`](crate::FrameHistory).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ZoneStats {
    /// The name.
    pub name: NameId,
    /// How many zones ended.
    pub calls: u64,
    /// The sum of their durations. A zone inside a zone of the same name
    /// (recursion) counts in both.
    pub total_ns: u64,
    /// The time spent in them and in no zone inside them, on the same thread.
    pub self_ns: u64,
    /// In how many frames the name appeared.
    pub frames_present: usize,
    /// The durations of single zones.
    pub per_call: Distribution,
    /// The total per frame, over **all** frames of the history: a frame without
    /// the zone counts as 0.
    pub per_frame: Distribution,
}

/// The self time of every zone of one thread, at the index of its event (0 for
/// other events): its duration without the zones directly inside it.
///
/// Nesting is found from the times. Zones whose parent is not in `events` (it
/// ended in a later frame, or was dropped) are roots here.
pub(crate) fn self_times(events: &[Event]) -> Vec<u64> {
    let mut zones: Vec<(u64, u64, usize)> = events
        .iter()
        .enumerate()
        .filter_map(|(index, event)| match event.kind {
            EventKind::Zone { duration_ns } => Some((
                event.time_ns,
                event.time_ns.saturating_add(duration_ns),
                index,
            )),
            _ => None,
        })
        .collect();
    // Outer zones first: earlier start, then later end, then (equal times)
    // recorded later, because an inner zone ends first.
    zones.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(b.2.cmp(&a.2)));

    let mut result = vec![0; events.len()];
    let mut open: Vec<(u64, usize)> = Vec::new();
    for (start, end, index) in zones {
        // Leave the zones that do not contain this one.
        while open
            .last()
            .is_some_and(|&(open_end, _)| start >= open_end || end > open_end)
        {
            open.pop();
        }
        let duration = end - start;
        result[index] = duration;
        if let Some(&(_, parent)) = open.last() {
            result[parent] = result[parent].saturating_sub(duration);
        }
        open.push((end, index));
    }
    result
}
