//! S7 tests: errors and warnings as diagnostics of the logging core (the `logging` feature).
#![cfg(feature = "logging")]

use log_core::{Diagnostic, Severity};
use reflection::{Reflect, ReflectError, TypeRegistry};
use serialization::migrate::{MigrationSetupError, Migrations};
use serialization::{
    DeserializeError, LimitError, LimitKind, ReadOptions, SerializeError, Value, ValueKind,
    from_value_with,
};

#[derive(Reflect, Debug, PartialEq)]
struct Stats {
    health: u32,
    mana: u32,
}

fn extra<'a>(diagnostic: &'a Diagnostic, key: &str) -> Option<&'a str> {
    diagnostic
        .extra
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

fn unknown_type() -> ReflectError {
    ReflectError::UnknownType {
        name: "game::Missing".to_string(),
    }
}

#[test]
fn a_write_error_has_its_code_and_values() {
    let error = SerializeError::UnregisteredType {
        type_path: "game::Player".to_string(),
    };
    let diagnostic = error.to_diagnostic();
    assert_eq!(diagnostic.code.as_string(), "CV-SERIAL-WRITE-0002");
    assert_eq!(diagnostic.severity, Severity::Error);
    assert_eq!(diagnostic.module.as_deref(), Some("serialization"));
    assert_eq!(diagnostic.message, error.to_string());
    assert_eq!(extra(&diagnostic, "type"), Some("game::Player"));
    assert!(diagnostic.suggestion.is_some());
}

#[test]
fn every_write_error_has_its_own_code() {
    let errors = [
        SerializeError::Reflect(unknown_type()),
        SerializeError::UnregisteredType {
            type_path: "t".to_string(),
        },
        SerializeError::NotPersistable {
            type_path: "t".to_string(),
        },
        SerializeError::Unsupported {
            what: "w".to_string(),
        },
        SerializeError::Limit(LimitError::new(LimitKind::Depth, 1, 2)),
        SerializeError::Other("o".to_string()),
    ];
    let codes: Vec<String> = errors
        .iter()
        .map(|error| error.to_diagnostic().code.as_string())
        .collect();
    assert_eq!(
        codes,
        [
            "CV-SERIAL-WRITE-0001",
            "CV-SERIAL-WRITE-0002",
            "CV-SERIAL-WRITE-0003",
            "CV-SERIAL-WRITE-0004",
            "CV-SERIAL-WRITE-0005",
            "CV-SERIAL-WRITE-0006",
        ]
    );
}

#[test]
fn every_read_error_has_its_own_code() {
    let errors = [
        DeserializeError::Reflect(unknown_type()),
        DeserializeError::wrong_kind("string", ValueKind::Int),
        DeserializeError::missing_field("hp"),
        DeserializeError::UnknownField {
            field: "f".to_string(),
        },
        DeserializeError::UnknownVariant {
            variant: "v".to_string(),
        },
        DeserializeError::UnknownType {
            type_path: "t".to_string(),
        },
        DeserializeError::OutOfRange {
            value: "300".to_string(),
            target: "u8",
        },
        DeserializeError::LengthMismatch {
            expected: 2,
            found: 3,
        },
        DeserializeError::Limit(LimitError::new(LimitKind::BlobLen, 1, 2)),
        DeserializeError::other("o"),
    ];
    let codes: Vec<String> = errors
        .iter()
        .map(|error| error.to_diagnostic().code.as_string())
        .collect();
    let expected: Vec<String> = (1..=10).map(|n| format!("CV-SERIAL-READ-{n:04}")).collect();
    assert_eq!(codes, expected);
}

#[test]
fn the_values_of_a_read_error_are_extra_fields() {
    let diagnostic = DeserializeError::wrong_kind("string", ValueKind::Int).to_diagnostic();
    assert_eq!(extra(&diagnostic, "expected"), Some("string"));
    assert_eq!(extra(&diagnostic, "found"), Some("signed integer"));

    let diagnostic = DeserializeError::OutOfRange {
        value: "300".to_string(),
        target: "u8",
    }
    .to_diagnostic();
    assert_eq!(extra(&diagnostic, "value"), Some("300"));
    assert_eq!(extra(&diagnostic, "target"), Some("u8"));

    let diagnostic = DeserializeError::LengthMismatch {
        expected: 2,
        found: 3,
    }
    .to_diagnostic();
    assert_eq!(extra(&diagnostic, "expected"), Some("2"));
    assert_eq!(extra(&diagnostic, "found"), Some("3"));

    let diagnostic = DeserializeError::missing_field("hp").to_diagnostic();
    assert_eq!(extra(&diagnostic, "field"), Some("hp"));
    assert!(diagnostic.suggestion.is_some());
}

