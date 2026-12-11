//! Saving and loading through the virtual file system (the `vfs` feature).
//!
//! [`Store`] puts the pieces of the crate together for files: it writes a reflected value as a document of the JSON or
//! the binary format ([`Format`]) to a [`VfsPath`], and reads it back, finding out by itself which format the file is
//! in. It can save plain data, data with the name of its type ([tagged](crate::envelope)) or data with the name and the
//! version of its type ([versioned](crate::migrate)), and loading the versioned kind migrates what is old.
//!
//! ```ignore
//! let store = Store::new(&registry).with_migrations(migrations);
//! let path = VfsPath::new(Root::Config, "hero.json")?;
//!
//! store.save_versioned(&path, &hero, Format::Json)?;
//! let loaded = store.load_versioned::<Hero>(&path)?;
//! ```
//!
//! # Replacing a file safely
//!
//! A save is one call of [`vfs::file_manager::write_bytes`]. On the operating system's file system that call is
//! crash-safe: the bytes go to a temporary file in the same directory, are flushed to disk and are renamed over the
//! target, so after a crash or a full disk the file is either the old one or the new one, never half of each. The
//! whole file is built in memory before the first byte is written, so a value that cannot be written (an error from the
//! writer, a limit) leaves the old file alone.
//!
//! The VFS is global (see [`vfs::VfsContext`]): initialize it before the first save or load.

use std::error::Error;
use std::fmt;

use ccore::CoreError;
use reflection::{Reflect, TypeRegistry, Typed};
use vfs::{VfsError, VfsPath, file_manager};

use crate::binary::{self, BinaryOptions, MAGIC};
use crate::error::{DeserializeError, SerializeError};
use crate::json::{self, JsonOptions};
use crate::limits::Limits;
use crate::migrate::{
    Migrations, Versioned, from_versioned_value_as_with, to_versioned_value_with,
};
use crate::read::{Loaded, ReadOptions, from_tagged_value_with, from_value_with};
use crate::value::Value;
use crate::write::{WriteOptions, to_tagged_value_with, to_value_with};

/// The format of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    /// The [JSON](crate::json) text format.
    Json,
    /// The [binary](crate::binary) format.
    Binary,
}

impl Format {
    /// The format of a file, from its first bytes: the binary format starts with its magic ([`MAGIC`]), a JSON
    /// document with `{` (after an optional BOM and white space). `None` if it is neither.
    pub fn detect(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(&MAGIC) {
            return Some(Self::Binary);
        }
        let text = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        let first = text
            .iter()
            .copied()
            .find(|byte| !matches!(*byte, b' ' | b'\t' | b'\n' | b'\r'));
        match first {
            Some(b'{') => Some(Self::Json),
            _ => None,
        }
    }

    /// The format for the extension of a file name (without the dot, in any case): `json` and `cvbf`.
    pub fn from_extension(extension: &str) -> Option<Self> {
        if extension.eq_ignore_ascii_case("json") {
            Some(Self::Json)
        } else if extension.eq_ignore_ascii_case("cvbf") {
            Some(Self::Binary)
        } else {
            None
        }
    }

    /// The usual extension of a file of this format, without the dot.
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Binary => "cvbf",
        }
    }
}

/// The options of a [`Store`]: those of the JSON format and those of the binary format (the limits and `strict` of
/// each are used for the files in that format).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoreOptions {
    /// The options for files in the JSON format.
    pub json: JsonOptions,
    /// The options for files in the binary format.
    pub binary: BinaryOptions,
}

impl StoreOptions {
    /// The same options with other [`json`](StoreOptions::json) options.
    #[must_use]
    pub const fn with_json(mut self, json: JsonOptions) -> Self {
        self.json = json;
        self
    }

    /// The same options with other [`binary`](StoreOptions::binary) options.
    #[must_use]
    pub const fn with_binary(mut self, binary: BinaryOptions) -> Self {
        self.binary = binary;
        self
    }
}

