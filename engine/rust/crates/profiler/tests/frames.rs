//! Frame boundaries and statistics, checked exactly on a manual clock.
#![cfg(feature = "enabled")]

use std::sync::Arc;
use std::time::Duration;

use platform::time::ManualClock;
use profiler::{Distribution, FrameHistory, NameId, Profiler, ProfilerConfig, ZoneStats, zone};

fn setup() -> (Arc<ManualClock>, Profiler) {
    let clock = Arc::new(ManualClock::new());
    let config = ProfilerConfig::new().with_recording(true);
    let profiler = Profiler::with_time_source(config, Arc::clone(&clock));
    (clock, profiler)
}

fn advance(clock: &ManualClock, ns: u64) {
    clock.advance(Duration::from_nanos(ns));
}

fn stats_of<'a>(stats: &'a [ZoneStats], name: &str) -> &'a ZoneStats {
    stats
        .iter()
        .find(|s| s.name.name() == name)
        .unwrap_or_else(|| panic!("no stats for {name}"))
}

#[test]
fn boundaries_split_the_events() {
    let (clock, profiler) = setup();
    advance(&clock, 5);
    profiler.instant(NameId::intern("first"));
    advance(&clock, 5);
    let first = profiler.end_frame().expect("frame");
    profiler.instant(NameId::intern("second"));
    advance(&clock, 7);
    let second = profiler.end_frame().expect("frame");

    assert_eq!((first.number, first.start_ns, first.end_ns), (0, 0, 10));
    assert_eq!((second.number, second.start_ns, second.end_ns), (1, 10, 17));
    assert_eq!(second.duration_ns(), 7);
    assert_eq!(first.capture.event_count(), 1);
    assert_eq!(second.capture.event_count(), 1);
}

#[test]
fn a_zone_belongs_to_the_frame_it_ends_in() {
    let (clock, profiler) = setup();
    let long = zone!(profiler, "long");
    advance(&clock, 3);
    assert_eq!(
        profiler.end_frame().expect("frame").capture.event_count(),
        0
    );
    advance(&clock, 4);
    drop(long);
    let mut history = FrameHistory::new(4);
    history.extend(profiler.end_frame());
    assert_eq!(history.zone_stats()[0].total_ns, 7);
}

#[test]
fn off_gives_no_frames_but_moves_the_boundary() {
    let (clock, profiler) = setup();
    profiler.set_recording(false);
    advance(&clock, 100);
    assert!(profiler.end_frame().is_none());
    profiler.set_recording(true);
    advance(&clock, 10);
    let frame = profiler.end_frame().expect("frame");
    assert_eq!((frame.number, frame.duration_ns()), (1, 10));
}

#[test]
fn what_is_left_when_recording_stops_still_comes_out() {
    let (_clock, profiler) = setup();
    profiler.instant(NameId::intern("last"));
    profiler.set_recording(false);
    assert_eq!(
        profiler.end_frame().expect("frame").capture.event_count(),
        1
    );
    assert!(profiler.end_frame().is_none());
}

/// root [0, 20] { a [2, 12] { b [4, 7] }, a [12, 15] }
#[test]
fn self_time_takes_out_direct_children_only() {
    let (clock, profiler) = setup();
    {
        let _root = zone!(profiler, "root");
        advance(&clock, 2);
        {
            let _a = zone!(profiler, "a");
            advance(&clock, 2);
            {
                let _b = zone!(profiler, "b");
                advance(&clock, 3);
            }
            advance(&clock, 5);
        }
        {
            let _a = zone!(profiler, "a");
            advance(&clock, 3);
        }
        advance(&clock, 5);
    }
    let mut history = FrameHistory::new(1);
    history.extend(profiler.end_frame());
    let stats = history.zone_stats();

    let times: Vec<_> = stats
        .iter()
        .map(|s| (s.name.name(), s.calls, s.total_ns, s.self_ns))
        .collect();
    // Most self time first.
    assert_eq!(
        times,
        [("a", 2, 13, 10), ("root", 1, 20, 7), ("b", 1, 3, 3)]
    );
}

#[test]
fn zones_without_any_time_between_them_still_nest() {
    let (clock, profiler) = setup();
    {
        let _outer = zone!(profiler, "same.outer");
        let _inner = zone!(profiler, "same.inner");
        advance(&clock, 4);
    }
    let mut history = FrameHistory::new(1);
    history.extend(profiler.end_frame());
    let stats = history.zone_stats();
    assert_eq!(stats_of(&stats, "same.outer").self_ns, 0);
    assert_eq!(stats_of(&stats, "same.inner").self_ns, 4);
}

#[test]
fn threads_do_not_nest_into_each_other() {
    let (clock, profiler) = setup();
    {
        let _main = zone!(profiler, "on.main");
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let _worker = zone!(profiler, "on.worker");
                advance(&clock, 6);
            });
        });
    }
    let mut history = FrameHistory::new(1);
    history.extend(profiler.end_frame());
    let stats = history.zone_stats();
    assert_eq!(stats_of(&stats, "on.main").self_ns, 6);
    assert_eq!(stats_of(&stats, "on.worker").self_ns, 6);
}

#[test]
fn per_call_and_per_frame_distributions() {
    let (clock, profiler) = setup();
    let mut history = FrameHistory::new(8);
    // Frame 0: nothing of "late". Frame 1: 10 + 20. Frame 2: 60.
    for calls in [&[][..], &[10, 20], &[60]] {
        for &ns in calls {
            let _zone = zone!(profiler, "late");
            advance(&clock, ns);
        }
        advance(&clock, 1);
        history.extend(profiler.end_frame());
    }
    let stats = history.zone_stats();
    let late = stats_of(&stats, "late");
    assert_eq!(late.frames_present, 2);
    assert_eq!(
        late.per_call,
        Distribution {
            min_ns: 10,
            mean_ns: 30,
            max_ns: 60,
            p50_ns: 20,
            p95_ns: 60,
            p99_ns: 60,
        }
    );
    assert_eq!(
        (
            late.per_frame.min_ns,
            late.per_frame.p50_ns,
            late.per_frame.mean_ns
        ),
        (0, 30, 30)
    );
    let frames = history.frame_time().expect("frames");
    assert_eq!((frames.min_ns, frames.p50_ns, frames.max_ns), (1, 31, 61));
}

#[test]
fn percentiles_are_nearest_rank() {
    let (clock, profiler) = setup();
    let mut history = FrameHistory::new(200);
    for ns in (1..=100).rev() {
        advance(&clock, ns);
        history.extend(profiler.end_frame());
    }
    let frames = history.frame_time().expect("frames");
    assert_eq!(
        (frames.p50_ns, frames.p95_ns, frames.p99_ns, frames.mean_ns),
        (50, 95, 99, 50)
    );
}

#[test]
fn the_history_keeps_the_last_frames() {
    let (clock, profiler) = setup();
    let mut history = FrameHistory::new(3);
    let mut none = FrameHistory::new(0);
    for _ in 0..5 {
        advance(&clock, 1);
        let frame = profiler.end_frame().expect("frame");
        none.push(frame.clone());
        history.push(frame);
    }
    let numbers: Vec<_> = history.frames().map(|f| f.number).collect();
    assert_eq!(numbers, [2, 3, 4]);
    assert_eq!(history.latest().map(|f| f.number), Some(4));
    assert!(none.is_empty());
    history.clear();
    assert!(history.frame_time().is_none());
    assert!(history.zone_stats().is_empty());
}