#[test]
fn a_limit_error_says_which_limit() {
    let error = DeserializeError::Limit(LimitError::new(LimitKind::Depth, 128, 129));
    let diagnostic = error.to_diagnostic();
    assert_eq!(diagnostic.code.as_string(), "CV-SERIAL-READ-0009");
    assert_eq!(extra(&diagnostic, "limit"), Some("nesting depth"));
    assert_eq!(extra(&diagnostic, "max"), Some("128"));
    assert_eq!(extra(&diagnostic, "actual"), Some("129"));

    let diagnostic =
        SerializeError::Limit(LimitError::new(LimitKind::BlobLen, 3, 4)).to_diagnostic();
    assert_eq!(diagnostic.code.as_string(), "CV-SERIAL-WRITE-0005");
    assert_eq!(extra(&diagnostic, "limit"), Some("string or byte length"));
}

#[test]
fn an_error_with_a_path_keeps_the_code_of_the_error_inside() {
    let error = DeserializeError::missing_field("hp").at("player.stats");
    let diagnostic = error.to_diagnostic();
    assert_eq!(diagnostic.code.as_string(), "CV-SERIAL-READ-0003");
    assert_eq!(diagnostic.message, "player.stats: missing field `hp`");
    assert_eq!(extra(&diagnostic, "path"), Some("player.stats"));
    assert_eq!(extra(&diagnostic, "field"), Some("hp"));

    let error = SerializeError::unsupported("NaN").at("pos[1]");
    let diagnostic = error.to_diagnostic();
    assert_eq!(diagnostic.code.as_string(), "CV-SERIAL-WRITE-0004");
    assert_eq!(extra(&diagnostic, "path"), Some("pos[1]"));
}

#[test]
fn a_wrapped_reflection_error_names_its_own_code() {
    let diagnostic = DeserializeError::from(unknown_type()).to_diagnostic();
    assert_eq!(diagnostic.code.as_string(), "CV-SERIAL-READ-0001");
    assert_eq!(
        extra(&diagnostic, "cause"),
        Some("CV-REFLECT-REGISTRY-0003")
    );
}

#[test]
fn the_warnings_of_a_load_are_warnings() {
    let registry = TypeRegistry::new();
    let value = Value::Struct(vec![
        ("extra".to_string(), Value::Null),
        ("health".to_string(), Value::UInt(1)),
        ("mana".to_string(), Value::UInt(2)),
    ]);
    let loaded = from_value_with::<Stats>(&registry, &value, &ReadOptions::default()).unwrap();
    let diagnostics = loaded.report.to_diagnostics();
    assert_eq!(diagnostics.len(), 1);
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.code.as_string(), "CV-SERIAL-LOAD-0001");
    assert_eq!(diagnostic.severity, Severity::Warning);
    assert_eq!(extra(diagnostic, "field"), Some("extra"));
    assert_eq!(extra(diagnostic, "path"), Some(""));
    assert!(
        loaded.report.warnings[0]
            .to_diagnostic()
            .message
            .contains("extra")
    );
}

#[test]
fn mistakes_in_the_migrations_are_diagnostics() {
    let mut migrations = Migrations::new();
    let zero = migrations.add("t", 0, |_| Ok(())).unwrap_err();
    assert_eq!(
        zero.to_diagnostic().code.as_string(),
        "CV-SERIAL-MIGRATE-0001"
    );
    migrations.add("t", 1, |_| Ok(())).unwrap();
    let duplicate = migrations.add("t", 1, |_| Ok(())).unwrap_err();
    let diagnostic = duplicate.to_diagnostic();
    assert_eq!(diagnostic.code.as_string(), "CV-SERIAL-MIGRATE-0002");
    assert_eq!(extra(&diagnostic, "type"), Some("t"));
    assert_eq!(extra(&diagnostic, "from_version"), Some("1"));

    let mut gappy = Migrations::new();
    gappy.add("g", 2, |_| Ok(())).unwrap();
    let gap = gappy.validate().unwrap_err();
    assert_eq!(
        gap,
        MigrationSetupError::Gap {
            type_path: "g".to_string(),
            missing: 1
        }
    );
    let diagnostic = gap.to_diagnostic();
    assert_eq!(diagnostic.code.as_string(), "CV-SERIAL-MIGRATE-0003");
    assert_eq!(extra(&diagnostic, "missing"), Some("1"));
}

#[cfg(feature = "vfs")]
mod store {
    use serialization::store::StoreError;
    use vfs::VfsError;

    use super::*;

    #[test]
    fn store_errors_have_codes() {
        let file = StoreError::from(VfsError::NotInitialized).to_diagnostic();
        assert_eq!(file.code.as_string(), "CV-SERIAL-STORE-0001");
        assert!(extra(&file, "vfs_code").is_some());

        let format = StoreError::UnknownFormat.to_diagnostic();
        assert_eq!(format.code.as_string(), "CV-SERIAL-STORE-0002");

        let read = StoreError::from(DeserializeError::missing_field("hp")).to_diagnostic();
        assert_eq!(read.code.as_string(), "CV-SERIAL-READ-0003");
        let write = StoreError::from(SerializeError::other("boom")).to_diagnostic();
        assert_eq!(write.code.as_string(), "CV-SERIAL-WRITE-0006");
    }
}
