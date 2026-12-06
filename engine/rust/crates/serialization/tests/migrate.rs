//! S6 tests: versions and migrations, with a type that changes over time.

use reflection::{Reflect, TypeRegistry};
use serialization::binary::{self, BinaryOptions};
use serialization::json::JsonOptions;
use serialization::migrate::{
    self, Migrations, from_versioned_value, from_versioned_value_as, from_versioned_value_as_with,
    from_versioned_value_with, read_binary_document, read_json_document, tag_versioned,
    to_versioned_value, write_binary_document, write_json_document,
};
use serialization::{DeserializeError, ReadOptions, SerializeError, Value};

/// The current version of the type, version 3. Its history:
///
/// * version 1: `name` and `hp`;
/// * version 2: `hp` became `health` and there is a `max_health` (a copy of `health`);
/// * version 3: there is a `level`, and `name` is trimmed.
#[derive(Reflect, Debug, PartialEq)]
#[reflect(name = "game::Hero", alias = "game::OldHero")]
struct Hero {
    name: String,
    health: u32,
    max_health: u32,
    level: u32,
}

fn hero() -> Hero {
    Hero {
        name: "Ada".to_string(),
        health: 10,
        max_health: 12,
        level: 4,
    }
}

fn migrations() -> Migrations {
    let mut migrations = Migrations::new();
    migrations
        .add("game::Hero", 1, |value| {
            if !migrate::rename_field(value, "hp", "health") {
                return Err(DeserializeError::missing_field("hp"));
            }
            let health = value.get("health").cloned().unwrap_or(Value::Null);
            migrate::add_field(value, "max_health", health);
            Ok(())
        })
        .unwrap()
        .add("game::Hero", 2, |value| {
            migrate::add_field(value, "level", Value::UInt(1));
            if let Some(Value::String(name)) = migrate::field_mut(value, "name") {
                *name = name.trim().to_string();
            }
            Ok(())
        })
        .unwrap();
    migrations
}

fn registry() -> TypeRegistry {
    let mut registry = TypeRegistry::new();
    registry.register::<Hero>().unwrap();
    registry
}

fn version_1(name: &str, hp: u64) -> Value {
    Value::Struct(vec![
        ("name".to_string(), Value::from(name)),
        ("hp".to_string(), Value::UInt(hp)),
    ])
}

fn version_2(name: &str, health: u64, max_health: u64) -> Value {
    Value::Struct(vec![
        ("name".to_string(), Value::from(name)),
        ("health".to_string(), Value::UInt(health)),
        ("max_health".to_string(), Value::UInt(max_health)),
    ])
}

#[test]
fn the_current_version_is_written_with_the_data() {
    let registry = registry();
    let migrations = migrations();
    assert!(migrations.validate().is_ok());
    assert_eq!(migrations.current_version("game::Hero"), 3);

    let value = to_versioned_value(&registry, &migrations, &hero()).unwrap();
    assert_eq!(value.get("$type"), Some(&Value::from("game::Hero")));
    assert_eq!(value.get("$version"), Some(&Value::UInt(3)));
    assert_eq!(
        value.get("$value").and_then(|v| v.get("level")),
        Some(&Value::UInt(4))
    );
}

#[test]
fn current_data_is_read_without_migration() {
    let registry = registry();
    let migrations = migrations();
    let value = to_versioned_value(&registry, &migrations, &hero()).unwrap();
    let read = from_versioned_value_as_with::<Hero>(
        &registry,
        &migrations,
        &value,
        &ReadOptions::default(),
    )
    .unwrap();
    assert_eq!(read.value, hero());
    assert!(!read.was_migrated());
    assert_eq!((read.stored_version, read.current_version), (3, 3));
    assert!(read.report.is_clean());
}

#[test]
fn version_one_data_goes_through_both_migrations() {
    let registry = registry();
    let migrations = migrations();
    let envelope = tag_versioned("game::Hero", 1, version_1("  Ada ", 10));
    let read = from_versioned_value_as_with::<Hero>(
        &registry,
        &migrations,
        &envelope,
        &ReadOptions::default(),
    )
    .unwrap();
    assert_eq!(
        read.value,
        Hero {
            name: "Ada".to_string(),
            health: 10,
            max_health: 10,
            level: 1,
        }
    );
    assert!(read.was_migrated());
    assert_eq!((read.stored_version, read.current_version), (1, 3));
}

