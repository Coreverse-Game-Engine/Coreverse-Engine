//! Criterion benchmarks for the `serialization` crate.
//!
//! Run them with `cargo bench -p serialization` (add `-- <filter>` to run one group, for example `-- binary`
//! or `-- json/read`). The groups, each run for a small world (16 entities) and a large one (1024 entities and
//! a 4 KiB blob):
//!
//! * `value/*`: the two halves of the `Value` hub on their own: `to_value` (reflected value to `Value`, the
//!   first half of every write) and `from_value` (`Value` to the reflected value, the second half of every
//!   read). Throughput is in values (`Value::node_count`) per second.
//! * `json/*`: `write_pretty` and `write_compact` (reflected value to text, the whole way), `read` (text to the
//!   reflected value, the whole way), and the stages between text and `Value` alone: `to_string` and
//!   `from_str`. Throughput is in bytes of text.
//! * `binary/*`: `write` and `read` (the whole way) and the stages `to_bytes` and `from_bytes`, with the
//!   checksum. Throughput is in bytes of the file.
//! * `maps/*`: the price of deterministic output (D8): `to_value` of a `HashMap` (its entries are sorted by the
//!   written key) next to a `BTreeMap` of the same entries (already ordered, not sorted again).
//!
//! # Reading the numbers (decision D1)
//!
//! The pipeline is `reflected value -> Value -> bytes`, so a write costs `value/to_value` plus the stage of the
//! format (`binary/to_bytes`, `json/to_string`), and a read costs the stage (`binary/from_bytes`,
//! `json/from_str`) plus `value/from_value`. If `to_value` is a large share of `binary/write` for the large
//! world, a direct writer from the reflected value to bytes (skipping the `Value`) would save that share and
//! the memory of the tree; if it is small, the hub costs little and stays. The memory side of the same question
//! is measured exactly by `tests/memory_cost.rs` (`cargo test -p serialization --test memory_cost --
//! --nocapture`). The sizes of the documents and the size of one `Value` are printed once when the benchmarks
//! start.
//!
//! Every input goes through `black_box`. The numbers depend on the machine; compare the variants of one group
//! with each other, not with numbers from another machine.
#![allow(missing_docs)]

use std::collections::{BTreeMap, HashMap};
use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use reflection::{Reflect, TypeRegistry};
use serialization::binary::{self, BinaryOptions};
use serialization::json::{self, JsonOptions};
use serialization::{Value, from_value, to_value};

/// How many entities the small and the large world have.
const SIZES: [u32; 2] = [16, 1024];

#[derive(Reflect, Debug, PartialEq)]
struct Item {
    id: u32,
    count: u16,
}

#[derive(Reflect, Debug, PartialEq)]
enum Kind {
    Idle,
    Moving(f32, f32),
    Casting { spell: String, power: u8 },
}

#[derive(Reflect, Debug, PartialEq)]
struct Entity {
    name: String,
    pos: (f32, f32),
    kind: Kind,
    items: Vec<Item>,
    tag: Option<u32>,
    scores: BTreeMap<String, u32>,
    flags: HashMap<String, bool>,
}

#[derive(Reflect, Debug, PartialEq)]
struct World {
    name: String,
    entities: Vec<Entity>,
    blob: Vec<u8>,
}

fn entity(n: u32) -> Entity {
    Entity {
        name: format!("entity-{n}"),
        pos: (n as f32 * 0.5, n as f32 * 0.25),
        kind: match n % 3 {
            0 => Kind::Idle,
            1 => Kind::Moving(1.5, -2.0),
            _ => Kind::Casting {
                spell: "fireball".to_string(),
                power: (n % 250) as u8,
            },
        },
        items: (0..4)
            .map(|id| Item {
                id: n * 4 + id,
                count: (id * 3) as u16,
            })
            .collect(),
        tag: if n.is_multiple_of(2) { Some(n) } else { None },
        scores: (0..4).map(|k| (format!("score{k}"), n + k)).collect(),
        flags: (0..4)
            .map(|k| (format!("flag{k}"), (n + k).is_multiple_of(2)))
            .collect(),
    }
}

fn world(entities: u32) -> World {
    World {
        name: "bench".to_string(),
        entities: (0..entities).map(entity).collect(),
        blob: (0..4096_u32).map(|n| (n % 251) as u8).collect(),
    }
}

/// One world and everything made from it, so a benchmark only measures what it names.
struct Fixture {
    world: World,
    value: Value,
    /// The pretty text of the bare value (what `to_string` writes and `from_str` reads).
    pretty: String,
    /// The pretty document with its header (what `write_document` writes and `read_document` reads).
    document: String,
    compact: String,
    binary: Vec<u8>,
}

impl Fixture {
    fn new(registry: &TypeRegistry, entities: u32) -> Self {
        let world = world(entities);
        let value = to_value(registry, &world).unwrap();
        let pretty = json::to_string(&value, &JsonOptions::default()).unwrap();
        let compact = json::to_string(&value, &JsonOptions::compact()).unwrap();
        let document = json::write_document(registry, &world, &JsonOptions::default()).unwrap();
        let binary = binary::to_bytes(&value, &BinaryOptions::default()).unwrap();
        Self {
            world,
            value,
            pretty,
            document,
            compact,
            binary,
        }
    }
}

