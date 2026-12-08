//! Errors as diagnostics of the logging core (the `logging` feature).
//!
//! The producer is `CV-SERIAL`, the module is `serialization`. The codes (`CV-SERIAL-<category>-<number>`):
//!
//! | code | what | severity |
//! |:-----|:-----|:---------|
//! | `CV-SERIAL-WRITE-0001` | [`SerializeError::Reflect`] | Error |
//! | `CV-SERIAL-WRITE-0002` | [`SerializeError::UnregisteredType`] | Error |
//! | `CV-SERIAL-WRITE-0003` | [`SerializeError::NotPersistable`] | Error |
//! | `CV-SERIAL-WRITE-0004` | [`SerializeError::Unsupported`] | Error |
//! | `CV-SERIAL-WRITE-0005` | [`SerializeError::Limit`] | Error |
//! | `CV-SERIAL-WRITE-0006` | [`SerializeError::Other`] | Error |
//! | `CV-SERIAL-READ-0001` | [`DeserializeError::Reflect`] | Error |
//! | `CV-SERIAL-READ-0002` | [`DeserializeError::WrongValueKind`] | Error |
//! | `CV-SERIAL-READ-0003` | [`DeserializeError::MissingField`] | Error |
//! | `CV-SERIAL-READ-0004` | [`DeserializeError::UnknownField`] | Error |
//! | `CV-SERIAL-READ-0005` | [`DeserializeError::UnknownVariant`] | Error |
//! | `CV-SERIAL-READ-0006` | [`DeserializeError::UnknownType`] | Error |
//! | `CV-SERIAL-READ-0007` | [`DeserializeError::OutOfRange`] | Error |
//! | `CV-SERIAL-READ-0008` | [`DeserializeError::LengthMismatch`] | Error |
//! | `CV-SERIAL-READ-0009` | [`DeserializeError::Limit`] | Error |
//! | `CV-SERIAL-READ-0010` | [`DeserializeError::Other`] | Error |
//! | `CV-SERIAL-LOAD-0001` | [`LoadWarning::UnknownField`] | Warning |
//! | `CV-SERIAL-LOAD-0002` | [`LoadWarning::IgnoredTransientField`] | Warning |
//! | `CV-SERIAL-MIGRATE-0001` | [`MigrationSetupError::ZeroVersion`] | Error |
//! | `CV-SERIAL-MIGRATE-0002` | [`MigrationSetupError::Duplicate`] | Error |
//! | `CV-SERIAL-MIGRATE-0003` | [`MigrationSetupError::Gap`] | Error |
//! | `CV-SERIAL-STORE-0001` | `StoreError::Vfs` (with the `vfs` feature) | Error |
//! | `CV-SERIAL-STORE-0002` | `StoreError::UnknownFormat` (with the `vfs` feature) | Error |
//!
//! An error with a path ([`SerializeError::At`], [`DeserializeError::At`]) gives the diagnostic of the error inside
//! it, with the whole message and the path in the extra field `path`. A `StoreError` that wraps a write or a read
//! error gives the diagnostic of that error.

use log_core::{Diagnostic, DiagnosticBuilder, Severity};

use crate::error::{DeserializeError, LimitError, SerializeError};
use crate::migrate::MigrationSetupError;
use crate::read::{LoadReport, LoadWarning};

const PRODUCER: &str = "CV-SERIAL";
const MODULE: &str = "serialization";

fn builder(category: &str, number: u32, severity: Severity, message: String) -> DiagnosticBuilder {
    DiagnosticBuilder::new(PRODUCER, category, number, severity, message).module(MODULE)
}

/// The values of a limit that was exceeded.
fn with_limit(builder: DiagnosticBuilder, limit: &LimitError) -> DiagnosticBuilder {
    builder
        .extra("limit", limit.kind.name())
        .extra("max", limit.max.to_string())
        .extra("actual", limit.actual.to_string())
        .suggestion("raise the limit in `Limits` if the data can be trusted")
}

impl SerializeError {
    /// The error as a diagnostic of the logging core (severity `Error`; the code is in the table of the
    /// `diagnostics` module). The values of the error go into the extra fields. Available with the `logging`
    /// feature.
    pub fn to_diagnostic(&self) -> Diagnostic {
        if let Some(path) = self.path() {
            let mut diagnostic = self.without_path().to_diagnostic();
            diagnostic.message = self.to_string();
            diagnostic.extra.push(("path".to_owned(), path.to_owned()));
            return diagnostic;
        }
        let message = self.to_string();
        let builder = match self {
            Self::Reflect(cause) => builder("WRITE", 1, Severity::Error, message)
                .extra("cause", cause.to_diagnostic().code.as_string()),
            Self::UnregisteredType { type_path } => {
                builder("WRITE", 2, Severity::Error, message)
                    .extra("type", type_path.as_str())
                    .suggestion("register the type with TypeRegistry::register")
            }
            Self::NotPersistable { type_path } => builder("WRITE", 3, Severity::Error, message)
                .extra("type", type_path.as_str())
                .suggestion(
                    "mark the field `#[reflect(transient)]`, or register a ReflectEncode for the type",
                ),
            Self::Unsupported { what } => {
                builder("WRITE", 4, Severity::Error, message).extra("what", what.as_str())
            }
            Self::Limit(limit) => with_limit(builder("WRITE", 5, Severity::Error, message), limit),
            // `At` is handled above: it has a path.
            Self::Other(_) | Self::At { .. } => builder("WRITE", 6, Severity::Error, message),
        };
        builder.build()
    }
}

