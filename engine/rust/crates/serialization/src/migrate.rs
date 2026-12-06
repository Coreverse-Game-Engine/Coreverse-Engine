//! Versions and migrations: reading data that was written by an older version of a type.
//!
//! Types change. A field is split in two, a unit changes from degrees to radians, a list becomes a map. Files that
//! were saved before the change must still load. Renames are handled by the aliases of reflection (a field, a variant
//! or a type that was called something else is found by its old name, see [`from_value`](crate::from_value)); for
//! everything else there are *migrations*: functions that change the old [`Value`] into what the current type reads.
//!
//! # Versions
//!
//! The version of a type is a number from 1. A migration `from` version *n* turns data of version *n* into data of
//! version *n + 1*; the current version of a type is one more than the highest `from` that was registered (1 if there
//! are none). So a type is at version 3 exactly when it has migrations from 1 and from 2, and bumping the version means
//! adding a migration (an empty one if the data did not change).
//!
//! [`Migrations`] holds the migrations by type path. Register them under the *current* path of the type.
//!
//! # Where the version is saved
//!
//! In a *versioned envelope*, the [tagged envelope](crate::envelope) with one more field: `$type`, `$version` and
//! `$value`. [`to_versioned_value`] writes one; [`from_versioned_value`] and [`from_versioned_value_as`] read one,
//! find the type by path, alias or old name, bring the data up to date and read it. An envelope without `$version`
//! (an [ordinary tagged envelope](crate::to_tagged_value), or data from before versions existed) counts as version 1.
//! Data with a version *newer* than the program knows is an error: it cannot be read safely.
//!
//! Only the root of a file is versioned. A migration sees the whole value under it, nested values included, and
//! changes what it needs; [`walk_mut`], [`field_mut`], [`rename_field`], [`remove_field`] and [`add_field`] help.
//! The helpers that work on structs and sequences behave the same for every format, because the formats read
//! objects as structs; variants are read in different shapes by the formats, so renaming one is better done with an
//! alias.
//!
//! The functions at the end ([`write_json_document`], [`read_json_document`], [`write_binary_document`],
//! [`read_binary_document`]) put the versioned envelope inside the document of the JSON and the binary format.

use std::borrow::Cow;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use reflection::{Reflect, TypeRegistry, Typed};

use crate::binary::{self, BinaryOptions};
use crate::envelope::{TYPE_FIELD, VALUE_FIELD};
use crate::error::{DeserializeError, DeserializeResult, SerializeError, SerializeResult};
use crate::json::{self, JsonOptions};
use crate::read::{LoadReport, ReadOptions, from_value_dyn_with, from_value_with};
use crate::value::{EnumData, Value};
use crate::write::{WriteOptions, to_value_with};

/// The name of the field of a versioned envelope that holds the version of the type.
pub const VERSION_FIELD: &str = "$version";

type Step = Arc<dyn Fn(&mut Value) -> DeserializeResult<()> + Send + Sync>;

/// Why a set of migrations is wrong. It is a mistake of the program, not of the data.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MigrationSetupError {
    /// Versions start at 1; there is no migration from 0.
    ZeroVersion {
        /// The type the migration was meant for.
        type_path: String,
    },
    /// There already is a migration from this version of the type.
    Duplicate {
        /// The type.
        type_path: String,
        /// The version the two migrations start from.
        from_version: u32,
    },
    /// A type has a migration from a later version but none from this one, so old data could not be brought up to
    /// date.
    Gap {
        /// The type.
        type_path: String,
        /// The version without a migration.
        missing: u32,
    },
}

impl fmt::Display for MigrationSetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroVersion { type_path } => write!(
                f,
                "`{type_path}`: versions start at 1, there is no migration from version 0"
            ),
            Self::Duplicate {
                type_path,
                from_version,
            } => write!(
                f,
                "`{type_path}` already has a migration from version {from_version}"
            ),
            Self::Gap { type_path, missing } => write!(
                f,
                "`{type_path}` has migrations from later versions but none from version {missing}"
            ),
        }
    }
}

impl Error for MigrationSetupError {}