/// Prints the size of a `Value` and of the documents once, so the numbers of the groups can be read next to
/// them. Not a timed benchmark.
fn report_sizes(_c: &mut Criterion) {
    let registry = TypeRegistry::new();
    eprintln!(
        "serialization bench: size_of::<Value>() = {} bytes",
        std::mem::size_of::<Value>()
    );
    for size in SIZES {
        let fixture = Fixture::new(&registry, size);
        eprintln!(
            "serialization bench: {size} entities: {} values, JSON {} B pretty / {} B compact, binary {} B",
            fixture.value.node_count(),
            fixture.pretty.len(),
            fixture.compact.len(),
            fixture.binary.len(),
        );
    }
}

fn value_benches(c: &mut Criterion) {
    let registry = TypeRegistry::new();
    let mut group = c.benchmark_group("value");
    for size in SIZES {
        let fixture = Fixture::new(&registry, size);
        group.throughput(Throughput::Elements(fixture.value.node_count() as u64));
        group.bench_function(BenchmarkId::new("to_value", size), |b| {
            b.iter(|| to_value(&registry, black_box(&fixture.world)).unwrap());
        });
        group.bench_function(BenchmarkId::new("from_value", size), |b| {
            b.iter(|| from_value::<World>(&registry, black_box(&fixture.value)).unwrap());
        });
    }
    group.finish();
}

fn json_benches(c: &mut Criterion) {
    let registry = TypeRegistry::new();
    let pretty = JsonOptions::default();
    let compact = JsonOptions::compact();
    let mut group = c.benchmark_group("json");
    for size in SIZES {
        let fixture = Fixture::new(&registry, size);

        group.throughput(Throughput::Bytes(fixture.document.len() as u64));
        group.bench_function(BenchmarkId::new("write_pretty", size), |b| {
            b.iter(|| json::write_document(&registry, black_box(&fixture.world), &pretty).unwrap());
        });
        group.bench_function(BenchmarkId::new("read", size), |b| {
            b.iter(|| {
                json::read_document::<World>(&registry, black_box(&fixture.document), &pretty)
                    .unwrap()
            });
        });
        group.throughput(Throughput::Bytes(fixture.pretty.len() as u64));
        group.bench_function(BenchmarkId::new("to_string", size), |b| {
            b.iter(|| json::to_string(black_box(&fixture.value), &pretty).unwrap());
        });
        group.bench_function(BenchmarkId::new("from_str", size), |b| {
            b.iter(|| json::from_str(black_box(&fixture.pretty), &pretty).unwrap());
        });

        group.throughput(Throughput::Bytes(fixture.compact.len() as u64));
        group.bench_function(BenchmarkId::new("write_compact", size), |b| {
            b.iter(|| {
                json::write_document(&registry, black_box(&fixture.world), &compact).unwrap()
            });
        });
    }
    group.finish();
}

fn binary_benches(c: &mut Criterion) {
    let registry = TypeRegistry::new();
    let options = BinaryOptions::default();
    let mut group = c.benchmark_group("binary");
    for size in SIZES {
        let fixture = Fixture::new(&registry, size);
        group.throughput(Throughput::Bytes(fixture.binary.len() as u64));
        group.bench_function(BenchmarkId::new("write", size), |b| {
            b.iter(|| {
                binary::write_document(&registry, black_box(&fixture.world), &options).unwrap()
            });
        });
        group.bench_function(BenchmarkId::new("read", size), |b| {
            b.iter(|| {
                binary::read_document::<World>(&registry, black_box(&fixture.binary), &options)
                    .unwrap()
            });
        });
        group.bench_function(BenchmarkId::new("to_bytes", size), |b| {
            b.iter(|| binary::to_bytes(black_box(&fixture.value), &options).unwrap());
        });
        group.bench_function(BenchmarkId::new("from_bytes", size), |b| {
            b.iter(|| binary::from_bytes(black_box(&fixture.binary), &options).unwrap());
        });
    }
    group.finish();
}

#[derive(Reflect)]
struct HashHolder {
    map: HashMap<u32, u32>,
}

#[derive(Reflect)]
struct BTreeHolder {
    map: BTreeMap<u32, u32>,
}

fn map_benches(c: &mut Criterion) {
    const ENTRIES: u32 = 1024;
    let registry = TypeRegistry::new();
    let hash = HashHolder {
        map: (0..ENTRIES).map(|n| (n * 7919 % 100_003, n)).collect(),
    };
    let btree = BTreeHolder {
        map: (0..ENTRIES).map(|n| (n * 7919 % 100_003, n)).collect(),
    };

    let mut group = c.benchmark_group("maps");
    group.throughput(Throughput::Elements(u64::from(ENTRIES)));
    group.bench_function("to_value_hash_map_sorted", |b| {
        b.iter(|| to_value(&registry, black_box(&hash)).unwrap());
    });
    group.bench_function("to_value_btree_map", |b| {
        b.iter(|| to_value(&registry, black_box(&btree)).unwrap());
    });
    group.finish();
}

criterion_group!(
    benches,
    report_sizes,
    value_benches,
    json_benches,
    binary_benches,
    map_benches
);
criterion_main!(benches);