/// Why a file could not be saved or loaded.
#[derive(Debug)]
#[non_exhaustive]
pub enum StoreError {
    /// The file system refused: the file is missing, the root is read-only, the disk failed, ...
    Vfs(VfsError),
    /// The value could not be written.
    Serialize(SerializeError),
    /// The data could not be read.
    Deserialize(DeserializeError),
    /// The file is neither a JSON document nor a binary file of this crate.
    UnknownFormat,
}

impl StoreError {
    /// Whether the file does not exist.
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::Vfs(err) if err.is_not_found())
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vfs(err) => write!(f, "file error: {err}"),
            Self::Serialize(err) => write!(f, "{err}"),
            Self::Deserialize(err) => write!(f, "{err}"),
            Self::UnknownFormat => f.write_str(
                "the file is neither a JSON document nor a binary file of the serialization crate",
            ),
        }
    }
}

impl Error for StoreError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Vfs(err) => Some(err),
            Self::Serialize(err) => Some(err),
            Self::Deserialize(err) => Some(err),
            Self::UnknownFormat => None,
        }
    }
}

impl From<VfsError> for StoreError {
    fn from(err: VfsError) -> Self {
        Self::Vfs(err)
    }
}

impl From<SerializeError> for StoreError {
    fn from(err: SerializeError) -> Self {
        Self::Serialize(err)
    }
}

impl From<DeserializeError> for StoreError {
    fn from(err: DeserializeError) -> Self {
        Self::Deserialize(err)
    }
}

impl From<StoreError> for CoreError {
    fn from(err: StoreError) -> Self {
        match err {
            StoreError::Vfs(inner) if inner.is_not_found() => {
                CoreError::NotFound(inner.to_string())
            }
            StoreError::Vfs(inner) => CoreError::Io(inner.to_string()),
            StoreError::Serialize(inner) => CoreError::from(inner),
            StoreError::Deserialize(inner) => CoreError::from(inner),
            StoreError::UnknownFormat => {
                CoreError::InvalidArgument(StoreError::UnknownFormat.to_string())
            }
        }
    }
}

/// Saves and loads reflected values as files of the virtual file system.
///
/// A `Store` holds what saving and loading need: the type registry, the migrations (none by default) and the options.
/// It is cheap to make and to clone.
#[derive(Clone)]
pub struct Store<'a> {
    registry: &'a TypeRegistry,
    migrations: Migrations,
    options: StoreOptions,
}

impl<'a> Store<'a> {
    /// A store with no migrations and the default options.
    pub fn new(registry: &'a TypeRegistry) -> Self {
        Self {
            registry,
            migrations: Migrations::new(),
            options: StoreOptions::default(),
        }
    }

    /// The same store with the migrations of the program (used by the versioned functions).
    #[must_use]
    pub fn with_migrations(mut self, migrations: Migrations) -> Self {
        self.migrations = migrations;
        self
    }

    /// The same store with other options.
    #[must_use]
    pub fn with_options(mut self, options: StoreOptions) -> Self {
        self.options = options;
        self
    }

