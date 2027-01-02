//! The Chrome trace export and the capture of slow frames.
#![cfg(feature = "enabled")]

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use platform::time::ManualClock;
use profiler::{FrameHistory, NameId, Profiler, ProfilerConfig, SlowFrameCapture, zone};
use serde_json::Value;

fn setup(events: usize) -> (Arc<ManualClock>, Profiler) {
    let clock = Arc::new(ManualClock::new());
    let config = ProfilerConfig::new()
        .with_events_per_thread(events)
        .with_recording(true);
    let profiler = Profiler::with_time_source(config, Arc::clone(&clock));
    (clock, profiler)
}

fn advance(clock: &ManualClock, ns: u64) {
    clock.advance(Duration::from_nanos(ns));
}

/// A new, empty folder for one test.
fn folder(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("cv-profiler-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    path
}

fn events(json: &[u8]) -> Vec<Value> {
    let value: Value = serde_json::from_slice(json).expect("valid JSON");
    value["traceEvents"].as_array().expect("array").clone()
}

fn named<'a>(events: &'a [Value], name: &str) -> &'a Value {
    events
        .iter()
        .find(|e| e["name"] == name)
        .unwrap_or_else(|| panic!("no event {name}"))
}

#[test]
fn a_history_has_tracks_zones_marks_counters_and_frames() {
    let (clock, profiler) = setup(16);
    profiler.set_thread_name("main \"quoted\" \\ \n ü");
    advance(&clock, 1_000_500);
    {
        let _outer = zone!(profiler, "outer");
        let _inner = zone!(profiler, "inner");
        advance(&clock, 2_007);
    }
    profiler.instant(NameId::intern("mark"));
    profiler.counter(NameId::intern("bytes"), 1.5);
    profiler.counter(NameId::intern("broken"), f64::NAN);
    profiler.counter(NameId::intern("huge"), 1e300);
    let mut history = FrameHistory::new(4);
    history.extend(profiler.end_frame());

    let mut out = Vec::new();
    history.write_chrome_trace(&mut out).expect("write");
    let events = events(&out);

    let track_names: Vec<_> = events
        .iter()
        .filter(|e| e["name"] == "thread_name")
        .map(|e| (e["tid"].as_u64(), e["args"]["name"].as_str()))
        .collect();
    assert_eq!(
        track_names,
        [
            (Some(0), Some("frames")),
            (Some(1), Some("main \"quoted\" \\ \n ü")),
        ]
    );

    let outer = named(&events, "outer");
    assert_eq!(outer["ph"], "X");
    assert_eq!(outer["ts"].as_f64(), Some(1000.5));
    assert_eq!(outer["dur"].as_f64(), Some(2.007));
    assert_eq!(outer["tid"], 1);
    // The parent comes first although it was recorded last.
    let position = |name: &str| events.iter().position(|e| e["name"] == name);
    assert!(position("outer") < position("inner"));

    assert_eq!(named(&events, "mark")["ph"], "i");
    assert_eq!(named(&events, "bytes")["ph"], "C");
    assert_eq!(named(&events, "bytes")["args"]["value"].as_f64(), Some(1.5));
    assert_eq!(
        named(&events, "huge")["args"]["value"].as_f64(),
        Some(1e300)
    );
    assert!(events.iter().all(|e| e["name"] != "broken"));

    let frame = named(&events, "frame");
    assert_eq!(frame["tid"], 0);
    assert_eq!(frame["args"]["number"], 0);
    assert_eq!(frame["dur"].as_f64(), Some(1002.507));
}

#[test]
fn lost_events_are_marked() {
    let (_clock, profiler) = setup(1);
    for _ in 0..4 {
        profiler.instant(NameId::intern("full"));
    }
    let mut out = Vec::new();
    profiler
        .drain()
        .write_chrome_trace(&mut out)
        .expect("write");
    assert_eq!(named(&events(&out), "dropped events")["args"]["count"], 3);
}

#[test]
fn nothing_recorded_is_still_a_valid_file() {
    let mut out = Vec::new();
    FrameHistory::new(1)
        .write_chrome_trace(&mut out)
        .expect("write");
    assert_eq!(events(&out).len(), 1);
}

#[test]
#[cfg_attr(miri, ignore = "uses the real file system")]
fn saving_makes_folders_and_replaces_the_file() {
    let directory = folder("save");
    let path = directory.join("deeper/trace.json");
    let (_clock, profiler) = setup(4);
    profiler.instant(NameId::intern("one"));
    profiler.drain().save_chrome_trace(&path).expect("save");
    profiler.instant(NameId::intern("two"));
    profiler.drain().save_chrome_trace(&path).expect("replace");
    let saved = events(&fs::read(&path).expect("read"));
    assert!(saved.iter().any(|e| e["name"] == "two"));
    assert!(saved.iter().all(|e| e["name"] != "one"));
    let files = fs::read_dir(path.parent().expect("parent")).expect("list");
    assert_eq!(files.count(), 1, "no temporary file is left");
    fs::remove_dir_all(directory).expect("clean up");
}

#[test]
#[cfg_attr(miri, ignore = "uses the real file system")]
fn slow_frames_are_saved_without_flooding_the_folder() {
    let directory = folder("slow");
    let (clock, profiler) = setup(4);
    let mut history = FrameHistory::new(3);
    let mut slow = SlowFrameCapture::new(Duration::from_nanos(10), &directory).with_max_files(2);
    let mut saved = Vec::new();
    // Frame 0 is exactly at the threshold; from 1 on all are too slow.
    for ns in [10, 11, 11, 11, 11, 11, 11, 11, 11] {
        advance(&clock, ns);
        history.extend(profiler.end_frame());
        if let Some(path) = slow.check(&history).expect("check") {
            saved.push(path);
        }
    }
    // Frame 1, then not again until the three places of the history hold none
    // of its frames; the limit of two files stops the rest.
    assert_eq!(
        saved,
        [
            directory.join("slow-frame-1.json"),
            directory.join("slow-frame-4.json"),
        ]
    );
    let frames = events(&fs::read(&saved[1]).expect("read"))
        .iter()
        .filter(|e| e["name"] == "frame")
        .count();
    assert_eq!(frames, 3);
    fs::remove_dir_all(directory).expect("clean up");
}

#[test]
#[cfg_attr(miri, ignore = "uses the real file system")]
fn an_unwritable_folder_fails_once_not_every_frame() {
    let file = folder("not-a-folder");
    fs::write(&file, b"x").expect("write");
    let (clock, profiler) = setup(4);
    let mut history = FrameHistory::new(8);
    let mut slow = SlowFrameCapture::new(Duration::ZERO, &file);
    for (frame, expect_error) in [true, false, false].into_iter().enumerate() {
        advance(&clock, 1);
        history.extend(profiler.end_frame());
        assert_eq!(slow.check(&history).is_err(), expect_error, "frame {frame}");
    }
    fs::remove_file(file).expect("clean up");
}