/// The migrations of the types of a program, by type path.
///
/// ```
/// use serialization::migrate::{self, Migrations};
/// use serialization::Value;
///
/// let mut migrations = Migrations::new();
/// migrations
///     .add("game::Hero", 1, |value| {
///         migrate::rename_field(value, "hp", "health");
///         Ok(())
///     })
///     .unwrap();
/// assert_eq!(migrations.current_version("game::Hero"), 2);
/// assert_eq!(migrations.current_version("game::Other"), 1);
///
/// let mut old = Value::Struct(vec![("hp".to_string(), Value::Int(10))]);
/// assert_eq!(migrations.migrate("game::Hero", 1, &mut old).unwrap(), 1);
/// assert_eq!(old.get("health"), Some(&Value::Int(10)));
/// ```
#[derive(Clone, Default)]
pub struct Migrations {
    steps: HashMap<(String, u32), Step>,
    /// The highest version a migration starts from, by type.
    highest: HashMap<String, u32>,
}

impl Migrations {
    /// No migrations: every type is at version 1.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers the migration of `type_path` from `from_version` to the next version.
    ///
    /// # Errors
    ///
    /// [`MigrationSetupError::ZeroVersion`] for version 0, [`MigrationSetupError::Duplicate`] if the type already
    /// has a migration from that version.
    pub fn add(
        &mut self,
        type_path: impl Into<String>,
        from_version: u32,
        step: impl Fn(&mut Value) -> DeserializeResult<()> + Send + Sync + 'static,
    ) -> Result<&mut Self, MigrationSetupError> {
        let type_path = type_path.into();
        if from_version == 0 {
            return Err(MigrationSetupError::ZeroVersion { type_path });
        }
        match self.steps.entry((type_path.clone(), from_version)) {
            Entry::Occupied(_) => Err(MigrationSetupError::Duplicate {
                type_path,
                from_version,
            }),
            Entry::Vacant(slot) => {
                slot.insert(Arc::new(step));
                let highest = self.highest.entry(type_path).or_insert(0);
                *highest = (*highest).max(from_version);
                Ok(self)
            }
        }
    }

    /// The current version of a type: one more than the highest version it has a migration from, 1 if it has none.
    pub fn current_version(&self, type_path: &str) -> u32 {
        self.highest
            .get(type_path)
            .map_or(1, |highest| highest.saturating_add(1))
    }

    /// Checks that every type has a migration from every version below its current one.
    ///
    /// # Errors
    ///
    /// [`MigrationSetupError::Gap`] for the first type (in the order of the paths) and the lowest version that has
    /// no migration.
    pub fn validate(&self) -> Result<(), MigrationSetupError> {
        let mut paths: Vec<&String> = self.highest.keys().collect();
        paths.sort();
        for path in paths {
            let mut versions: Vec<u32> = self
                .steps
                .keys()
                .filter(|(candidate, _)| candidate == path)
                .map(|(_, version)| *version)
                .collect();
            versions.sort_unstable();
            let mut expected = 1_u32;
            for version in versions {
                if version != expected {
                    return Err(MigrationSetupError::Gap {
                        type_path: path.clone(),
                        missing: expected,
                    });
                }
                expected += 1;
            }
        }
        Ok(())
    }

    /// Brings `value`, the data of a `type_path` that was saved at `from_version`, up to the current version. The
    /// number of migrations that ran.
    ///
    /// # Errors
    ///
    /// An error if `from_version` is 0 or newer than the current version, if a migration is missing, or if a
    /// migration fails (the message says which one).
    pub fn migrate(
        &self,
        type_path: &str,
        from_version: u32,
        value: &mut Value,
    ) -> DeserializeResult<u32> {
        let current = self.current_version(type_path);
        if from_version == 0 {
            return Err(DeserializeError::other("a version starts at 1, not 0"));
        }
        if from_version > current {
            return Err(newer(type_path, from_version, current));
        }
        let mut applied = 0;
        for version in from_version..current {
            let Some(step) = self.steps.get(&(type_path.to_owned(), version)) else {
                return Err(DeserializeError::other(format!(
                    "`{type_path}` has no migration from version {version}"
                )));
            };
            step(value).map_err(|err| {
                DeserializeError::other(format!(
                    "migrating `{type_path}` from version {version} to {}: {err}",
                    version + 1
                ))
            })?;
            applied += 1;
        }
        Ok(applied)
    }
}

