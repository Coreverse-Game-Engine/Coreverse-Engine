//! S8 tests: one registry (and one set of migrations) shared by several threads. Writing and reading take the
//! registry by shared reference, so many threads may use one at the same time; these tests check that nothing
//! in the crate or in the caches of `reflection` breaks that, and that the output is the same bytes whatever
//! thread, hash seed or insertion order produced it (D8). The work is scaled down under Miri
//! (`cargo +nightly miri test -p serialization --test concurrency`).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::thread;

use reflection::{Reflect, TypeRegistry};
use serialization::binary::{self, BinaryOptions};
use serialization::json::{self, JsonOptions};
use serialization::migrate::{self, Migrations};
use serialization::{DeserializeError, Limits, ReadOptions, Value, from_value, to_value};

const THREADS: usize = if cfg!(miri) { 3 } else { 8 };
const ROUNDS: usize = if cfg!(miri) { 2 } else { 40 };
const ENTITIES: u32 = if cfg!(miri) { 3 } else { 24 };

#[derive(Reflect, Debug, Clone, PartialEq)]
struct Item {
    id: u32,
    count: u16,
}

#[derive(Reflect, Debug, Clone, PartialEq)]
enum Kind {
    Idle,
    Moving(f32, f32),
    Casting { spell: String, power: u8 },
}

#[derive(Reflect, Debug, Clone, PartialEq)]
struct Entity {
    name: String,
    pos: (f32, f32),
    kind: Kind,
    items: Vec<Item>,
    tag: Option<u32>,
    blob: Vec<u8>,
    scores: BTreeMap<String, u32>,
    flags: HashMap<String, bool>,
}

#[derive(Reflect, Debug, Clone, PartialEq)]
#[reflect(name = "concurrency::World")]
struct World {
    name: String,
    entities: Vec<Entity>,
    lookup: HashMap<u32, String>,
}

/// The flags and the lookup are filled in ascending or descending order, so two worlds that are equal were
/// built with different insertion histories (and, with the random hash seed of every `HashMap`, different
/// iteration orders).
fn world(reverse: bool) -> World {
    let order = |count: u32| -> Vec<u32> {
        if reverse {
            (0..count).rev().collect()
        } else {
            (0..count).collect()
        }
    };
    let entities = (0..ENTITIES)
        .map(|n| Entity {
            name: format!("entity-{n}"),
            pos: (n as f32 * 0.5, -(n as f32)),
            kind: match n % 3 {
                0 => Kind::Idle,
                1 => Kind::Moving(1.5, -2.0),
                _ => Kind::Casting {
                    spell: "fireball".to_string(),
                    power: (n % 250) as u8,
                },
            },
            items: (0..3)
                .map(|id| Item {
                    id: n * 3 + id,
                    count: id as u16,
                })
                .collect(),
            tag: if n.is_multiple_of(2) { Some(n) } else { None },
            blob: (0..64).map(|b| (b + n) as u8).collect(),
            scores: (0..3).map(|k| (format!("score{k}"), n + k)).collect(),
            flags: order(6)
                .into_iter()
                .map(|k| (format!("flag{k}"), (n + k).is_multiple_of(2)))
                .collect(),
        })
        .collect();
    World {
        name: "shared".to_string(),
        entities,
        lookup: order(ENTITIES)
            .into_iter()
            .map(|n| (n, format!("entity-{n}")))
            .collect(),
    }
}

fn registry() -> TypeRegistry {
    let mut registry = TypeRegistry::new();
    registry.register::<World>().unwrap();
    registry
}

/// What the main thread wrote; every other thread has to write exactly the same.
struct Reference {
    value: Value,
    pretty: String,
    compact: String,
    binary: Vec<u8>,
    tagged: String,
}

fn reference(registry: &TypeRegistry) -> Reference {
    let world = world(false);
    Reference {
        value: to_value(registry, &world).unwrap(),
        pretty: json::write_document(registry, &world, &JsonOptions::default()).unwrap(),
        compact: json::write_document(registry, &world, &JsonOptions::compact()).unwrap(),
        binary: binary::write_document(registry, &world, &BinaryOptions::default()).unwrap(),
        tagged: json::write_tagged_document(registry, &world, &JsonOptions::default()).unwrap(),
    }
}

