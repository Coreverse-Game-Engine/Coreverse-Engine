//! The `.coreproject` file: reading and writing the manifest, with versions and migrations (P2).
//!
//! # The file
//!
//! A manifest file is plain, pretty-printed JSON, easy to read and to diff in version control, and readable by
//! tools that know nothing about the engine (the launcher):
//!
//! ```json
//! {
//!   "format_version": 1,
//!   "id": "67e55044-10b1-426f-9247-bb680e5fe0c8",
//!   "name": "My Game",
//!   "description": "",
//!   "engine_version": "0.1.0",
//!   "author": "Ada",
//!   "created_at": "2026-12-12T09:30:00Z"
//! }
//! ```
//!
//! The file is *not* wrapped in the versioned envelope of `serialization`. Its own `format_version` field is the
//! version of the format, and the reader puts the envelope around the data in memory, so the migrations of the
//! `serialization` crate (functions on the data of an older version) work for it.
//!
//! # Compatibility
//!
//! * Files written by `project-generator` (format version 1, without `description`) are format version 1 too; a
//!   missing `description` is empty.
//! * A field this program does not know is ignored and reported ([`ManifestWarning::UnknownField`]).
//! * A file with a `format_version` newer than [`CURRENT_FORMAT_VERSION`] is refused
//!   ([`ProjectError::UnsupportedFormatVersion`]): it cannot be read safely.
//! * A file with an older version is migrated ([`ManifestRead::was_migrated`]). There is no older version yet; to
//!   add one, bump [`CURRENT_FORMAT_VERSION`] and add a step to `migrations()` (it brings version *n* to *n + 1*
//!   and sets `format_version`), and the unit tests show how.
//!
//! Reading is bounded: a file over [`MAX_MANIFEST_BYTES`] is not read, and the JSON reader checks depth, lengths
//! and the number of values before it builds anything.

use camino::Utf8Path;
use fs::FileSystem;
use reflection::{Reflect, TypeRegistry};
use serialization::json::{self, JsonOptions};
use serialization::migrate::{self, Migrations};
use serialization::{Limits, LoadWarning, ReadOptions, Value, WriteOptions, to_value_with};

use crate::error::{ProjectError, ProjectResult};
use crate::manifest::ProjectManifest;

/// The newest format version of the manifest file this program reads and the one it writes.
pub const CURRENT_FORMAT_VERSION: u32 = 1;

/// The biggest manifest file that is read, in bytes. A real manifest is a few hundred bytes.
pub const MAX_MANIFEST_BYTES: u64 = 1 << 20;

/// The name of the field that holds the version of the format.
pub const FORMAT_VERSION_FIELD: &str = "format_version";

/// The stable path of the type of the file in the migrations and the versioned envelope.
const TYPE_PATH: &str = "project_system::ManifestFile";

/// What the JSON reader and writer may build for a manifest: a flat object of a few small fields.
const LIMITS: Limits = Limits::DEFAULT
    .with_max_depth(8)
    .with_max_collection_len(256)
    .with_max_blob_len(64 * 1024)
    .with_max_total_nodes(1024);

/// The shape of the file, field for field. Everything is plain text and numbers; checking that they make a valid
/// project is [`ProjectManifest::from_raw`]'s job.
#[derive(Reflect, Debug, Clone, PartialEq)]
#[reflect(name = "project_system::ManifestFile")]
struct ManifestFile {
    format_version: u32,
    id: String,
    name: String,
    #[reflect(default)]
    description: String,
    engine_version: String,
    #[reflect(default)]
    author: Option<String>,
    #[reflect(default)]
    created_at: String,
}

impl ManifestFile {
    fn from_manifest(manifest: &ProjectManifest, format_version: u32) -> Self {
        Self {
            format_version,
            id: manifest.id().to_string(),
            name: manifest.name().to_owned(),
            description: manifest.description().to_owned(),
            engine_version: manifest.engine_version().to_string(),
            author: manifest.author().map(str::to_owned),
            created_at: manifest.created_at().unwrap_or_default().to_owned(),
        }
    }

    fn into_manifest(self) -> ProjectResult<ProjectManifest> {
        ProjectManifest::from_raw(
            &self.id,
            &self.name,
            &self.description,
            &self.engine_version,
            self.author.as_deref(),
            &self.created_at,
        )
    }
}

