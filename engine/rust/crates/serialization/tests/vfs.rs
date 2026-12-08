//! S7 tests: saving and loading through the virtual file system, on an in-memory file system.
//!
//! The VFS context is global and can be initialized once per process, so every test of this file shares one
//! in-memory file system and uses its own file names.
#![cfg(feature = "vfs")]

use std::sync::{Arc, Once};

use camino::Utf8Path;
use reflection::{Reflect, TypeRegistry};
use serialization::binary::BinaryOptions;
use serialization::json::JsonOptions;
use serialization::migrate::{self, Migrations, tag_versioned};
use serialization::store::{Format, Store, StoreError, StoreOptions};
use serialization::{DeserializeError, LimitKind, Limits, SerializeError, Value};
use vfs::{MemoryFileSystem, Root, VfsContext, VfsMode, VfsPath, file_manager};

static INIT: Once = Once::new();

fn path(name: &str) -> VfsPath {
    INIT.call_once(|| {
        let fs = Arc::new(MemoryFileSystem::default());
        VfsContext::init_with_fs(Utf8Path::new("."), None, VfsMode::Development, fs)
            .expect("the VFS is initialized once");
    });
    VfsPath::new(Root::Cache, name).expect("a valid path")
}

#[derive(Reflect, Debug, PartialEq)]
struct Settings {
    volume: u32,
    name: String,
    tags: Vec<String>,
    ratio: f32,
    blob: Vec<u8>,
}

fn settings() -> Settings {
    Settings {
        volume: 7,
        name: "Ada \"the\" é".to_string(),
        tags: vec!["a".to_string(), "b".to_string()],
        ratio: 0.25,
        blob: vec![0, 1, 2, 255],
    }
}

/// The current version of the type is 2; version 1 had `hp` instead of `health`.
#[derive(Reflect, Debug, PartialEq)]
#[reflect(name = "game::Hero")]
struct Hero {
    name: String,
    health: u32,
}

fn migrations() -> Migrations {
    let mut migrations = Migrations::new();
    migrations
        .add("game::Hero", 1, |value| {
            migrate::rename_field(value, "hp", "health");
            Ok(())
        })
        .unwrap();
    migrations
}

fn registry() -> TypeRegistry {
    let mut registry = TypeRegistry::new();
    registry.register::<Settings>().unwrap();
    registry.register::<Hero>().unwrap();
    registry
}

fn old_hero() -> Value {
    tag_versioned(
        "game::Hero",
        1,
        Value::Struct(vec![
            ("name".to_string(), Value::from("Old")),
            ("hp".to_string(), Value::UInt(9)),
        ]),
    )
}

#[test]
fn a_json_file_round_trips() {
    let registry = registry();
    let store = Store::new(&registry);
    let file = path("settings.json");

    assert!(!store.exists(&file).unwrap());
    store.save(&file, &settings(), Format::Json).unwrap();
    assert!(store.exists(&file).unwrap());

    let bytes = file_manager::read_bytes(&file).unwrap();
    assert_eq!(Format::detect(&bytes), Some(Format::Json));
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("\"format\": \"coreverse-data\""), "{text}");

    let loaded = store.load::<Settings>(&file).unwrap();
    assert_eq!(loaded.value, settings());
    assert!(loaded.report.is_clean());
}

#[test]
fn a_binary_file_round_trips() {
    let registry = registry();
    let store = Store::new(&registry);
    let file = path("settings.cvbf");
    store.save(&file, &settings(), Format::Binary).unwrap();
    let bytes = file_manager::read_bytes(&file).unwrap();
    assert_eq!(Format::detect(&bytes), Some(Format::Binary));
    assert_eq!(store.load::<Settings>(&file).unwrap().value, settings());
}

#[test]
fn the_format_of_a_file_is_found_by_itself_and_a_file_can_be_replaced() {
    let registry = registry();
    let store = Store::new(&registry);
    let file = path("replaced.dat");

    store.save(&file, &settings(), Format::Json).unwrap();
    assert_eq!(store.load::<Settings>(&file).unwrap().value, settings());

    let other = Settings {
        volume: 1,
        ..settings()
    };
    store.save(&file, &other, Format::Binary).unwrap();
    assert_eq!(
        Format::detect(&file_manager::read_bytes(&file).unwrap()),
        Some(Format::Binary)
    );
    assert_eq!(store.load::<Settings>(&file).unwrap().value, other);

    store.save(&file, &settings(), Format::Json).unwrap();
    assert_eq!(store.load::<Settings>(&file).unwrap().value, settings());
}

