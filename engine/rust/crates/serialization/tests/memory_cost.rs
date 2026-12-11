//! S8 test: what the `Value` hub costs in memory (decision D1), whether the readers and writers give back
//! everything they take, and whether a hostile file can make a reader allocate what the file claims.
//!
//! The test installs the `TrackingAllocator` of the `memory` crate as the global allocator of this test
//! program, so the numbers are exact bytes, not estimates. The counters are process-wide, so everything is one
//! test function that runs its steps one after another. Run it with
//! `cargo test -p serialization --test memory_cost -- --nocapture` to see the table it prints; the numbers
//! belong in `docs/src/serialization.md` (the section about D1).
//!
//! Not run under Miri: with a custom global allocator Miri calls the allocator of the standard library of the
//! host instead of its own, and on Windows that one (the header it keeps in front of over-aligned blocks) is
//! reported as undefined behaviour by Stacked Borrows when the test harness frees such a block. The report is
//! about `std` (`sys/alloc/windows.rs`), not about this crate, which has no `unsafe` code, nor about
//! `TrackingAllocator`, which forwards every call unchanged.
#![cfg(not(miri))]

use std::alloc::System;
use std::collections::BTreeMap;

use memory::TrackingAllocator;
use reflection::{Reflect, TypeRegistry};
use serialization::binary::{self, BinaryOptions};
use serialization::json::{self, JsonOptions};
use serialization::{Limits, to_value};

#[allow(dead_code)]
mod common;

#[global_allocator]
static ALLOCATOR: TrackingAllocator<System> = TrackingAllocator::new(System);

#[derive(Reflect, Debug, PartialEq)]
struct Item {
    id: u32,
    count: u16,
}

#[derive(Reflect, Debug, PartialEq)]
struct Entity {
    name: String,
    pos: (f32, f32),
    items: Vec<Item>,
    tag: Option<u32>,
    scores: BTreeMap<String, u32>,
}

#[derive(Reflect, Debug, PartialEq)]
struct World {
    name: String,
    entities: Vec<Entity>,
    blob: Vec<u8>,
}

fn world(entities: u32) -> World {
    World {
        name: "memory".to_string(),
        entities: (0..entities)
            .map(|n| Entity {
                name: format!("entity-{n}"),
                pos: (n as f32, 0.5),
                items: (0..4)
                    .map(|id| Item {
                        id: n * 4 + id,
                        count: id as u16,
                    })
                    .collect(),
                tag: if n.is_multiple_of(2) { Some(n) } else { None },
                scores: (0..3).map(|k| (format!("score{k}"), n + k)).collect(),
            })
            .collect(),
        blob: (0..4096_u32).map(|n| (n % 251) as u8).collect(),
    }
}

/// The bytes in use now.
fn live() -> u64 {
    ALLOCATOR.stats().current.bytes()
}

/// The bytes ever allocated.
fn total() -> u64 {
    ALLOCATOR.stats().total_allocated.bytes()
}

/// Runs `work` and gives its result and the most bytes it held on top of what was in use before (the result
/// is still alive when the peak is read, so it is part of the peak).
fn peak_of<T>(work: impl FnOnce() -> T) -> (T, u64) {
    let base = live();
    ALLOCATOR.reset_peak();
    let result = work();
    let peak = ALLOCATOR.stats().peak.bytes();
    (result, peak.saturating_sub(base))
}

/// One write and read of every format; what it needs besides the registry is given back when it returns.
fn cycle(registry: &TypeRegistry, world: &World) {
    let json_options = JsonOptions::default();
    let binary_options = BinaryOptions::default();
    let text = json::write_document(registry, world, &json_options).unwrap();
    let bytes = binary::write_document(registry, world, &binary_options).unwrap();
    let from_text = json::read_document::<World>(registry, &text, &json_options).unwrap();
    let from_bytes = binary::read_document::<World>(registry, &bytes, &binary_options).unwrap();
    assert_eq!(&from_text.value, world);
    assert_eq!(&from_bytes.value, world);
}

fn ratio(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 / whole as f64
    }
}

/// Step 1: nothing is left behind. The first uses fill caches that live as long as the program (descriptions
/// of types, interned names), so they are done before the baseline is taken.
fn nothing_is_left_behind(registry: &TypeRegistry) {
    let small = world(64);
    cycle(registry, &small);
    cycle(registry, &small);

    let baseline = live();
    let rounds = 10;
    for _ in 0..rounds {
        cycle(registry, &small);
    }
    let growth = live().saturating_sub(baseline);
    assert!(
        growth <= 64 * 1024,
        "{rounds} write-and-read cycles left {growth} bytes behind"
    );
}