/// The migrations of the manifest file. There are none yet, so the current version is 1.
fn migrations() -> Migrations {
    Migrations::new()
}

fn registry() -> TypeRegistry {
    let mut registry = TypeRegistry::new();
    registry
        .register::<ManifestFile>()
        .expect("`ManifestFile` is a plain struct and always registers");
    registry
}

/// Something the reader worked around while it read a manifest. The manifest was still read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ManifestWarning {
    /// The file has a field this program does not know (written by a newer engine, or by hand); it was ignored.
    UnknownField {
        /// The name of the field.
        field: String,
    },
    /// Any other workaround, in words.
    Other(String),
}

impl std::fmt::Display for ManifestWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownField { field } => write!(f, "unknown field `{field}` was ignored"),
            Self::Other(text) => f.write_str(text),
        }
    }
}

impl From<&LoadWarning> for ManifestWarning {
    fn from(warning: &LoadWarning) -> Self {
        match warning {
            LoadWarning::UnknownField { path, field } if path.is_empty() => Self::UnknownField {
                field: field.clone(),
            },
            other => Self::Other(other.to_string()),
        }
    }
}

/// A manifest that was read, with what the reader had to do for it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ManifestRead {
    /// The manifest.
    pub manifest: ProjectManifest,
    /// The format version the file was written at.
    pub stored_version: u32,
    /// The format version this program reads and writes ([`CURRENT_FORMAT_VERSION`]).
    pub current_version: u32,
    /// What the reader worked around.
    pub warnings: Vec<ManifestWarning>,
}

impl ManifestRead {
    /// Whether the file was written at an older format version and its data was migrated. Saving the manifest
    /// again writes the current version.
    pub fn was_migrated(&self) -> bool {
        self.stored_version != self.current_version
    }

    /// Whether nothing had to be worked around: no migration and no warning.
    pub fn is_clean(&self) -> bool {
        !self.was_migrated() && self.warnings.is_empty()
    }
}

/// Writes a manifest as the text of a `.coreproject` file (pretty JSON, a line break at the end).
///
/// # Errors
///
/// [`ProjectError::Write`] if the writer refuses the data (it cannot happen for a valid manifest).
pub fn manifest_to_string(manifest: &ProjectManifest) -> ProjectResult<String> {
    write_with(manifest, &registry(), CURRENT_FORMAT_VERSION, Path::Unknown)
}

/// Reads the text of a `.coreproject` file. `origin` is the path of the file, used in errors only.
///
/// # Errors
///
/// * [`ProjectError::Read`] if the text is not valid JSON, not an object, a field has the wrong type or a
///   required one is missing, or a migration fails.
/// * [`ProjectError::MissingFormatVersion`] and [`ProjectError::UnsupportedFormatVersion`] for the version.
/// * [`ProjectError::InvalidField`] if the data is well formed but is not a valid project (a bad name, a nil
///   id, an engine version that is not `major.minor.patch`, ...).
pub fn manifest_from_str(text: &str, origin: &Utf8Path) -> ProjectResult<ManifestRead> {
    read_with(text, origin, &migrations(), &registry())
}

/// Reads the manifest file at `path` of a file system.
///
/// # Errors
///
/// [`ProjectError::Io`] if the file cannot be read, [`ProjectError::ManifestTooLarge`] and
/// [`ProjectError::ManifestNotUtf8`] for a file that cannot be a manifest, and the errors of
/// [`manifest_from_str`].
pub fn read_manifest(fs: &dyn FileSystem, path: &Utf8Path) -> ProjectResult<ManifestRead> {
    let meta = fs
        .metadata(path)
        .map_err(|err| ProjectError::io("reading", path, err))?;
    if meta.len > MAX_MANIFEST_BYTES {
        return Err(ProjectError::ManifestTooLarge {
            path: path.to_path_buf(),
            len: meta.len,
            max: MAX_MANIFEST_BYTES,
        });
    }
    let bytes = fs
        .read_bytes(path)
        .map_err(|err| ProjectError::io("reading", path, err))?;
    // The file may have grown between `metadata` and the read.
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(ProjectError::ManifestTooLarge {
            path: path.to_path_buf(),
            len: bytes.len() as u64,
            max: MAX_MANIFEST_BYTES,
        });
    }
    let text =
        String::from_utf8(bytes).map_err(|_| ProjectError::ManifestNotUtf8(path.to_path_buf()))?;
    manifest_from_str(&text, path)
}