#[test]
fn files_in_new_folders_are_created() {
    let registry = registry();
    let store = Store::new(&registry);
    let file = path("deep/er/folders/settings.json");
    store.save(&file, &settings(), Format::Json).unwrap();
    assert_eq!(store.load::<Settings>(&file).unwrap().value, settings());
}

#[test]
fn a_tagged_file_names_its_type() {
    let registry = registry();
    let store = Store::new(&registry);
    for (name, format) in [
        ("tagged.json", Format::Json),
        ("tagged.cvbf", Format::Binary),
    ] {
        let file = path(name);
        store.save_tagged(&file, &settings(), format).unwrap();
        let loaded = store.load_tagged(&file).unwrap();
        assert_eq!(loaded.value.downcast_ref::<Settings>(), Some(&settings()));
    }
}

#[test]
fn a_versioned_file_is_migrated_when_it_is_old() {
    let registry = registry();
    let store = Store::new(&registry).with_migrations(migrations());
    let hero = Hero {
        name: "Ada".to_string(),
        health: 5,
    };

    for (name, format) in [("hero.json", Format::Json), ("hero.cvbf", Format::Binary)] {
        let file = path(name);
        store.save_versioned(&file, &hero, format).unwrap();
        let loaded = store.load_versioned::<Hero>(&file).unwrap();
        assert_eq!(loaded.value, hero);
        assert!(!loaded.was_migrated());
        assert_eq!(loaded.current_version, 2);
    }

    // A file that an older program wrote.
    for (name, format) in [
        ("old_hero.json", Format::Json),
        ("old_hero.cvbf", Format::Binary),
    ] {
        let file = path(name);
        store.save_value(&file, &old_hero(), format).unwrap();
        let loaded = store.load_versioned::<Hero>(&file).unwrap();
        assert_eq!(
            loaded.value,
            Hero {
                name: "Old".to_string(),
                health: 9
            }
        );
        assert!(loaded.was_migrated());
        assert_eq!(loaded.stored_version, 1);
    }
}

#[test]
fn raw_values_round_trip() {
    let registry = registry();
    let store = Store::new(&registry);
    let value = Value::Struct(vec![
        (
            "a".to_string(),
            Value::from(vec![Value::Int(1), Value::Null]),
        ),
        ("b".to_string(), Value::from("x")),
    ]);
    let file = path("raw.json");
    store.save_value(&file, &value, Format::Json).unwrap();
    // JSON does not keep the kind of the integer.
    let loaded = store.load_value(&file).unwrap();
    assert_eq!(loaded, value);

    let file = path("raw.cvbf");
    store.save_value(&file, &value, Format::Binary).unwrap();
    assert_eq!(store.load_value(&file).unwrap(), value);
}

#[test]
fn a_missing_file_is_not_found() {
    let registry = registry();
    let store = Store::new(&registry);
    let err = store
        .load::<Settings>(&path("does_not_exist.json"))
        .unwrap_err();
    assert!(err.is_not_found(), "{err}");
    assert!(matches!(err, StoreError::Vfs(_)));
}

#[test]
fn files_that_are_not_ours_or_are_damaged_are_refused() {
    let registry = registry();
    let store = Store::new(&registry);

    let file = path("garbage.dat");
    file_manager::write_bytes(&file, b"hello").unwrap();
    assert!(matches!(
        store.load::<Settings>(&file).unwrap_err(),
        StoreError::UnknownFormat
    ));

    let file = path("broken.json");
    file_manager::write_bytes(&file, b"{\"format\": ").unwrap();
    assert!(matches!(
        store.load::<Settings>(&file).unwrap_err(),
        StoreError::Deserialize(_)
    ));

    let file = path("not_utf8.json");
    file_manager::write_bytes(&file, b"{\"a\": \"\xFF\"}").unwrap();
    let err = store.load::<Settings>(&file).unwrap_err();
    assert!(err.to_string().contains("UTF-8"), "{err}");

    let file = path("damaged.cvbf");
    store.save(&file, &settings(), Format::Binary).unwrap();
    let mut bytes = file_manager::read_bytes(&file).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x40;
    file_manager::write_bytes(&file, &bytes).unwrap();
    let err = store.load::<Settings>(&file).unwrap_err();
    assert!(err.to_string().contains("checksum"), "{err}");

    let file = path("wrong_type.json");
    store.save(&file, &settings(), Format::Json).unwrap();
    let err = store.load::<Hero>(&file).unwrap_err();
    assert!(matches!(err, StoreError::Deserialize(_)));
}