impl fmt::Debug for Migrations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut versions: Vec<(&String, u32)> = self
            .highest
            .iter()
            .map(|(path, highest)| (path, highest.saturating_add(1)))
            .collect();
        versions.sort();
        f.debug_struct("Migrations")
            .field("current_versions", &versions)
            .finish_non_exhaustive()
    }
}

fn newer(type_path: &str, found: u32, current: u32) -> DeserializeError {
    DeserializeError::other(format!(
        "the data of `{type_path}` has version {found}, newer than the version {current} this program knows"
    ))
}

// ---------------------------------------------------------------------------------------------------------
// The versioned envelope
// ---------------------------------------------------------------------------------------------------------

/// Wraps `value` in a versioned envelope: a struct of `$type`, `$version` and `$value`.
pub fn tag_versioned(type_path: &str, version: u32, value: Value) -> Value {
    Value::Struct(vec![
        (TYPE_FIELD.to_owned(), Value::String(type_path.to_owned())),
        (VERSION_FIELD.to_owned(), Value::UInt(u64::from(version))),
        (VALUE_FIELD.to_owned(), value),
    ])
}

/// The type path, the version (a value, not checked) and the data of a versioned envelope, or of an ordinary
/// [tagged envelope](crate::envelope) (then without a version); `None` if `value` is neither.
pub fn untag_versioned(value: &Value) -> Option<(&str, Option<&Value>, &Value)> {
    match value.as_struct()? {
        [(type_name, Value::String(path)), (value_name, data)]
            if type_name.as_str() == TYPE_FIELD && value_name.as_str() == VALUE_FIELD =>
        {
            Some((path.as_str(), None, data))
        }
        [
            (type_name, Value::String(path)),
            (version_name, version),
            (value_name, data),
        ] if type_name.as_str() == TYPE_FIELD
            && version_name.as_str() == VERSION_FIELD
            && value_name.as_str() == VALUE_FIELD =>
        {
            Some((path.as_str(), Some(version), data))
        }
        _ => None,
    }
}

fn read_version(value: &Value) -> DeserializeResult<u32> {
    value
        .as_u64()
        .and_then(|number| u32::try_from(number).ok())
        .filter(|number| *number >= 1)
        .ok_or_else(|| DeserializeError::other("`$version` is not a positive number"))
}

/// A value that was read with its version, and the report of the reading.
#[derive(Debug, Clone, PartialEq)]
pub struct Versioned<T> {
    /// The value.
    pub value: T,
    /// What the reader had to work around.
    pub report: LoadReport,
    /// The version of the type the data was saved at.
    pub stored_version: u32,
    /// The current version of the type.
    pub current_version: u32,
}

impl<T> Versioned<T> {
    /// Whether the data had to be migrated.
    pub fn was_migrated(&self) -> bool {
        self.stored_version != self.current_version
    }
}

// ---------------------------------------------------------------------------------------------------------
// Writing and reading versioned values
// ---------------------------------------------------------------------------------------------------------

/// Writes a reflected value as a [`Value`] in a versioned envelope that names its type and its current version,
/// with the default [`WriteOptions`].
///
/// # Errors
///
/// See [`to_versioned_value_with`].
pub fn to_versioned_value(
    registry: &TypeRegistry,
    migrations: &Migrations,
    value: &dyn Reflect,
) -> SerializeResult<Value> {
    to_versioned_value_with(registry, migrations, value, &WriteOptions::default())
}

/// Writes a reflected value as a [`Value`] in a versioned envelope that names its type and its current version
/// (see [`Migrations::current_version`]).
///
/// # Errors
///
/// [`SerializeError::UnregisteredType`] if the type of `value` is not in `registry` (a reader could not find it),
/// and the errors of [`to_value_with`].
pub fn to_versioned_value_with(
    registry: &TypeRegistry,
    migrations: &Migrations,
    value: &dyn Reflect,
    options: &WriteOptions,
) -> SerializeResult<Value> {
    let path = value.type_info().path();
    let Some(registration) = registry.get_by_path(path) else {
        return Err(SerializeError::UnregisteredType {
            type_path: path.to_owned(),
        });
    };
    let data = to_value_with(registry, value, options)?;
    let version = migrations.current_version(registration.path());
    Ok(tag_versioned(registration.path(), version, data))
}