    /// The type registry.
    pub fn registry(&self) -> &'a TypeRegistry {
        self.registry
    }

    /// The migrations.
    pub fn migrations(&self) -> &Migrations {
        &self.migrations
    }

    /// The options.
    pub fn options(&self) -> &StoreOptions {
        &self.options
    }

    /// Whether the file exists.
    ///
    /// # Errors
    ///
    /// [`StoreError::Vfs`] if the file system cannot say.
    pub fn exists(&self, path: &VfsPath) -> Result<bool, StoreError> {
        Ok(file_manager::exists(path)?)
    }

    // -- Values ------------------------------------------------------------------------------------------

    /// Saves a [`Value`] as the data of a document in `format`.
    ///
    /// # Errors
    ///
    /// [`StoreError::Serialize`] if the value cannot be written (the old file is left alone),
    /// [`StoreError::Vfs`] if the file cannot be written.
    pub fn save_value(
        &self,
        path: &VfsPath,
        value: &Value,
        format: Format,
    ) -> Result<(), StoreError> {
        let bytes = self.encode(value, format)?;
        file_manager::write_bytes(path, &bytes)?;
        Ok(())
    }

    /// Loads the data of a document; the format of the file is detected.
    ///
    /// # Errors
    ///
    /// [`StoreError::Vfs`] (see [`StoreError::is_not_found`]), [`StoreError::UnknownFormat`] or
    /// [`StoreError::Deserialize`].
    pub fn load_value(&self, path: &VfsPath) -> Result<Value, StoreError> {
        Ok(self.read_file(path)?.0)
    }

    // -- Reflected values --------------------------------------------------------------------------------

    /// Saves a reflected value as a document in `format` ([`to_value_with`]).
    ///
    /// # Errors
    ///
    /// See [`Store::save_value`]; also the errors of [`to_value_with`].
    pub fn save(
        &self,
        path: &VfsPath,
        value: &dyn Reflect,
        format: Format,
    ) -> Result<(), StoreError> {
        let data = to_value_with(self.registry, value, &self.write_options(format))?;
        self.save_value(path, &data, format)
    }

    /// Loads a value of type `T` saved with [`Store::save`] ([`from_value_with`]).
    ///
    /// # Errors
    ///
    /// See [`Store::load_value`]; also the errors of [`from_value_with`].
    pub fn load<T: Typed>(&self, path: &VfsPath) -> Result<Loaded<T>, StoreError> {
        let (data, options) = self.read_file(path)?;
        Ok(from_value_with::<T>(self.registry, &data, &options)?)
    }

    /// Saves a reflected value together with the path of its type, for files that can hold values of different types
    /// ([`to_tagged_value_with`]).
    ///
    /// # Errors
    ///
    /// See [`Store::save_value`]; also the errors of [`to_tagged_value_with`].
    pub fn save_tagged(
        &self,
        path: &VfsPath,
        value: &dyn Reflect,
        format: Format,
    ) -> Result<(), StoreError> {
        let data = to_tagged_value_with(self.registry, value, &self.write_options(format))?;
        self.save_value(path, &data, format)
    }

    /// Loads a value saved with [`Store::save_tagged`]; its type is found in the registry
    /// ([`from_tagged_value_with`]).
    ///
    /// # Errors
    ///
    /// See [`Store::load_value`]; also the errors of [`from_tagged_value_with`].
    pub fn load_tagged(&self, path: &VfsPath) -> Result<Loaded<Box<dyn Reflect>>, StoreError> {
        let (data, options) = self.read_file(path)?;
        Ok(from_tagged_value_with(self.registry, &data, &options)?)
    }

    /// Saves a reflected value together with the path and the current version of its type
    /// ([`to_versioned_value_with`]).
    ///
    /// # Errors
    ///
    /// See [`Store::save_value`]; also the errors of [`to_versioned_value_with`].
    pub fn save_versioned(
        &self,
        path: &VfsPath,
        value: &dyn Reflect,
        format: Format,
    ) -> Result<(), StoreError> {
        let data = to_versioned_value_with(
            self.registry,
            &self.migrations,
            value,
            &self.write_options(format),
        )?;
        self.save_value(path, &data, format)
    }

    /// Loads a value of type `T` saved with [`Store::save_versioned`], migrating what was saved by an older version
    /// of the type ([`from_versioned_value_as_with`]). The migrated data is not written back; save it again if the
    /// file should be brought up to date.
    ///
    /// # Errors
    ///
    /// See [`Store::load_value`]; also the errors of [`from_versioned_value_as_with`].
    pub fn load_versioned<T: Typed>(&self, path: &VfsPath) -> Result<Versioned<T>, StoreError> {
        let (data, options) = self.read_file(path)?;
        Ok(from_versioned_value_as_with::<T>(
            self.registry,
            &self.migrations,
            &data,
            &options,
        )?)
    }

    // -- Inside ------------------------------------------------------------------------------------------

    fn limits(&self, format: Format) -> Limits {
        match format {
            Format::Json => self.options.json.limits,
            Format::Binary => self.options.binary.limits,
        }
    }

    fn write_options(&self, format: Format) -> WriteOptions {
        WriteOptions::default().with_limits(self.limits(format))
    }

    /// The whole file, in memory.
    fn encode(&self, data: &Value, format: Format) -> Result<Vec<u8>, SerializeError> {
        match format {
            Format::Json => {
                json::to_document_string(data, &self.options.json).map(String::into_bytes)
            }
            Format::Binary => binary::to_bytes(data, &self.options.binary),
        }
    }

    /// Reads a file, finds its format and gives the data of the document and the options to read it with.
    fn read_file(&self, path: &VfsPath) -> Result<(Value, ReadOptions), StoreError> {
        let bytes = file_manager::read_bytes(path)?;
        match Format::detect(&bytes) {
            Some(Format::Binary) => {
                let data = binary::from_bytes(&bytes, &self.options.binary)?;
                let options = ReadOptions::default()
                    .with_limits(self.options.binary.limits)
                    .with_strict(self.options.binary.strict);
                Ok((data, options))
            }
            Some(Format::Json) => {
                let text = std::str::from_utf8(&bytes).map_err(|err| {
                    DeserializeError::other(format!(
                        "invalid JSON: the file is not UTF-8 (valid up to byte {})",
                        err.valid_up_to()
                    ))
                })?;
                let document = json::from_document_str(text, &self.options.json)?;
                let options = ReadOptions::default()
                    .with_limits(self.options.json.limits)
                    .with_strict(self.options.json.strict);
                Ok((document.data, options))
            }
            None => Err(StoreError::UnknownFormat),
        }
    }
}

