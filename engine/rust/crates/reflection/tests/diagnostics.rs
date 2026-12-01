//! R7 tests: errors and validation issues as diagnostics of the logging core (the `logging` feature).
#![cfg(feature = "logging")]

use log_core::{Diagnostic, Severity};
use reflection::{Reflect, ReflectError, ReflectKind, TypeRegistry, ValidationIssue};

#[derive(Reflect)]
#[reflect(name = "t::Leaf")]
struct Leaf {
    value: u32,
}

#[derive(Reflect)]
#[reflect(name = "t::Owner")]
struct Owner {
    leaf: Leaf,
}

#[derive(Reflect)]
#[reflect(name = "t::Twin", alias = "t::Leaf")]
struct Twin {
    value: u32,
}

fn extra<'a>(diagnostic: &'a Diagnostic, key: &str) -> &'a str {
    diagnostic
        .extra
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
        .unwrap_or_else(|| panic!("no extra field named {key}"))
}

#[test]
fn a_name_conflict_becomes_an_error_diagnostic() {
    let mut registry = TypeRegistry::new();
    registry.register::<Leaf>().unwrap();
    let error = registry.register::<Twin>().unwrap_err();
    let diagnostic = error.to_diagnostic();
    assert_eq!(diagnostic.code.as_string(), "CV-REFLECT-REGISTRY-0001");
    assert_eq!(diagnostic.severity, Severity::Error);
    assert_eq!(diagnostic.module.as_deref(), Some("reflection"));
    assert_eq!(diagnostic.message, error.to_string());
    assert_eq!(extra(&diagnostic, "name"), "t::Leaf");
    assert_eq!(extra(&diagnostic, "existing"), "t::Leaf");
    assert_eq!(extra(&diagnostic, "new"), "t::Twin");
    assert!(diagnostic.suggestion.is_some());
}

#[test]
fn every_error_has_its_own_code() {
    let errors = [
        ReflectError::NameConflict {
            name: "a",
            existing: "b",
            new: "c",
        },
        ReflectError::HashCollision {
            id: 7,
            existing: "b",
            new: "c",
        },
        ReflectError::UnknownType {
            name: "x".to_string(),
        },
        ReflectError::MissingTypeData {
            path: "x",
            data: "ReflectDefault",
        },
        ReflectError::InvalidPath {
            path: "a[".to_string(),
            position: 1,
            reason: "missing `]`",
        },
        ReflectError::PathMismatch {
            path: "a.b".to_string(),
            segment: 1,
            reason: "no such field",
        },
        ReflectError::type_mismatch("u32", "String"),
        ReflectError::index_out_of_bounds(3, 2),
        ReflectError::KindMismatch {
            expected: ReflectKind::Struct,
            actual: ReflectKind::List,
        },
        ReflectError::LengthMismatch {
            expected: 3,
            actual: 2,
        },
        ReflectError::unsupported("clone", "x"),
    ];
    let codes: Vec<String> = errors
        .iter()
        .map(|error| error.to_diagnostic().code.as_string())
        .collect();
    assert_eq!(
        codes,
        [
            "CV-REFLECT-REGISTRY-0001",
            "CV-REFLECT-REGISTRY-0002",
            "CV-REFLECT-REGISTRY-0003",
            "CV-REFLECT-REGISTRY-0004",
            "CV-REFLECT-PATH-0001",
            "CV-REFLECT-PATH-0002",
            "CV-REFLECT-VALUE-0001",
            "CV-REFLECT-VALUE-0002",
            "CV-REFLECT-VALUE-0003",
            "CV-REFLECT-VALUE-0004",
            "CV-REFLECT-VALUE-0005",
        ]
    );
    for error in &errors {
        let diagnostic = error.to_diagnostic();
        assert_eq!(diagnostic.severity, Severity::Error);
        assert_eq!(diagnostic.message, error.to_string());
    }
}

#[test]
fn values_of_an_error_go_into_the_extra_fields() {
    let diagnostic = ReflectError::index_out_of_bounds(3, 2).to_diagnostic();
    assert_eq!(extra(&diagnostic, "index"), "3");
    assert_eq!(extra(&diagnostic, "len"), "2");
    let diagnostic = ReflectError::HashCollision {
        id: 255,
        existing: "a",
        new: "b",
    }
    .to_diagnostic();
    assert_eq!(extra(&diagnostic, "id"), "0x00000000000000ff");
    let diagnostic = ReflectError::KindMismatch {
        expected: ReflectKind::Struct,
        actual: ReflectKind::List,
    }
    .to_diagnostic();
    assert_eq!(extra(&diagnostic, "expected"), "struct");
    assert_eq!(extra(&diagnostic, "actual"), "list");
}

#[test]
fn an_unregistered_type_is_a_warning() {
    let mut registry = TypeRegistry::new();
    registry.register_without_dependencies::<Owner>().unwrap();
    let diagnostics = registry.validate_diagnostics();
    assert_eq!(diagnostics.len(), 1);
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.code.as_string(), "CV-REFLECT-VALIDATE-0001");
    assert_eq!(diagnostic.severity, Severity::Warning);
    assert_eq!(diagnostic.module.as_deref(), Some("reflection"));
    assert_eq!(extra(diagnostic, "owner"), "t::Owner");
    assert_eq!(extra(diagnostic, "location"), "field `leaf`");
    assert_eq!(extra(diagnostic, "dependency"), "t::Leaf");
    assert!(
        diagnostic
            .suggestion
            .as_deref()
            .unwrap()
            .contains("register_dependencies")
    );
    // Same issue, same diagnostic.
    let issue = &registry.validate()[0];
    assert_eq!(issue.to_diagnostic().message, diagnostic.message);
}

#[test]
fn a_duplicate_name_is_an_error() {
    let issue = ValidationIssue::DuplicateName {
        owner: "t::S",
        scope: "the fields".to_string(),
        name: "hp",
        first: "hp".to_string(),
        second: "mana".to_string(),
    };
    let diagnostic = issue.to_diagnostic();
    assert_eq!(diagnostic.code.as_string(), "CV-REFLECT-VALIDATE-0002");
    assert_eq!(diagnostic.severity, Severity::Error);
    assert_eq!(extra(&diagnostic, "scope"), "the fields");
    assert_eq!(extra(&diagnostic, "name"), "hp");
    assert_eq!(extra(&diagnostic, "first"), "hp");
    assert_eq!(extra(&diagnostic, "second"), "mana");
}

#[test]
fn a_valid_registry_has_no_diagnostics() {
    let mut registry = TypeRegistry::new();
    registry.register::<Owner>().unwrap();
    assert!(registry.validate_diagnostics().is_empty());
}