/// Writes the manifest to `path` of a file system, replacing the file that is there. On the operating system's
/// file system the write is crash-safe (a temporary file that is renamed over the old one, see
/// `fs::OsFileSystem`), so a crash leaves the old manifest or the new one.
///
/// The file is always written at [`CURRENT_FORMAT_VERSION`]. Missing folders on the way are created.
///
/// # Errors
///
/// [`ProjectError::Write`] or [`ProjectError::Io`].
pub fn write_manifest(
    fs: &dyn FileSystem,
    path: &Utf8Path,
    manifest: &ProjectManifest,
) -> ProjectResult<()> {
    let text = write_with(
        manifest,
        &registry(),
        CURRENT_FORMAT_VERSION,
        Path::Known(path),
    )?;
    if let Some(parent) = path.parent().filter(|p| !p.as_str().is_empty()) {
        fs.create_dir_all(parent)
            .map_err(|err| ProjectError::io("creating directory", parent, err))?;
    }
    fs.write_bytes(path, text.as_bytes())
        .map_err(|err| ProjectError::io("writing", path, err))
}

/// Where a write goes, for the error.
enum Path<'a> {
    Known(&'a Utf8Path),
    Unknown,
}

fn write_with(
    manifest: &ProjectManifest,
    registry: &TypeRegistry,
    format_version: u32,
    path: Path<'_>,
) -> ProjectResult<String> {
    let file = ManifestFile::from_manifest(manifest, format_version);
    let options = JsonOptions::default().with_limits(LIMITS);
    let write_options = WriteOptions::default().with_limits(LIMITS);
    let to_error = |source| ProjectError::Write {
        path: match path {
            Path::Known(path) => path.to_path_buf(),
            Path::Unknown => "<memory>".into(),
        },
        source,
    };
    let value = to_value_with(registry, &file, &write_options).map_err(to_error)?;
    let mut text = json::to_string(&value, &options).map_err(to_error)?;
    text.push('\n');
    Ok(text)
}