#[test]
fn a_save_that_fails_leaves_the_old_file_alone() {
    let registry = registry();
    let store = Store::new(&registry);
    let file = path("keep.json");
    store.save(&file, &settings(), Format::Json).unwrap();
    let before = file_manager::read_bytes(&file).unwrap();

    // A `NaN` has no JSON form with the default options.
    let bad = Value::F64(f64::NAN);
    let err = store.save_value(&file, &bad, Format::Json).unwrap_err();
    assert!(matches!(
        err,
        StoreError::Serialize(SerializeError::Unsupported { .. })
    ));
    assert_eq!(file_manager::read_bytes(&file).unwrap(), before);
    assert_eq!(store.load::<Settings>(&file).unwrap().value, settings());
}

#[test]
fn the_options_of_the_format_of_the_file_apply() {
    let registry = registry();
    let tight_json = StoreOptions::default()
        .with_json(JsonOptions::default().with_limits(Limits::DEFAULT.with_max_collection_len(1)));
    let store = Store::new(&registry).with_options(tight_json);
    let file = path("limited.json");
    // Written with the default options, read with limits that the tags go over.
    Store::new(&registry)
        .save(&file, &settings(), Format::Json)
        .unwrap();
    let err = store.load::<Settings>(&file).unwrap_err();
    assert!(matches!(
        err,
        StoreError::Deserialize(DeserializeError::Limit(limit)) if limit.kind == LimitKind::CollectionLen
    ));

    // The same limit for the binary format does not touch a JSON file, and the other way round.
    let tight_binary = StoreOptions::default().with_binary(
        BinaryOptions::default().with_limits(Limits::DEFAULT.with_max_collection_len(1)),
    );
    let store = Store::new(&registry).with_options(tight_binary);
    assert_eq!(store.load::<Settings>(&file).unwrap().value, settings());
    let binary_file = path("limited.cvbf");
    Store::new(&registry)
        .save(&binary_file, &settings(), Format::Binary)
        .unwrap();
    assert!(store.load::<Settings>(&binary_file).is_err());
}

#[test]
fn strict_mode_follows_the_options_of_the_format() {
    let registry = registry();
    let file = path("extra_field.json");
    let value = Value::Struct(vec![
        ("volume".to_string(), Value::Int(1)),
        ("name".to_string(), Value::from("x")),
        ("tags".to_string(), Value::Seq(Vec::new())),
        ("ratio".to_string(), Value::F64(0.5)),
        ("blob".to_string(), Value::from("")),
        ("extra".to_string(), Value::Null),
    ]);
    Store::new(&registry)
        .save_value(&file, &value, Format::Json)
        .unwrap();

    let lenient = Store::new(&registry).load::<Settings>(&file).unwrap();
    assert!(!lenient.report.is_clean());

    let strict = StoreOptions::default().with_json(JsonOptions::default().with_strict(true));
    let err = Store::new(&registry)
        .with_options(strict)
        .load::<Settings>(&file)
        .unwrap_err();
    assert!(matches!(
        err,
        StoreError::Deserialize(DeserializeError::UnknownField { .. })
    ));
}

#[test]
fn an_unregistered_type_cannot_be_saved_tagged() {
    let registry = TypeRegistry::new();
    let store = Store::new(&registry);
    let err = store
        .save_tagged(&path("unregistered.json"), &settings(), Format::Json)
        .unwrap_err();
    assert!(matches!(
        err,
        StoreError::Serialize(SerializeError::UnregisteredType { .. })
    ));
}