impl DeserializeError {
    /// The error as a diagnostic of the logging core (severity `Error`; the code is in the table of the
    /// `diagnostics` module). The values of the error go into the extra fields. Available with the `logging`
    /// feature.
    pub fn to_diagnostic(&self) -> Diagnostic {
        if let Some(path) = self.path() {
            let mut diagnostic = self.without_path().to_diagnostic();
            diagnostic.message = self.to_string();
            diagnostic.extra.push(("path".to_owned(), path.to_owned()));
            return diagnostic;
        }
        let message = self.to_string();
        let builder = match self {
            Self::Reflect(cause) => builder("READ", 1, Severity::Error, message)
                .extra("cause", cause.to_diagnostic().code.as_string()),
            Self::WrongValueKind { expected, found } => {
                builder("READ", 2, Severity::Error, message)
                    .extra("expected", *expected)
                    .extra("found", found.name())
            }
            Self::MissingField { field } => builder("READ", 3, Severity::Error, message)
                .extra("field", field.as_str())
                .suggestion(
                    "add the field to the data, give it `#[reflect(default)]`, or add a migration",
                ),
            Self::UnknownField { field } => builder("READ", 4, Severity::Error, message)
                .extra("field", field.as_str())
                .suggestion(
                    "remove the field, give the type an alias for it, or read without `strict`",
                ),
            Self::UnknownVariant { variant } => builder("READ", 5, Severity::Error, message)
                .extra("variant", variant.as_str())
                .suggestion("add `#[reflect(alias = \"...\")]` to the variant that was renamed"),
            Self::UnknownType { type_path } => builder("READ", 6, Severity::Error, message)
                .extra("type", type_path.as_str())
                .suggestion("register the type, or give it an alias for its old name"),
            Self::OutOfRange { value, target } => builder("READ", 7, Severity::Error, message)
                .extra("value", value.as_str())
                .extra("target", *target),
            Self::LengthMismatch { expected, found } => {
                builder("READ", 8, Severity::Error, message)
                    .extra("expected", expected.to_string())
                    .extra("found", found.to_string())
            }
            Self::Limit(limit) => with_limit(builder("READ", 9, Severity::Error, message), limit),
            // `At` is handled above: it has a path.
            Self::Other(_) | Self::At { .. } => builder("READ", 10, Severity::Error, message),
        };
        builder.build()
    }
}

impl LoadWarning {
    /// The warning as a diagnostic of the logging core (severity `Warning`). Available with the `logging` feature.
    pub fn to_diagnostic(&self) -> Diagnostic {
        let message = self.to_string();
        let builder = match self {
            Self::UnknownField { path, field } => builder("LOAD", 1, Severity::Warning, message)
                .extra("path", path.as_str())
                .extra("field", field.as_str())
                .suggestion("remove the field from the file, or give the type an alias for it"),
            Self::IgnoredTransientField { path, field } => {
                builder("LOAD", 2, Severity::Warning, message)
                    .extra("path", path.as_str())
                    .extra("field", field.as_str())
                    .suggestion("save the file again: transient fields are not written")
            }
        };
        builder.build()
    }
}

impl LoadReport {
    /// The warnings of the report as diagnostics, in order. Available with the `logging` feature.
    pub fn to_diagnostics(&self) -> Vec<Diagnostic> {
        self.warnings
            .iter()
            .map(LoadWarning::to_diagnostic)
            .collect()
    }
}

impl MigrationSetupError {
    /// The error as a diagnostic of the logging core (severity `Error`). Available with the `logging` feature.
    pub fn to_diagnostic(&self) -> Diagnostic {
        let message = self.to_string();
        let builder = match self {
            Self::ZeroVersion { type_path } => builder("MIGRATE", 1, Severity::Error, message)
                .extra("type", type_path.as_str())
                .suggestion("versions start at 1"),
            Self::Duplicate {
                type_path,
                from_version,
            } => builder("MIGRATE", 2, Severity::Error, message)
                .extra("type", type_path.as_str())
                .extra("from_version", from_version.to_string())
                .suggestion("register one migration for each version"),
            Self::Gap { type_path, missing } => builder("MIGRATE", 3, Severity::Error, message)
                .extra("type", type_path.as_str())
                .extra("missing", missing.to_string())
                .suggestion("add a migration from the missing version (an empty one if the data did not change)"),
        };
        builder.build()
    }
}

#[cfg(feature = "vfs")]
impl crate::store::StoreError {
    /// The error as a diagnostic of the logging core (severity `Error`). A file error and an unknown format have
    /// their own codes; an error of writing or reading gives its own diagnostic. Available with the `logging` and
    /// `vfs` features.
    pub fn to_diagnostic(&self) -> Diagnostic {
        match self {
            Self::Vfs(err) => builder("STORE", 1, Severity::Error, self.to_string())
                .extra("vfs_code", err.code().to_string())
                .build(),
            Self::Serialize(err) => err.to_diagnostic(),
            Self::Deserialize(err) => err.to_diagnostic(),
            Self::UnknownFormat => builder("STORE", 2, Severity::Error, self.to_string())
                .suggestion("save the file with `Store`, or check that it is the right file")
                .build(),
        }
    }
}
