//! What the plain-JSON files with a `format_version` have in common: the manifest ([`file`](mod@crate::file)) and
//! the project settings ([`settings`](mod@crate::settings)).
//!
//! Such a file is a JSON object with a `format_version` field. The reader looks at the version first, puts the
//! versioned envelope of `serialization` around the data *in memory* and reads it with the migrations of the file
//! type, so the file itself stays plain. See [`file`](mod@crate::file) for the rules.

use camino::Utf8Path;
use reflection::{Reflect, TypeRegistry, Typed};
use serialization::json::{self, JsonOptions};
use serialization::migrate::{self, Migrations};
use serialization::{Limits, LoadWarning, ReadOptions, Value, WriteOptions, to_value_with};

use crate::error::{ProjectError, ProjectResult};

/// The name of the field that holds the version of the format.
pub const FORMAT_VERSION_FIELD: &str = "format_version";

/// What the JSON reader and writer may build for such a file: a flat object of a few small fields.
pub(crate) const LIMITS: Limits = Limits::DEFAULT
    .with_max_depth(8)
    .with_max_collection_len(256)
    .with_max_blob_len(64 * 1024)
    .with_max_total_nodes(1024);

/// Something the reader worked around while it read a file. The file was still read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FileWarning {
    /// The file has a field this program does not know (written by a newer engine, or by hand); it was ignored.
    UnknownField {
        /// The name of the field.
        field: String,
    },
    /// Any other workaround, in words.
    Other(String),
}

impl std::fmt::Display for FileWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownField { field } => write!(f, "unknown field `{field}` was ignored"),
            Self::Other(text) => f.write_str(text),
        }
    }
}

impl From<&LoadWarning> for FileWarning {
    fn from(warning: &LoadWarning) -> Self {
        match warning {
            LoadWarning::UnknownField { path, field } if path.is_empty() => Self::UnknownField {
                field: field.clone(),
            },
            other => Self::Other(other.to_string()),
        }
    }
}

/// A value that was read from a versioned file.
#[derive(Debug)]
pub(crate) struct VersionedRead<T> {
    pub(crate) value: T,
    pub(crate) stored_version: u32,
    pub(crate) current_version: u32,
    pub(crate) warnings: Vec<FileWarning>,
}

/// Reads the text of a versioned file into a `T`. `type_path` is the stable path of `T` in `migrations`.
pub(crate) fn read_versioned<T: Typed>(
    text: &str,
    origin: &Utf8Path,
    type_path: &str,
    migrations: &Migrations,
    registry: &TypeRegistry,
) -> ProjectResult<VersionedRead<T>> {
    let read_error = |source| ProjectError::Read {
        path: origin.to_path_buf(),
        source,
    };
    // A byte order mark is what some Windows editors put in front of UTF-8 text.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let options = JsonOptions::default().with_limits(LIMITS);
    let value = json::from_str(text, &options).map_err(read_error)?;

    let stored = format_version_of(&value)?;
    let current = migrations.current_version(type_path);
    if stored > current {
        return Err(ProjectError::UnsupportedFormatVersion {
            found: stored,
            supported: current,
        });
    }

    let enveloped = migrate::tag_versioned(type_path, stored, value);
    let read_options = ReadOptions::default().with_limits(LIMITS);
    let versioned =
        migrate::from_versioned_value_as_with::<T>(registry, migrations, &enveloped, &read_options)
            .map_err(read_error)?;

    Ok(VersionedRead {
        warnings: versioned.report.warnings.iter().map(Into::into).collect(),
        value: versioned.value,
        stored_version: versioned.stored_version,
        current_version: versioned.current_version,
    })
}

/// Writes a reflected value as pretty JSON with a line break at the end. `path` is for the error only.
pub(crate) fn write_versioned(
    value: &dyn Reflect,
    registry: &TypeRegistry,
    path: Option<&Utf8Path>,
) -> ProjectResult<String> {
    let options = JsonOptions::default().with_limits(LIMITS);
    let write_options = WriteOptions::default().with_limits(LIMITS);
    let to_error = |source| ProjectError::Write {
        path: path.map_or_else(|| "<memory>".into(), Utf8Path::to_path_buf),
        source,
    };
    let value = to_value_with(registry, value, &write_options).map_err(to_error)?;
    let mut text = json::to_string(&value, &options).map_err(to_error)?;
    text.push('\n');
    Ok(text)
}

/// The `format_version` of the data of a file, before anything else is read.
fn format_version_of(value: &Value) -> ProjectResult<u32> {
    if value.as_struct().is_none() {
        return Err(ProjectError::MissingFormatVersion(
            "the file is not a JSON object".into(),
        ));
    }
    let field = value.get(FORMAT_VERSION_FIELD).ok_or_else(|| {
        ProjectError::MissingFormatVersion(format!("there is no `{FORMAT_VERSION_FIELD}` field"))
    })?;
    field
        .as_u64()
        .and_then(|number| u32::try_from(number).ok())
        .filter(|number| *number >= 1)
        .ok_or_else(|| {
            ProjectError::MissingFormatVersion(format!(
                "`{FORMAT_VERSION_FIELD}` is not a positive whole number"
            ))
        })
}