/// An envelope that was resolved and brought up to date.
struct Prepared<'v> {
    path: &'static str,
    data: Cow<'v, Value>,
    stored: u32,
    current: u32,
}

/// Finds the type of an envelope, checks its version and migrates its data. `expected` is the path the type
/// must have, if the caller asked for a type.
fn prepare<'v>(
    registry: &TypeRegistry,
    migrations: &Migrations,
    value: &'v Value,
    expected: Option<&str>,
) -> DeserializeResult<Prepared<'v>> {
    let Some((type_path, version, data)) = untag_versioned(value) else {
        return Err(DeserializeError::wrong_kind(
            "versioned envelope",
            value.kind(),
        ));
    };
    let registration =
        registry
            .get_by_path(type_path)
            .ok_or_else(|| DeserializeError::UnknownType {
                type_path: type_path.to_owned(),
            })?;
    let path = registration.path();
    if let Some(expected) = expected
        && path != expected
    {
        return Err(DeserializeError::other(format!(
            "the data holds a `{path}`, not a `{expected}`"
        )));
    }
    let stored = match version {
        Some(version) => read_version(version)?,
        None => 1,
    };
    let current = migrations.current_version(path);
    if stored > current {
        return Err(newer(path, stored, current));
    }
    let data = if stored == current {
        Cow::Borrowed(data)
    } else {
        let mut owned = data.clone();
        migrations.migrate(path, stored, &mut owned)?;
        Cow::Owned(owned)
    };
    Ok(Prepared {
        path,
        data,
        stored,
        current,
    })
}

/// Reads a value from a versioned envelope, with the default [`ReadOptions`], without the report.
///
/// # Errors
///
/// See [`from_versioned_value_with`].
pub fn from_versioned_value(
    registry: &TypeRegistry,
    migrations: &Migrations,
    value: &Value,
) -> DeserializeResult<Box<dyn Reflect>> {
    from_versioned_value_with(registry, migrations, value, &ReadOptions::default())
        .map(|versioned| versioned.value)
}

/// Reads a value from a versioned envelope (or an ordinary tagged envelope, which counts as version 1): the type is
/// the one named by `$type`, found by path, alias or old name; its data is brought up to date with `migrations` and
/// then read with [`from_value_dyn_with`].
///
/// # Errors
///
/// [`DeserializeError::WrongValueKind`] if `value` is not an envelope, [`DeserializeError::UnknownType`] if the type
/// is not registered, an error if the version is not a positive number, is newer than the current version of the
/// type, or a migration is missing or fails, and the errors of [`from_value_dyn_with`].
pub fn from_versioned_value_with(
    registry: &TypeRegistry,
    migrations: &Migrations,
    value: &Value,
    options: &ReadOptions,
) -> DeserializeResult<Versioned<Box<dyn Reflect>>> {
    let prepared = prepare(registry, migrations, value, None)?;
    let loaded = from_value_dyn_with(registry, prepared.path, &prepared.data, options)?;
    Ok(Versioned {
        value: loaded.value,
        report: loaded.report,
        stored_version: prepared.stored,
        current_version: prepared.current,
    })
}

/// Reads a value of type `T` from a versioned envelope, with the default [`ReadOptions`], without the report.
///
/// # Errors
///
/// See [`from_versioned_value_as_with`].
pub fn from_versioned_value_as<T: Typed>(
    registry: &TypeRegistry,
    migrations: &Migrations,
    value: &Value,
) -> DeserializeResult<T> {
    from_versioned_value_as_with::<T>(registry, migrations, value, &ReadOptions::default())
        .map(|versioned| versioned.value)
}