fn read_with(
    text: &str,
    origin: &Utf8Path,
    migrations: &Migrations,
    registry: &TypeRegistry,
) -> ProjectResult<ManifestRead> {
    let read_error = |source| ProjectError::Read {
        path: origin.to_path_buf(),
        source,
    };
    // A byte order mark is what some Windows editors put in front of UTF-8 text.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let options = JsonOptions::default().with_limits(LIMITS);
    let value = json::from_str(text, &options).map_err(read_error)?;

    let stored = format_version_of(&value)?;
    let current = migrations.current_version(TYPE_PATH);
    if stored > current {
        return Err(ProjectError::UnsupportedFormatVersion {
            found: stored,
            supported: current,
        });
    }

    let enveloped = migrate::tag_versioned(TYPE_PATH, stored, value);
    let read_options = ReadOptions::default().with_limits(LIMITS);
    let versioned = migrate::from_versioned_value_as_with::<ManifestFile>(
        registry,
        migrations,
        &enveloped,
        &read_options,
    )
    .map_err(read_error)?;

    let warnings = versioned.report.warnings.iter().map(Into::into).collect();
    Ok(ManifestRead {
        manifest: versioned.value.into_manifest()?,
        stored_version: versioned.stored_version,
        current_version: versioned.current_version,
        warnings,
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use camino::Utf8PathBuf;
    use ccore::Version;
    use fs::MemoryFileSystem;
    use reflection::Typed;

    const ID: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";

    /// What `project-generator` writes today (serde_json, `to_string_pretty`).
    const GENERATOR_OUTPUT: &str = r#"{
  "format_version": 1,
  "id": "67e55044-10b1-426f-9247-bb680e5fe0c8",
  "name": "Old Game",
  "engine_version": "0.1.0",
  "author": null,
  "created_at": "2026-12-12T09:30:00.123456789Z"
}"#;

    fn origin() -> Utf8PathBuf {
        "mem/Game.coreproject".into()
    }

    fn read(text: &str) -> ProjectResult<ManifestRead> {
        manifest_from_str(text, &origin())
    }

    fn sample() -> ProjectManifest {
        ProjectManifest::new("My Game", Version::new(0, 1, 0))
            .unwrap()
            .with_id(ID.parse().unwrap())
            .with_description("A game.\nWith two lines.")
            .unwrap()
            .with_author("Ada")
            .unwrap()
            .with_created_at("2026-12-12T09:30:00Z")
            .unwrap()
    }

    #[test]
    fn the_registry_has_the_file_type() {
        let registry = registry();
        assert!(registry.get_by_path(TYPE_PATH).is_some());
        assert_eq!(ManifestFile::static_type_info().path(), TYPE_PATH);
    }

    #[test]
    fn the_current_version_matches_the_migrations() {
        assert_eq!(
            migrations().current_version(TYPE_PATH),
            CURRENT_FORMAT_VERSION
        );
    }

    #[test]
    fn reads_what_project_generator_writes() {
        let read = read(GENERATOR_OUTPUT).unwrap();
        assert!(read.is_clean(), "{:?}", read.warnings);
        assert_eq!(read.stored_version, 1);
        let m = read.manifest;
        assert_eq!(m.id().to_string(), ID);
        assert_eq!(m.name(), "Old Game");
        assert_eq!(m.description(), "");
        assert_eq!(m.engine_version(), Version::new(0, 1, 0));
        assert_eq!(m.author(), None);
        assert_eq!(m.created_at(), Some("2026-12-12T09:30:00.123456789Z"));
    }

    #[test]
    fn writes_the_documented_shape() {
        let text = manifest_to_string(&sample()).unwrap();
        let expected = format!(
            "{{\n  \"format_version\": 1,\n  \"id\": \"{ID}\",\n  \"name\": \"My Game\",\n  \"description\": \"A game.\\nWith two lines.\",\n  \"engine_version\": \"0.1.0\",\n  \"author\": \"Ada\",\n  \"created_at\": \"2026-12-12T09:30:00Z\"\n}}\n"
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn writing_is_deterministic() {
        assert_eq!(
            manifest_to_string(&sample()).unwrap(),
            manifest_to_string(&sample()).unwrap()
        );
    }

    #[test]
    fn round_trips() {
        for manifest in [
            sample(),
            ProjectManifest::new("Plain", Version::new(1, 2, 3)).unwrap(),
            ProjectManifest::new("Ünïcode ✓", Version::new(0, 1, 0))
                .unwrap()
                .with_description("quote \" backslash \\ tab \t")
                .unwrap(),
        ] {
            let text = manifest_to_string(&manifest).unwrap();
            let read = read(&text).unwrap();
            assert!(read.is_clean());
            assert_eq!(read.manifest, manifest, "{text}");
        }
    }

    #[test]
    fn accepts_a_byte_order_mark() {
        let text = format!("\u{feff}{GENERATOR_OUTPUT}");
        assert_eq!(read(&text).unwrap().manifest.name(), "Old Game");
    }

    #[test]
    fn an_empty_author_and_created_at_mean_none() {
        let text = GENERATOR_OUTPUT
            .replace("\"author\": null", "\"author\": \"\"")
            .replace("2026-12-12T09:30:00.123456789Z", "");
        let m = read(&text).unwrap().manifest;
        assert_eq!(m.author(), None);
        assert_eq!(m.created_at(), None);
    }

    #[test]
    fn missing_optional_fields_take_their_defaults() {
        let text = format!(
            r#"{{"format_version": 1, "id": "{ID}", "name": "Tiny", "engine_version": "0.1.0"}}"#
        );
        let read = read(&text).unwrap();
        assert!(read.is_clean());
        assert_eq!(read.manifest.description(), "");
        assert_eq!(read.manifest.created_at(), None);
    }

    #[test]
    fn unknown_fields_are_reported_not_fatal() {
        let text = GENERATOR_OUTPUT.replace(
            "\"author\": null,",
            "\"author\": null,\n  \"platforms\": [\"linux\"],",
        );
        let read = read(&text).unwrap();
        assert_eq!(
            read.warnings,
            vec![ManifestWarning::UnknownField {
                field: "platforms".into()
            }]
        );
        assert!(!read.is_clean());
        assert_eq!(
            read.warnings[0].to_string(),
            "unknown field `platforms` was ignored"
        );
    }

    #[test]
    fn required_fields_must_be_there() {
        for field in ["id", "name", "engine_version"] {
            let text = GENERATOR_OUTPUT
                .lines()
                .filter(|line| !line.contains(&format!("\"{field}\"")))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                matches!(read(&text), Err(ProjectError::Read { .. })),
                "{field}"
            );
        }
    }

    #[test]
    fn wrong_types_are_read_errors() {
        let text = GENERATOR_OUTPUT.replace("\"name\": \"Old Game\"", "\"name\": 7");
        assert!(matches!(read(&text), Err(ProjectError::Read { .. })));
    }

    #[test]
    fn well_formed_but_invalid_projects_are_invalid_fields() {
        let cases = [
            ("\"name\": \"Old Game\"", "\"name\": \"a/b\"", "name"),
            ("\"name\": \"Old Game\"", "\"name\": \"\"", "name"),
            (ID, "00000000-0000-0000-0000-000000000000", "id"),
            (ID, "not-a-uuid", "id"),
            (
                "\"engine_version\": \"0.1.0\"",
                "\"engine_version\": \"0.1\"",
                "engine_version",
            ),
            ("2026-12-12T09:30:00.123456789Z", "yesterday", "created_at"),
        ];
        for (from, to, field) in cases {
            let text = GENERATOR_OUTPUT.replace(from, to);
            match read(&text) {
                Err(ProjectError::InvalidField { field: got, .. }) => assert_eq!(got, field),
                other => panic!("{from} -> {to}: {other:?}"),
            }
        }
    }

    #[test]
    fn the_format_version_is_checked_first() {
        let no_field = GENERATOR_OUTPUT.replace("\"format_version\": 1,", "");
        assert!(matches!(
            read(&no_field),
            Err(ProjectError::MissingFormatVersion(_))
        ));
        for bad in ["0", "-1", "\"1\"", "1.5", "null", "4294967296"] {
            let text = GENERATOR_OUTPUT.replace(
                "\"format_version\": 1",
                &format!("\"format_version\": {bad}"),
            );
            assert!(
                matches!(read(&text), Err(ProjectError::MissingFormatVersion(_))),
                "{bad}"
            );
        }
        for not_an_object in ["[]", "1", "\"x\"", "null"] {
            assert!(
                matches!(
                    read(not_an_object),
                    Err(ProjectError::MissingFormatVersion(_))
                ),
                "{not_an_object}"
            );
        }
    }

    #[test]
    fn a_newer_format_is_refused() {
        let text = GENERATOR_OUTPUT.replace("\"format_version\": 1", "\"format_version\": 2");
        match read(&text) {
            Err(ProjectError::UnsupportedFormatVersion { found, supported }) => {
                assert_eq!((found, supported), (2, 1));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn broken_json_is_a_read_error_with_the_path() {
        for text in ["", "{", "{\"format_version\": 1,}", "nonsense", "{} {}"] {
            match read(text) {
                Err(ProjectError::Read { path, .. }) => assert_eq!(path, origin()),
                other => panic!("{text:?}: {other:?}"),
            }
        }
    }

    #[test]
    fn duplicate_keys_are_refused() {
        let text = GENERATOR_OUTPUT.replace(
            "\"name\": \"Old Game\",",
            "\"name\": \"Old Game\",\n  \"name\": \"Other\",",
        );
        assert!(matches!(read(&text), Err(ProjectError::Read { .. })));
    }

    #[test]
    fn hostile_nesting_is_refused_before_it_is_built() {
        let deep = format!("{}{}", "[".repeat(5000), "]".repeat(5000));
        let text = format!("{{\"format_version\": 1, \"x\": {deep}}}");
        assert!(matches!(read(&text), Err(ProjectError::Read { .. })));
    }

    // -- migrations ---------------------------------------------------------------------------------------

    /// Pretends format version 2 renamed `title` to `name`.
    fn migrations_with_a_step() -> Migrations {
        let mut migrations = Migrations::new();
        migrations
            .add(TYPE_PATH, 1, |value| {
                migrate::rename_field(value, "title", "name");
                if let Some(version) = migrate::field_mut(value, FORMAT_VERSION_FIELD) {
                    *version = Value::UInt(2);
                }
                Ok(())
            })
            .unwrap();
        migrations
    }

    #[test]
    fn old_data_is_migrated() {
        let old = GENERATOR_OUTPUT.replace("\"name\"", "\"title\"");
        // Without the migration the old shape does not read.
        assert!(read(&old).is_err());

        let migrations = migrations_with_a_step();
        let read = read_with(&old, &origin(), &migrations, &registry()).unwrap();
        assert!(read.was_migrated());
        assert!(!read.is_clean());
        assert_eq!((read.stored_version, read.current_version), (1, 2));
        assert_eq!(read.manifest.name(), "Old Game");
    }

    #[test]
    fn data_at_the_current_version_is_not_migrated() {
        let migrations = migrations_with_a_step();
        let current = GENERATOR_OUTPUT.replace("\"format_version\": 1", "\"format_version\": 2");
        let read = read_with(&current, &origin(), &migrations, &registry()).unwrap();
        assert!(!read.was_migrated());
        assert_eq!(read.stored_version, 2);
    }

    #[test]
    fn a_failing_migration_is_a_read_error() {
        let mut migrations = Migrations::new();
        migrations
            .add(TYPE_PATH, 1, |_| {
                Err(serialization::DeserializeError::other("cannot be migrated"))
            })
            .unwrap();
        let err = read_with(GENERATOR_OUTPUT, &origin(), &migrations, &registry()).unwrap_err();
        match err {
            ProjectError::Read { source, .. } => {
                assert!(
                    source.to_string().contains("cannot be migrated"),
                    "{source}"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn writing_uses_the_version_it_is_given() {
        let text = write_with(&sample(), &registry(), 2, Path::Unknown).unwrap();
        assert!(text.contains("\"format_version\": 2"));
    }

    // -- the file system ----------------------------------------------------------------------------------

    #[test]
    fn write_then_read_through_a_file_system() {
        let fs = MemoryFileSystem::new();
        let path = Utf8PathBuf::from("projects/My Game/My Game.coreproject");
        write_manifest(&fs, &path, &sample()).unwrap();
        assert!(fs.exists(&path));
        let read = read_manifest(&fs, &path).unwrap();
        assert!(read.is_clean());
        assert_eq!(read.manifest, sample());
    }

    #[test]
    fn writing_replaces_the_old_file() {
        let fs = MemoryFileSystem::new();
        let path = Utf8PathBuf::from("p/Game.coreproject");
        write_manifest(&fs, &path, &sample()).unwrap();
        let renamed = sample().with_description("changed").unwrap();
        write_manifest(&fs, &path, &renamed).unwrap();
        assert_eq!(
            read_manifest(&fs, &path).unwrap().manifest.description(),
            "changed"
        );
    }

    #[test]
    fn reading_a_missing_file_is_an_io_error() {
        let fs = MemoryFileSystem::new();
        match read_manifest(&fs, Utf8Path::new("nope.coreproject")) {
            Err(ProjectError::Io { source, .. }) => {
                assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_huge_file_is_not_read() {
        let fs = MemoryFileSystem::new();
        let path = Utf8PathBuf::from("big.coreproject");
        fs.seed(path.clone(), vec![b' '; MAX_MANIFEST_BYTES as usize + 1]);
        assert!(matches!(
            read_manifest(&fs, &path),
            Err(ProjectError::ManifestTooLarge { .. })
        ));
    }

    #[test]
    fn a_binary_file_is_not_a_manifest() {
        let fs = MemoryFileSystem::new();
        let path = Utf8PathBuf::from("bin.coreproject");
        fs.seed(path.clone(), vec![0xff, 0xfe, 0x00, 0x01]);
        assert!(matches!(
            read_manifest(&fs, &path),
            Err(ProjectError::ManifestNotUtf8(_))
        ));
    }
}