#[test]
fn one_registry_serves_many_threads_and_all_write_the_same_bytes() {
    let registry = Arc::new(registry());
    let expected = Arc::new(reference(&registry));

    let handles: Vec<_> = (0..THREADS)
        .map(|thread_index| {
            let registry = Arc::clone(&registry);
            let expected = Arc::clone(&expected);
            thread::spawn(move || {
                // Half of the threads build the same data in the opposite order.
                let world = world(thread_index % 2 == 1);
                let json_options = JsonOptions::default();
                let binary_options = BinaryOptions::default();
                for _ in 0..ROUNDS {
                    // Writing: the same `Value`, the same text, the same bytes.
                    assert_eq!(to_value(&registry, &world).unwrap(), expected.value);
                    let pretty = json::write_document(&registry, &world, &json_options).unwrap();
                    assert_eq!(pretty, expected.pretty);
                    let compact =
                        json::write_document(&registry, &world, &JsonOptions::compact()).unwrap();
                    assert_eq!(compact, expected.compact);
                    let bytes = binary::write_document(&registry, &world, &binary_options).unwrap();
                    assert_eq!(bytes, expected.binary);
                    let tagged =
                        json::write_tagged_document(&registry, &world, &json_options).unwrap();
                    assert_eq!(tagged, expected.tagged);

                    // Reading what the others wrote.
                    let from_text =
                        json::read_document::<World>(&registry, &pretty, &json_options).unwrap();
                    assert!(from_text.report.is_clean());
                    assert_eq!(from_text.value, world);
                    let from_bytes =
                        binary::read_document::<World>(&registry, &bytes, &binary_options).unwrap();
                    assert_eq!(from_bytes.value, world);
                    let direct = from_value::<World>(&registry, &expected.value).unwrap();
                    assert_eq!(direct, world);
                    let dynamic =
                        json::read_tagged_document(&registry, &tagged, &json_options).unwrap();
                    assert_eq!(dynamic.value.downcast_ref::<World>(), Some(&world));
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
}

#[test]
fn threads_that_read_hostile_data_all_get_the_same_error() {
    let registry = Arc::new(registry());
    let expected = Arc::new(reference(&registry));
    let tight = Limits::DEFAULT.with_max_depth(3);

    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let registry = Arc::clone(&registry);
            let expected = Arc::clone(&expected);
            thread::spawn(move || {
                let mut messages = Vec::new();
                for _ in 0..ROUNDS {
                    // Over a limit: refused before anything is built.
                    let options = ReadOptions::default().with_limits(tight);
                    let err = serialization::from_value_with::<World>(
                        &registry,
                        &expected.value,
                        &options,
                    )
                    .unwrap_err();
                    assert!(matches!(err, DeserializeError::Limit(_)));
                    // Damaged: refused by the checksum.
                    let mut damaged = expected.binary.clone();
                    let middle = damaged.len() / 2;
                    damaged[middle] ^= 0x40;
                    let err = binary::read_document::<World>(
                        &registry,
                        &damaged,
                        &BinaryOptions::default(),
                    )
                    .unwrap_err();
                    messages.push(err.to_string());
                }
                messages
            })
        })
        .collect();
    let results: Vec<Vec<String>> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let first = &results[0][0];
    assert!(first.contains("checksum"));
    for messages in &results {
        for message in messages {
            assert_eq!(message, first);
        }
    }
}

/// The current version of the type is 2; version 1 had `hp` instead of `health`.
#[derive(Reflect, Debug, PartialEq)]
#[reflect(name = "concurrency::Hero")]
struct Hero {
    name: String,
    health: u32,
}

#[test]
fn migrations_can_be_shared_between_threads() {
    let mut registry = TypeRegistry::new();
    registry.register::<Hero>().unwrap();
    let registry = Arc::new(registry);

    let mut migrations = Migrations::new();
    migrations
        .add("concurrency::Hero", 1, |value| {
            if !migrate::rename_field(value, "hp", "health") {
                return Err(DeserializeError::missing_field("hp"));
            }
            Ok(())
        })
        .unwrap();
    assert!(migrations.validate().is_ok());
    let migrations = Arc::new(migrations);

    let handles: Vec<_> = (0..THREADS)
        .map(|thread_index| {
            let registry = Arc::clone(&registry);
            let migrations = Arc::clone(&migrations);
            thread::spawn(move || {
                for round in 0..ROUNDS {
                    let health = (thread_index * 1000 + round) as u64;
                    let old = migrate::tag_versioned(
                        "concurrency::Hero",
                        1,
                        Value::Struct(vec![
                            ("name".to_string(), Value::from("Ada")),
                            ("hp".to_string(), Value::UInt(health)),
                        ]),
                    );
                    let read = migrate::from_versioned_value_as_with::<Hero>(
                        &registry,
                        &migrations,
                        &old,
                        &ReadOptions::default(),
                    )
                    .unwrap();
                    assert!(read.was_migrated());
                    assert_eq!(u64::from(read.value.health), health);
                    assert_eq!((read.stored_version, read.current_version), (1, 2));
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
}

/// The types that cross threads in a program that loads on a worker thread and uses the result on another.
#[test]
fn the_public_types_can_cross_threads() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Value>();
    assert_send_sync::<Limits>();
    assert_send_sync::<ReadOptions>();
    assert_send_sync::<JsonOptions>();
    assert_send_sync::<BinaryOptions>();
    assert_send_sync::<serialization::LoadReport>();
    assert_send_sync::<serialization::SerializeError>();
    assert_send_sync::<DeserializeError>();
    assert_send_sync::<Migrations>();
    assert_send_sync::<TypeRegistry>();
}