/// Reads a value of type `T` from a versioned envelope. `T` must be registered (so that an alias or an old name in
/// `$type` can be resolved) and the envelope must hold a `T`.
///
/// # Errors
///
/// The errors of [`from_versioned_value_with`]; also an error if the envelope holds another type than `T`.
pub fn from_versioned_value_as_with<T: Typed>(
    registry: &TypeRegistry,
    migrations: &Migrations,
    value: &Value,
    options: &ReadOptions,
) -> DeserializeResult<Versioned<T>> {
    let expected = T::static_type_info().path();
    let prepared = prepare(registry, migrations, value, Some(expected))?;
    let loaded = from_value_with::<T>(registry, &prepared.data, options)?;
    Ok(Versioned {
        value: loaded.value,
        report: loaded.report,
        stored_version: prepared.stored,
        current_version: prepared.current,
    })
}

// ---------------------------------------------------------------------------------------------------------
// Documents
// ---------------------------------------------------------------------------------------------------------

/// Writes a reflected value as a JSON document whose data is a versioned envelope
/// ([`to_versioned_value_with`] and [`json::to_document_string`]).
///
/// # Errors
///
/// The errors of [`to_versioned_value_with`] and [`json::to_document_string`].
pub fn write_json_document(
    registry: &TypeRegistry,
    migrations: &Migrations,
    value: &dyn Reflect,
    options: &JsonOptions,
) -> SerializeResult<String> {
    let write_options = WriteOptions::default().with_limits(options.limits);
    let written = to_versioned_value_with(registry, migrations, value, &write_options)?;
    json::to_document_string(&written, options)
}

/// Reads a JSON document whose data is a versioned envelope into a value of type `T`
/// ([`json::from_document_str`] and [`from_versioned_value_as_with`]).
///
/// # Errors
///
/// The errors of [`json::from_document_str`] and [`from_versioned_value_as_with`].
pub fn read_json_document<T: Typed>(
    registry: &TypeRegistry,
    migrations: &Migrations,
    text: &str,
    options: &JsonOptions,
) -> DeserializeResult<Versioned<T>> {
    let document = json::from_document_str(text, options)?;
    let read_options = ReadOptions::default()
        .with_limits(options.limits)
        .with_strict(options.strict);
    from_versioned_value_as_with::<T>(registry, migrations, &document.data, &read_options)
}

/// Writes a reflected value as a binary file whose data is a versioned envelope
/// ([`to_versioned_value_with`] and [`binary::to_bytes`]).
///
/// # Errors
///
/// The errors of [`to_versioned_value_with`] and [`binary::to_bytes`].
pub fn write_binary_document(
    registry: &TypeRegistry,
    migrations: &Migrations,
    value: &dyn Reflect,
    options: &BinaryOptions,
) -> SerializeResult<Vec<u8>> {
    let write_options = WriteOptions::default().with_limits(options.limits);
    let written = to_versioned_value_with(registry, migrations, value, &write_options)?;
    binary::to_bytes(&written, options)
}

/// Reads a binary file whose data is a versioned envelope into a value of type `T` ([`binary::from_bytes`] and
/// [`from_versioned_value_as_with`]).
///
/// # Errors
///
/// The errors of [`binary::from_bytes`] and [`from_versioned_value_as_with`].
pub fn read_binary_document<T: Typed>(
    registry: &TypeRegistry,
    migrations: &Migrations,
    bytes: &[u8],
    options: &BinaryOptions,
) -> DeserializeResult<Versioned<T>> {
    let value = binary::from_bytes(bytes, options)?;
    let read_options = ReadOptions::default()
        .with_limits(options.limits)
        .with_strict(options.strict);
    from_versioned_value_as_with::<T>(registry, migrations, &value, &read_options)
}

// ---------------------------------------------------------------------------------------------------------
// Helpers for writing migrations
// ---------------------------------------------------------------------------------------------------------

/// The field called `name` of a struct, if `value` is a struct that has one (the first, if the name occurs twice).
pub fn field_mut<'v>(value: &'v mut Value, name: &str) -> Option<&'v mut Value> {
    let Value::Struct(fields) = value else {
        return None;
    };
    fields
        .iter_mut()
        .find(|entry| entry.0.as_str() == name)
        .map(|entry| &mut entry.1)
}