impl fmt::Debug for Store<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store")
            .field("migrations", &self.migrations)
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_detected_from_the_first_bytes() {
        assert_eq!(Format::detect(b"CVBF\x01\x00"), Some(Format::Binary));
        assert_eq!(Format::detect(b"{\"format\":1}"), Some(Format::Json));
        assert_eq!(Format::detect(b"  \n\t{"), Some(Format::Json));
        assert_eq!(Format::detect(b"\xEF\xBB\xBF{\"a\":1}"), Some(Format::Json));
        assert_eq!(Format::detect(b"[1]"), None);
        assert_eq!(Format::detect(b""), None);
        assert_eq!(Format::detect(b"   "), None);
        assert_eq!(Format::detect(b"CVB"), None);
        assert_eq!(Format::detect(b"hello"), None);
    }

    #[test]
    fn extensions_name_the_formats() {
        assert_eq!(Format::from_extension("json"), Some(Format::Json));
        assert_eq!(Format::from_extension("JSON"), Some(Format::Json));
        assert_eq!(Format::from_extension("cvbf"), Some(Format::Binary));
        assert_eq!(Format::from_extension("txt"), None);
        assert_eq!(Format::Json.extension(), "json");
        assert_eq!(Format::Binary.extension(), "cvbf");
    }

    #[test]
    fn store_errors_read_well_and_convert() {
        let unknown = StoreError::UnknownFormat;
        assert!(unknown.to_string().contains("neither a JSON document"));
        assert!(!unknown.is_not_found());
        assert!(matches!(
            CoreError::from(StoreError::UnknownFormat),
            CoreError::InvalidArgument(_)
        ));

        let error = StoreError::from(DeserializeError::missing_field("hp"));
        assert!(error.to_string().contains("hp"));
        assert!(error.source().is_some());
        assert!(matches!(
            CoreError::from(error),
            CoreError::InvalidArgument(_)
        ));

        let error = StoreError::from(SerializeError::other("boom"));
        assert_eq!(error.to_string(), "boom");
        assert!(matches!(CoreError::from(error), CoreError::Other(_)));
    }

    #[test]
    fn options_are_chainable() {
        let options = StoreOptions::default()
            .with_json(JsonOptions::compact())
            .with_binary(BinaryOptions::default().with_strict(true));
        assert!(!options.json.pretty);
        assert!(options.binary.strict);
        assert_eq!(StoreOptions::default().json, JsonOptions::default());
    }
}
