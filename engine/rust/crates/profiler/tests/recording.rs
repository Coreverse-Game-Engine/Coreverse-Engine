//! Recording and draining through the public API, on a manual clock.
#![cfg(feature = "enabled")]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use platform::time::ManualClock;
use profiler::{EventKind, NameId, Profiler, ProfilerConfig, zone};

fn setup(events: usize) -> (Arc<ManualClock>, Profiler) {
    let clock = Arc::new(ManualClock::new());
    let config = ProfilerConfig::new()
        .with_events_per_thread(events)
        .with_recording(true);
    let profiler = Profiler::with_time_source(config, Arc::clone(&clock));
    (clock, profiler)
}

fn ns(n: u64) -> Duration {
    Duration::from_nanos(n)
}

#[test]
fn names_are_interned_once() {
    let a = NameId::intern("intern.a");
    assert_eq!(a, NameId::intern(&String::from("intern.a")));
    assert_ne!(a, NameId::intern("intern.b"));
    assert_eq!(a.name(), "intern.a");
}

#[test]
fn nested_zones_have_their_times() {
    let (clock, profiler) = setup(16);
    {
        let _outer = zone!(profiler, "outer");
        clock.advance(ns(10));
        {
            let _inner = zone!(profiler, "inner");
            clock.advance(ns(5));
        }
        clock.advance(ns(1));
    }
    let capture = profiler.drain();
    let events = &capture.threads[0].events;
    let seen: Vec<_> = events
        .iter()
        .map(|e| (e.name.name(), e.time_ns, e.kind))
        .collect();
    assert_eq!(
        seen,
        [
            ("inner", 10, EventKind::Zone { duration_ns: 5 }),
            ("outer", 0, EventKind::Zone { duration_ns: 16 }),
        ]
    );
}

#[test]
fn instants_and_counters() {
    let (clock, profiler) = setup(16);
    clock.advance(ns(3));
    profiler.instant(NameId::intern("loaded"));
    profiler.counter(NameId::intern("bytes"), 42.0);
    let capture = profiler.drain();
    let kinds: Vec<_> = capture.threads[0].events.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [EventKind::Instant, EventKind::Counter { value: 42.0 }]
    );
    assert!(capture.threads[0].events.iter().all(|e| e.time_ns == 3));
}

#[test]
fn nothing_is_recorded_while_off() {
    let profiler = Profiler::new(ProfilerConfig::new());
    assert!(!profiler.is_recording());
    {
        let _zone = profiler.zone_with(|| panic!("the name must not be asked for"));
        profiler.instant(NameId::intern("off"));
        profiler.counter(NameId::intern("off"), 1.0);
    }
    assert_eq!(profiler.drain().event_count(), 0);
}

#[test]
fn a_zone_follows_the_state_at_its_start() {
    let (_clock, profiler) = setup(16);
    let started_on = zone!(profiler, "started on");
    profiler.set_recording(false);
    let started_off = zone!(profiler, "started off");
    profiler.set_recording(true);
    drop(started_off);
    drop(started_on);
    let capture = profiler.drain();
    assert_eq!(capture.event_count(), 1);
    assert_eq!(capture.threads[0].events[0].name.name(), "started on");
}

#[test]
fn an_open_zone_shows_up_in_a_later_drain() {
    let (_clock, profiler) = setup(16);
    let open = zone!(profiler, "long");
    assert_eq!(profiler.drain().event_count(), 0);
    drop(open);
    assert_eq!(profiler.drain().event_count(), 1);
}

#[test]
fn a_full_buffer_drops_new_events_and_counts_them() {
    let (_clock, profiler) = setup(2);
    for value in 0..5 {
        profiler.counter(NameId::intern("full"), f64::from(value));
    }
    let first = profiler.drain();
    assert_eq!(first.event_count(), 2);
    assert_eq!(first.dropped_count(), 3);
    assert_eq!(
        first.threads[0].events[0].kind,
        EventKind::Counter { value: 0.0 }
    );
    // The drain made room and reset the count.
    profiler.instant(NameId::intern("again"));
    let second = profiler.drain();
    assert_eq!((second.event_count(), second.dropped_count()), (1, 0));
}

#[test]
fn zero_capacity_only_counts() {
    let (_clock, profiler) = setup(0);
    profiler.instant(NameId::intern("none"));
    let capture = profiler.drain();
    assert_eq!((capture.event_count(), capture.dropped_count()), (0, 1));
}

#[test]
fn each_thread_has_its_own_track_and_exited_threads_are_kept_until_drained() {
    let (_clock, profiler) = setup(16);
    let profiler = Arc::new(profiler);
    profiler.set_thread_name("test main");
    profiler.instant(NameId::intern("main"));

    let shared = Arc::clone(&profiler);
    thread::Builder::new()
        .name("worker".to_owned())
        .spawn(move || shared.instant(NameId::intern("from worker")))
        .expect("spawn")
        .join()
        .expect("join");

    let capture = profiler.drain();
    let names: Vec<_> = capture.threads.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["test main", "worker"]);
    assert_eq!(capture.event_count(), 2);
    assert_eq!(profiler.drain().event_count(), 0);
}

#[test]
fn profilers_are_independent() {
    let (_a_clock, a) = setup(16);
    let (_b_clock, b) = setup(16);
    a.instant(NameId::intern("a"));
    b.instant(NameId::intern("b"));
    b.instant(NameId::intern("b"));
    assert_eq!(a.drain().event_count(), 1);
    assert_eq!(b.drain().event_count(), 2);
    drop(a);
    let (_c_clock, c) = setup(16);
    c.instant(NameId::intern("c"));
    assert_eq!(c.drain().event_count(), 1);
}

#[test]
fn draining_while_threads_record_loses_nothing() {
    const THREADS: usize = 4;
    const EVENTS: usize = if cfg!(miri) { 50 } else { 5_000 };

    let (_clock, profiler) = setup(THREADS * EVENTS);
    let done = AtomicBool::new(false);
    let mut seen = 0;
    thread::scope(|scope| {
        let workers: Vec<_> = (0..THREADS)
            .map(|_| {
                scope.spawn(|| {
                    for _ in 0..EVENTS {
                        let _zone = zone!(profiler, "stress");
                    }
                })
            })
            .collect();
        scope.spawn(|| {
            for worker in workers {
                worker.join().expect("join");
            }
            done.store(true, Ordering::Release);
        });
        while !done.load(Ordering::Acquire) {
            seen += profiler.drain().event_count();
            thread::yield_now();
        }
    });
    let last = profiler.drain();
    assert_eq!(last.dropped_count(), 0);
    assert_eq!(seen + last.event_count(), THREADS * EVENTS);
}

#[test]
fn a_zone_timed_elsewhere_is_placed_by_its_instant() {
    let profiler = Profiler::new(ProfilerConfig::new().with_recording(true));
    let name = NameId::intern("elsewhere");
    let outer = profiler.zone(NameId::intern("around"));
    let started = std::time::Instant::now();
    std::thread::sleep(Duration::from_millis(1));
    profiler.record_zone(name, started, started.elapsed());
    drop(outer);
    let events = profiler.drain().threads[0].events.clone();
    let span = |i: usize| match events[i].kind {
        EventKind::Zone { duration_ns } => (events[i].time_ns, events[i].time_ns + duration_ns),
        other => panic!("not a zone: {other:?}"),
    };
    let (inner, around) = (span(0), span(1));
    assert!(around.0 <= inner.0 && inner.1 <= around.1);
}