/// Renames a field of a struct. `false`, and nothing changes, if `value` is not a struct, has no field `from`, or
/// already has a field `to`.
pub fn rename_field(value: &mut Value, from: &str, to: &str) -> bool {
    let Value::Struct(fields) = value else {
        return false;
    };
    if fields.iter().any(|entry| entry.0.as_str() == to) {
        return false;
    }
    match fields.iter_mut().find(|entry| entry.0.as_str() == from) {
        Some(entry) => {
            entry.0 = to.to_owned();
            true
        }
        None => false,
    }
}

/// Removes a field of a struct and gives it back; `None` if `value` is not a struct or has no such field.
pub fn remove_field(value: &mut Value, name: &str) -> Option<Value> {
    let Value::Struct(fields) = value else {
        return None;
    };
    let index = fields.iter().position(|entry| entry.0.as_str() == name)?;
    Some(fields.remove(index).1)
}

/// Adds a field at the end of a struct. `false`, and nothing changes, if `value` is not a struct or already has a
/// field with this name. (A reader finds fields by name, so the place does not matter.)
pub fn add_field(value: &mut Value, name: &str, field: Value) -> bool {
    let Value::Struct(fields) = value else {
        return false;
    };
    if fields.iter().any(|entry| entry.0.as_str() == name) {
        return false;
    }
    fields.push((name.to_owned(), field));
    true
}