/// Step 2: the numbers of D1.
fn the_cost_of_the_value_hub(registry: &TypeRegistry) {
    let entities = 2048;
    let json_options = JsonOptions::default();
    let binary_options = BinaryOptions::default();

    let before = live();
    let world = world(entities);
    let world_bytes = live().saturating_sub(before);

    let before = live();
    let value = to_value(registry, &world).unwrap();
    let value_bytes = live().saturating_sub(before);
    let nodes = value.node_count();
    drop(value);

    let (text, json_write_peak) =
        peak_of(|| json::write_document(registry, &world, &json_options).unwrap());
    let (bytes, binary_write_peak) =
        peak_of(|| binary::write_document(registry, &world, &binary_options).unwrap());
    let (from_text, json_read_peak) =
        peak_of(|| json::read_document::<World>(registry, &text, &json_options).unwrap());
    let (from_bytes, binary_read_peak) =
        peak_of(|| binary::read_document::<World>(registry, &bytes, &binary_options).unwrap());
    assert_eq!(from_text.value, world);
    assert_eq!(from_bytes.value, world);

    println!(
        "serialization memory ({entities} entities, {nodes} values):\n\
         \x20 the world itself:      {world_bytes:>10} B on the heap\n\
         \x20 its Value tree:        {value_bytes:>10} B ({:.1}x the world)\n\
         \x20 JSON document:         {:>10} B\n\
         \x20 binary document:       {:>10} B\n\
         \x20 peak, JSON write:      {json_write_peak:>10} B ({:.1}x the document)\n\
         \x20 peak, binary write:    {binary_write_peak:>10} B ({:.1}x the document)\n\
         \x20 peak, JSON read:       {json_read_peak:>10} B ({:.1}x the world)\n\
         \x20 peak, binary read:     {binary_read_peak:>10} B ({:.1}x the world)",
        ratio(value_bytes, world_bytes),
        text.len(),
        bytes.len(),
        ratio(json_write_peak, text.len() as u64),
        ratio(binary_write_peak, bytes.len() as u64),
        ratio(json_read_peak, world_bytes),
        ratio(binary_read_peak, world_bytes),
    );

    // What must hold whatever the numbers are: the peak of a write includes the document it returns, and the
    // tree of a non-trivial world is not free.
    assert!(value_bytes > 0);
    assert!(json_write_peak >= text.len() as u64);
    assert!(binary_write_peak >= bytes.len() as u64);
    assert!(json_read_peak > 0 && binary_read_peak > 0);
}

const NESTING: &str = "a nesting a million levels deep";

/// Step 3: a file that claims a billion items does not make the reader allocate a billion items.
fn hostile_files_do_not_make_the_reader_allocate() {
    let mut files = common::lying_files();

    // A nesting a million levels deep, one byte of content per level.
    let depth = 1_000_000;
    let mut payload = vec![0x00];
    for _ in 0..depth {
        payload.extend_from_slice(&[common::TAG_SEQ, 0x01]);
    }
    payload.push(common::TAG_NULL);
    files.push((NESTING, common::binary_file(&payload)));

    for (what, file) in &files {
        for options in [
            BinaryOptions::default(),
            BinaryOptions::default().with_limits(Limits::UNLIMITED),
        ] {
            if *what == NESTING && options.limits == Limits::UNLIMITED {
                // Without limits there is no depth limit either, and deep data is the caller's risk.
                continue;
            }
            let before = total();
            let refused = binary::from_bytes(file, &options).is_err();
            let allocated = total() - before;
            assert!(refused, "{what}: the file was accepted");
            assert!(
                allocated < 256 * 1024,
                "{what}: the reader allocated {allocated} bytes for a file of {} bytes",
                file.len()
            );
        }
    }
}

// One test on purpose: the counters are process-wide, so the steps must not run in parallel.
#[test]
fn memory_cost_leaks_and_hostile_allocation() {
    let registry = TypeRegistry::new();
    nothing_is_left_behind(&registry);
    the_cost_of_the_value_hub(&registry);
    hostile_files_do_not_make_the_reader_allocate();
}
