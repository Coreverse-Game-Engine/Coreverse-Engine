//! Errors and validation issues as diagnostics of the logging core (the `logging` feature).
//!
//! The producer is `CV-REFLECT`, the module is `reflection`. The codes (`CV-REFLECT-<category>-<number>`):
//!
//! | code | category | what | severity |
//! |:-----|:---------|:-----|:---------|
//! | `CV-REFLECT-REGISTRY-0001` | registry | [`ReflectError::NameConflict`] | Error |
//! | `CV-REFLECT-REGISTRY-0002` | registry | [`ReflectError::HashCollision`] | Error |
//! | `CV-REFLECT-REGISTRY-0003` | registry | [`ReflectError::UnknownType`] | Error |
//! | `CV-REFLECT-REGISTRY-0004` | registry | [`ReflectError::MissingTypeData`] | Error |
//! | `CV-REFLECT-PATH-0001` | path | [`ReflectError::InvalidPath`] | Error |
//! | `CV-REFLECT-PATH-0002` | path | [`ReflectError::PathMismatch`] | Error |
//! | `CV-REFLECT-VALUE-0001` | value | [`ReflectError::TypeMismatch`] | Error |
//! | `CV-REFLECT-VALUE-0002` | value | [`ReflectError::IndexOutOfBounds`] | Error |
//! | `CV-REFLECT-VALUE-0003` | value | [`ReflectError::KindMismatch`] | Error |
//! | `CV-REFLECT-VALUE-0004` | value | [`ReflectError::LengthMismatch`] | Error |
//! | `CV-REFLECT-VALUE-0005` | value | [`ReflectError::Unsupported`] | Error |
//! | `CV-REFLECT-VALIDATE-0001` | validate | [`ValidationIssue::UnregisteredType`] | Warning |
//! | `CV-REFLECT-VALIDATE-0002` | validate | [`ValidationIssue::DuplicateName`] | Error |

use log_core::{Diagnostic, DiagnosticBuilder, Severity};

use crate::error::ReflectError;
use crate::registry::TypeRegistry;
use crate::validate::ValidationIssue;

const PRODUCER: &str = "CV-REFLECT";
const MODULE: &str = "reflection";

impl ReflectError {
    /// The error as a diagnostic of the logging core (severity `Error`; the code is in the table of the
    /// `diagnostics` module). The values of the error go into the extra fields. Available with the `logging`
    /// feature.
    ///
    /// ```ignore
    /// if let Err(error) = registry.register::<Player>() {
    ///     logger.emit(error.to_diagnostic());
    /// }
    /// ```
    pub fn to_diagnostic(&self) -> Diagnostic {
        let (category, number) = match self {
            Self::NameConflict { .. } => ("REGISTRY", 1),
            Self::HashCollision { .. } => ("REGISTRY", 2),
            Self::UnknownType { .. } => ("REGISTRY", 3),
            Self::MissingTypeData { .. } => ("REGISTRY", 4),
            Self::InvalidPath { .. } => ("PATH", 1),
            Self::PathMismatch { .. } => ("PATH", 2),
            Self::TypeMismatch { .. } => ("VALUE", 1),
            Self::IndexOutOfBounds { .. } => ("VALUE", 2),
            Self::KindMismatch { .. } => ("VALUE", 3),
            Self::LengthMismatch { .. } => ("VALUE", 4),
            Self::Unsupported { .. } => ("VALUE", 5),
        };
        let builder = DiagnosticBuilder::new(
            PRODUCER,
            category,
            number,
            Severity::Error,
            self.to_string(),
        )
        .module(MODULE);
        let builder = match self {
            Self::NameConflict {
                name,
                existing,
                new,
            } => builder
                .extra("name", *name)
                .extra("existing", *existing)
                .extra("new", *new)
                .suggestion("give one of the types another path with #[reflect(name = \"...\")]"),
            Self::HashCollision { id, existing, new } => builder
                .extra("id", format!("{id:#018x}"))
                .extra("existing", *existing)
                .extra("new", *new)
                .suggestion("give one of the types another path with #[reflect(name = \"...\")]"),
            Self::UnknownType { name } => builder
                .extra("name", name.as_str())
                .suggestion("register the type with TypeRegistry::register"),
            Self::MissingTypeData { path, data } => builder
                .extra("path", *path)
                .extra("data", *data)
                .suggestion("add it with #[reflect(...)] or TypeRegistry::add_type_data"),
            Self::InvalidPath {
                path,
                position,
                reason,
            } => builder
                .extra("path", path.as_str())
                .extra("position", position.to_string())
                .extra("reason", *reason),
            Self::PathMismatch {
                path,
                segment,
                reason,
            } => builder
                .extra("path", path.as_str())
                .extra("segment", segment.to_string())
                .extra("reason", *reason),
            Self::TypeMismatch { expected, actual } => builder
                .extra("expected", *expected)
                .extra("actual", *actual),
            Self::IndexOutOfBounds { index, len } => builder
                .extra("index", index.to_string())
                .extra("len", len.to_string()),
            Self::KindMismatch { expected, actual } => builder
                .extra("expected", expected.to_string())
                .extra("actual", actual.to_string()),
            Self::LengthMismatch { expected, actual } => builder
                .extra("expected", expected.to_string())
                .extra("actual", actual.to_string()),
            Self::Unsupported { operation, path } => {
                builder.extra("operation", *operation).extra("path", *path)
            }
        };
        builder.build()
    }
}

impl ValidationIssue {
    /// The issue as a diagnostic of the logging core: `Warning` for a type that is not registered, `Error` for a
    /// name that is used twice. Available with the `logging` feature.
    pub fn to_diagnostic(&self) -> Diagnostic {
        match self {
            Self::UnregisteredType {
                owner,
                location,
                dependency,
            } => {
                DiagnosticBuilder::new(PRODUCER, "VALIDATE", 1, Severity::Warning, self.to_string())
                    .module(MODULE)
                    .extra("owner", *owner)
                    .extra("location", location.as_str())
                    .extra("dependency", *dependency)
                    .suggestion("call TypeRegistry::register_dependencies")
                    .build()
            }
            Self::DuplicateName {
                owner,
                scope,
                name,
                first,
                second,
            } => DiagnosticBuilder::new(PRODUCER, "VALIDATE", 2, Severity::Error, self.to_string())
                .module(MODULE)
                .extra("owner", *owner)
                .extra("scope", scope.as_str())
                .extra("name", *name)
                .extra("first", first.as_str())
                .extra("second", second.as_str())
                .suggestion("rename one of them, or remove the alias")
                .build(),
        }
    }
}

impl TypeRegistry {
    /// [`validate`](TypeRegistry::validate) with every issue turned into a diagnostic
    /// ([`ValidationIssue::to_diagnostic`]), in the same order. Available with the `logging` feature.
    pub fn validate_diagnostics(&self) -> Vec<Diagnostic> {
        self.validate()
            .iter()
            .map(ValidationIssue::to_diagnostic)
            .collect()
    }
}