/// Visits `value` and every value inside it, each before the values inside it, so `visit` may replace a value and
/// the walk goes on into the new one. The walk recurses as deep as the value is nested, which the readers limit.
pub fn walk_mut(value: &mut Value, visit: &mut dyn FnMut(&mut Value)) {
    visit(value);
    match value {
        Value::Seq(items) => {
            for item in items {
                walk_mut(item, visit);
            }
        }
        Value::Map(entries) => {
            for (key, item) in entries {
                walk_mut(key, visit);
                walk_mut(item, visit);
            }
        }
        Value::Struct(fields) => {
            for (_, item) in fields {
                walk_mut(item, visit);
            }
        }
        Value::Enum(variant) => match &mut variant.data {
            EnumData::Unit => {}
            EnumData::Tuple(items) => {
                for item in items {
                    walk_mut(item, visit);
                }
            }
            EnumData::Struct(fields) => {
                for (_, item) in fields {
                    walk_mut(item, visit);
                }
            }
        },
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::EnumValue;

    fn record(fields: &[(&str, Value)]) -> Value {
        Value::Struct(
            fields
                .iter()
                .map(|(name, value)| ((*name).to_string(), value.clone()))
                .collect(),
        )
    }

    fn append(text: &'static str) -> impl Fn(&mut Value) -> DeserializeResult<()> + Send + Sync {
        move |value| {
            if let Value::String(current) = value {
                current.push_str(text);
            }
            Ok(())
        }
    }

    #[test]
    fn a_type_without_migrations_is_at_version_one() {
        let migrations = Migrations::new();
        assert_eq!(migrations.current_version("game::Hero"), 1);
        assert!(migrations.validate().is_ok());
    }

    #[test]
    fn the_current_version_is_one_more_than_the_highest_migration() {
        let mut migrations = Migrations::new();
        migrations.add("a", 1, append("1")).unwrap();
        assert_eq!(migrations.current_version("a"), 2);
        migrations.add("a", 2, append("2")).unwrap();
        assert_eq!(migrations.current_version("a"), 3);
        assert_eq!(migrations.current_version("b"), 1);
        assert!(migrations.validate().is_ok());
    }

    #[test]
    fn bad_registrations_are_refused() {
        let mut migrations = Migrations::new();
        let err = migrations.add("a", 0, append("")).unwrap_err();
        assert_eq!(
            err,
            MigrationSetupError::ZeroVersion {
                type_path: "a".to_string()
            }
        );
        migrations.add("a", 1, append("")).unwrap();
        let err = migrations.add("a", 1, append("")).unwrap_err();
        assert_eq!(
            err,
            MigrationSetupError::Duplicate {
                type_path: "a".to_string(),
                from_version: 1
            }
        );
        assert!(err.to_string().contains("already has a migration"));
        assert_eq!(migrations.current_version("a"), 2);
    }

    #[test]
    fn a_gap_is_found_by_validate() {
        let mut migrations = Migrations::new();
        migrations.add("b", 2, append("")).unwrap();
        migrations.add("a", 1, append("")).unwrap();
        let err = migrations.validate().unwrap_err();
        assert_eq!(
            err,
            MigrationSetupError::Gap {
                type_path: "b".to_string(),
                missing: 1
            }
        );
        assert!(err.to_string().contains("none from version 1"));
        migrations.add("b", 1, append("")).unwrap();
        assert!(migrations.validate().is_ok());
    }

    #[test]
    fn migrations_run_in_order_from_the_stored_version() {
        let mut migrations = Migrations::new();
        migrations
            .add("t", 1, append("-1"))
            .unwrap()
            .add("t", 2, append("-2"))
            .unwrap()
            .add("t", 3, append("-3"))
            .unwrap();
        let mut value = Value::from("x");
        assert_eq!(migrations.migrate("t", 1, &mut value).unwrap(), 3);
        assert_eq!(value, Value::from("x-1-2-3"));
        let mut value = Value::from("x");
        assert_eq!(migrations.migrate("t", 3, &mut value).unwrap(), 1);
        assert_eq!(value, Value::from("x-3"));
        let mut value = Value::from("x");
        assert_eq!(migrations.migrate("t", 4, &mut value).unwrap(), 0);
        assert_eq!(value, Value::from("x"));
    }

    #[test]
    fn versions_that_cannot_be_migrated_are_refused() {
        let mut migrations = Migrations::new();
        migrations.add("t", 1, append("")).unwrap();
        let mut value = Value::Null;
        let err = migrations.migrate("t", 0, &mut value).unwrap_err();
        assert!(err.to_string().contains("starts at 1"));
        let err = migrations.migrate("t", 3, &mut value).unwrap_err();
        assert!(err.to_string().contains("newer"));
        // A gap that `validate` would have found.
        let mut gappy = Migrations::new();
        gappy.add("g", 2, append("")).unwrap();
        let err = gappy.migrate("g", 1, &mut value).unwrap_err();
        assert!(err.to_string().contains("no migration from version 1"));
    }

    #[test]
    fn a_failing_migration_says_which_one() {
        let mut migrations = Migrations::new();
        migrations
            .add("t", 1, |_| Err(DeserializeError::missing_field("hp")))
            .unwrap();
        let mut value = Value::Null;
        let err = migrations.migrate("t", 1, &mut value).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("migrating `t` from version 1 to 2"), "{text}");
        assert!(text.contains("hp"), "{text}");
    }

    #[test]
    fn debug_lists_the_versions() {
        let mut migrations = Migrations::new();
        migrations.add("t", 1, append("")).unwrap();
        let text = format!("{migrations:?}");
        assert!(text.contains("Migrations"));
        assert!(text.contains("\"t\""));
    }

    #[test]
    fn the_versioned_envelope_round_trips() {
        let envelope = tag_versioned("game::Hero", 3, Value::from(5_u8));
        let (path, version, data) = untag_versioned(&envelope).expect("an envelope");
        assert_eq!(path, "game::Hero");
        assert_eq!(version, Some(&Value::UInt(3)));
        assert_eq!(data, &Value::UInt(5));
        assert_eq!(envelope.get(VERSION_FIELD), Some(&Value::UInt(3)));
    }

    #[test]
    fn an_ordinary_tagged_envelope_has_no_version() {
        let envelope = crate::envelope::tag("game::Hero", Value::Null);
        let (path, version, data) = untag_versioned(&envelope).expect("an envelope");
        assert_eq!(path, "game::Hero");
        assert_eq!(version, None);
        assert_eq!(data, &Value::Null);
    }

    #[test]
    fn other_values_are_not_versioned_envelopes() {
        assert!(untag_versioned(&Value::Null).is_none());
        assert!(untag_versioned(&Value::Struct(Vec::new())).is_none());
        let swapped = Value::Struct(vec![
            (VERSION_FIELD.to_string(), Value::UInt(1)),
            (TYPE_FIELD.to_string(), Value::from("t")),
            (VALUE_FIELD.to_string(), Value::Null),
        ]);
        assert!(untag_versioned(&swapped).is_none());
        let not_text = Value::Struct(vec![
            (TYPE_FIELD.to_string(), Value::Null),
            (VALUE_FIELD.to_string(), Value::Null),
        ]);
        assert!(untag_versioned(&not_text).is_none());
    }

    #[test]
    fn versions_must_be_positive_numbers() {
        assert_eq!(read_version(&Value::UInt(2)).unwrap(), 2);
        assert_eq!(read_version(&Value::Int(1)).unwrap(), 1);
        assert!(read_version(&Value::UInt(0)).is_err());
        assert!(read_version(&Value::Int(-1)).is_err());
        assert!(read_version(&Value::UInt(u64::MAX)).is_err());
        assert!(read_version(&Value::from("1")).is_err());
        assert!(read_version(&Value::F64(1.0)).is_err());
    }

    #[test]
    fn struct_helpers_change_structs_only() {
        let mut value = record(&[("hp", Value::Int(10)), ("name", Value::from("Ada"))]);
        assert_eq!(field_mut(&mut value, "hp"), Some(&mut Value::Int(10)));
        assert!(field_mut(&mut value, "nope").is_none());
        if let Some(hp) = field_mut(&mut value, "hp") {
            *hp = Value::Int(11);
        }
        assert_eq!(value.get("hp"), Some(&Value::Int(11)));

        assert!(rename_field(&mut value, "hp", "health"));
        assert!(value.get("hp").is_none());
        assert_eq!(value.get("health"), Some(&Value::Int(11)));
        // The new name is taken, the old one is gone.
        assert!(!rename_field(&mut value, "health", "name"));
        assert!(!rename_field(&mut value, "hp", "x"));

        assert!(add_field(&mut value, "level", Value::Int(1)));
        assert!(!add_field(&mut value, "level", Value::Int(2)));
        assert_eq!(value.get("level"), Some(&Value::Int(1)));

        assert_eq!(remove_field(&mut value, "name"), Some(Value::from("Ada")));
        assert_eq!(remove_field(&mut value, "name"), None);

        let mut other = Value::Null;
        assert!(field_mut(&mut other, "a").is_none());
        assert!(!rename_field(&mut other, "a", "b"));
        assert!(remove_field(&mut other, "a").is_none());
        assert!(!add_field(&mut other, "a", Value::Null));
    }

    #[test]
    fn walk_visits_every_value_before_its_children() {
        let mut value = Value::Struct(vec![
            ("a".to_string(), Value::Int(1)),
            (
                "b".to_string(),
                Value::from(vec![
                    Value::Int(2),
                    Value::from(EnumValue::tuple("T", vec![Value::Int(3)])),
                ]),
            ),
            (
                "c".to_string(),
                Value::Map(vec![(Value::Int(4), Value::Int(5))]),
            ),
            (
                "d".to_string(),
                Value::from(EnumValue::structure(
                    "S",
                    vec![("x".to_string(), Value::Int(6))],
                )),
            ),
            ("e".to_string(), Value::from(EnumValue::unit("U"))),
        ]);
        let mut seen = Vec::new();
        walk_mut(&mut value, &mut |node| {
            if let Value::Int(number) = node {
                seen.push(*number);
            }
        });
        assert_eq!(seen, [1, 2, 3, 4, 5, 6]);

        let mut count = 0;
        walk_mut(&mut value, &mut |_| count += 1);
        assert_eq!(count, value.node_count());
    }

    #[test]
    fn walk_may_change_values() {
        let mut value = Value::from(vec![Value::Int(1), Value::from(vec![Value::Int(2)])]);
        walk_mut(&mut value, &mut |node| {
            if let Value::Int(number) = node {
                *number *= 10;
            }
        });
        assert_eq!(
            value,
            Value::from(vec![Value::Int(10), Value::from(vec![Value::Int(20)])])
        );
        // A value that is replaced is walked into.
        let mut value = Value::Null;
        walk_mut(&mut value, &mut |node| {
            if node.is_null() {
                *node = Value::from(vec![Value::Int(1)]);
            } else if let Value::Int(number) = node {
                *number = 7;
            }
        });
        assert_eq!(value, Value::from(vec![Value::Int(7)]));
    }
}