#[test]
fn version_two_data_goes_through_the_last_migration_only() {
    let registry = registry();
    let migrations = migrations();
    let envelope = tag_versioned("game::Hero", 2, version_2("Bob", 5, 8));
    let read: Hero = from_versioned_value_as(&registry, &migrations, &envelope).unwrap();
    assert_eq!(
        read,
        Hero {
            name: "Bob".to_string(),
            health: 5,
            max_health: 8,
            level: 1,
        }
    );
}

#[test]
fn data_without_a_version_counts_as_version_one() {
    let registry = registry();
    let migrations = migrations();
    let envelope = serialization::envelope::tag("game::Hero", version_1("Ada", 7));
    let read = from_versioned_value_as_with::<Hero>(
        &registry,
        &migrations,
        &envelope,
        &ReadOptions::default(),
    )
    .unwrap();
    assert_eq!(read.stored_version, 1);
    assert_eq!(read.value.health, 7);
}

#[test]
fn the_type_may_be_named_by_an_old_name() {
    let registry = registry();
    let migrations = migrations();
    let envelope = tag_versioned("game::OldHero", 1, version_1("Ada", 3));
    let read = from_versioned_value_as_with::<Hero>(
        &registry,
        &migrations,
        &envelope,
        &ReadOptions::default(),
    )
    .unwrap();
    assert_eq!(read.value.health, 3);

    let dynamic = from_versioned_value(&registry, &migrations, &envelope).unwrap();
    assert_eq!(
        dynamic.downcast_ref::<Hero>().map(|hero| hero.health),
        Some(3)
    );
}

#[test]
fn data_that_is_newer_than_the_program_is_refused() {
    let registry = registry();
    let migrations = migrations();
    let envelope = tag_versioned("game::Hero", 4, version_2("Ada", 1, 1));
    let err = from_versioned_value_as::<Hero>(&registry, &migrations, &envelope).unwrap_err();
    assert!(err.to_string().contains("newer"), "{err}");
}

#[test]
fn bad_versions_are_refused() {
    let registry = registry();
    let migrations = migrations();
    for version in [
        Value::UInt(0),
        Value::Int(-1),
        Value::from("2"),
        Value::Null,
    ] {
        let envelope = Value::Struct(vec![
            ("$type".to_string(), Value::from("game::Hero")),
            ("$version".to_string(), version),
            ("$value".to_string(), version_2("Ada", 1, 1)),
        ]);
        let err = from_versioned_value_as::<Hero>(&registry, &migrations, &envelope).unwrap_err();
        assert!(err.to_string().contains("positive number"), "{err}");
    }
}

#[test]
fn a_failing_migration_is_an_error_that_names_it() {
    let registry = registry();
    let migrations = migrations();
    // Version 1 data without `hp`.
    let envelope = tag_versioned(
        "game::Hero",
        1,
        Value::Struct(vec![("name".to_string(), Value::from("Ada"))]),
    );
    let err = from_versioned_value_as::<Hero>(&registry, &migrations, &envelope).unwrap_err();
    let text = err.to_string();
    assert!(
        text.contains("migrating `game::Hero` from version 1 to 2"),
        "{text}"
    );
    assert!(text.contains("hp"), "{text}");
}

#[derive(Reflect, Debug, PartialEq)]
struct Other {
    value: u8,
}

#[test]
fn what_cannot_be_read_is_refused() {
    let registry = registry();
    let migrations = migrations();
    let err = from_versioned_value_as::<Hero>(&registry, &migrations, &Value::Null).unwrap_err();
    assert!(matches!(err, DeserializeError::WrongValueKind { .. }));

    let unknown = tag_versioned("game::Missing", 1, Value::Null);
    let err = from_versioned_value_as::<Hero>(&registry, &migrations, &unknown).unwrap_err();
    assert!(matches!(err, DeserializeError::UnknownType { .. }));

    // A registered type, but not the one that was asked for.
    let mut registry = registry;
    registry.register::<Other>().unwrap();
    let other_path = <Other as reflection::Typed>::static_type_info().path();
    let envelope = tag_versioned(
        other_path,
        1,
        Value::Struct(vec![("value".to_string(), Value::UInt(1))]),
    );
    let err = from_versioned_value_as::<Hero>(&registry, &migrations, &envelope).unwrap_err();
    assert!(err.to_string().contains("not a `game::Hero`"), "{err}");
    assert!(from_versioned_value(&registry, &migrations, &envelope).is_ok());
}

#[test]
fn an_unregistered_type_cannot_be_written() {
    let registry = TypeRegistry::new();
    let err = to_versioned_value(&registry, &migrations(), &hero()).unwrap_err();
    assert!(matches!(err, SerializeError::UnregisteredType { .. }));
}

#[test]
fn the_dynamic_reader_gives_the_version_too() {
    let registry = registry();
    let migrations = migrations();
    let envelope = tag_versioned("game::Hero", 2, version_2("Ada", 1, 2));
    let read =
        from_versioned_value_with(&registry, &migrations, &envelope, &ReadOptions::default())
            .unwrap();
    assert!(read.was_migrated());
    assert_eq!(
        read.value.downcast_ref::<Hero>().map(|hero| hero.level),
        Some(1)
    );
}

#[test]
fn a_json_document_round_trips_and_old_ones_are_migrated() {
    let registry = registry();
    let migrations = migrations();
    let options = JsonOptions::default();

    let text = write_json_document(&registry, &migrations, &hero(), &options).unwrap();
    assert!(text.contains("\"$version\": 3"), "{text}");
    let read = read_json_document::<Hero>(&registry, &migrations, &text, &options).unwrap();
    assert_eq!(read.value, hero());
    assert!(!read.was_migrated());

    // A file that was saved by the version 1 of the program.
    let old = r#"{
      "format": "coreverse-data",
      "version": 1,
      "data": {
        "$type": "game::Hero",
        "$version": 1,
        "$value": { "name": " Old Ada ", "hp": 9 }
      }
    }"#;
    let read = read_json_document::<Hero>(&registry, &migrations, old, &options).unwrap();
    assert_eq!(
        read.value,
        Hero {
            name: "Old Ada".to_string(),
            health: 9,
            max_health: 9,
            level: 1,
        }
    );
    assert_eq!(read.stored_version, 1);
}

#[test]
fn a_binary_file_round_trips_and_old_ones_are_migrated() {
    let registry = registry();
    let migrations = migrations();
    let options = BinaryOptions::default();

    let bytes = write_binary_document(&registry, &migrations, &hero(), &options).unwrap();
    let read = read_binary_document::<Hero>(&registry, &migrations, &bytes, &options).unwrap();
    assert_eq!(read.value, hero());
    assert!(!read.was_migrated());

    let old = tag_versioned("game::Hero", 1, version_1("Ada", 6));
    let bytes = binary::to_bytes(&old, &options).unwrap();
    let read = read_binary_document::<Hero>(&registry, &migrations, &bytes, &options).unwrap();
    assert_eq!(read.value.health, 6);
    assert_eq!(read.value.max_health, 6);
    assert!(read.was_migrated());
}

#[test]
fn unknown_fields_after_a_migration_follow_the_strict_option() {
    let registry = registry();
    let migrations = migrations();
    let mut data = version_2("Ada", 1, 1);
    migrate::add_field(&mut data, "extra", Value::Null);
    let envelope = tag_versioned("game::Hero", 2, data);

    let loaded = from_versioned_value_as_with::<Hero>(
        &registry,
        &migrations,
        &envelope,
        &ReadOptions::default(),
    )
    .unwrap();
    assert!(!loaded.report.is_clean());

    let strict = ReadOptions::default().with_strict(true);
    let err = from_versioned_value_as_with::<Hero>(&registry, &migrations, &envelope, &strict)
        .unwrap_err();
    assert!(matches!(err, DeserializeError::UnknownField { .. }));
}

#[test]
fn a_migration_may_change_nested_values_anywhere() {
    // A step that walks the whole value: every field called `hp` becomes `health`.
    let mut migrations = Migrations::new();
    migrations
        .add("walker", 1, |value| {
            migrate::walk_mut(value, &mut |node| {
                migrate::rename_field(node, "hp", "health");
            });
            Ok(())
        })
        .unwrap();
    let mut data = Value::from(vec![
        version_1("a", 1),
        Value::Struct(vec![("inner".to_string(), version_1("b", 2))]),
    ]);
    assert_eq!(migrations.migrate("walker", 1, &mut data).unwrap(), 1);
    let first = data.as_seq().and_then(|items| items.first());
    assert_eq!(first.and_then(|v| v.get("health")), Some(&Value::UInt(1)));
    let second = data.as_seq().and_then(|items| items.get(1));
    let inner = second.and_then(|v| v.get("inner"));
    assert_eq!(inner.and_then(|v| v.get("health")), Some(&Value::UInt(2)));
    assert!(inner.and_then(|v| v.get("hp")).is_none());
}
