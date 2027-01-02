//! The project manifest: who a project is (P1).
//!
//! [`ProjectManifest`] is the *validated* model. It cannot hold a value a project cannot have (an empty name, a
//! name that is not a legal file name, a nil id, an engine version that is not `major.minor.patch`), so code that
//! holds one never has to check again. The text of the `.coreproject` file and its versions are in
//! [`file`](crate::file); this module knows nothing about files.

use std::fmt;
use std::str::FromStr;

use ccore::Version;
use object_system::ObjectModel;
use uuid::Uuid;

use crate::error::{ProjectError, ProjectResult};

/// The extension of the manifest file, without the dot: `MyGame.coreproject`.
pub const MANIFEST_EXTENSION: &str = "coreproject";

/// The longest project name, in characters. The name is also a folder name and the stem of the manifest file.
pub const MAX_NAME_LEN: usize = 128;
/// The longest author, in characters.
pub const MAX_AUTHOR_LEN: usize = 256;
/// The longest description, in characters.
pub const MAX_DESCRIPTION_LEN: usize = 4096;

/// Characters no file name may hold on some platform the engine runs on.
const FORBIDDEN_NAME_CHARS: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

/// Names Windows reserves for devices, with or without an extension.
const RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// The identity of a project: a UUID that stays the same when the project is renamed or moved.
///
/// It is written as lowercase hyphenated text (`67e55044-10b1-426f-9247-bb680e5fe0c8`). The nil UUID is not an id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProjectId(Uuid);

impl ProjectId {
    /// A new random id.
    pub fn new_v4() -> Self {
        Self(Uuid::new_v4())
    }

    /// The id of a UUID.
    ///
    /// # Errors
    ///
    /// [`ProjectError::InvalidField`] for the nil UUID.
    pub fn from_uuid(uuid: Uuid) -> ProjectResult<Self> {
        if uuid.is_nil() {
            return Err(ProjectError::field(
                "id",
                "the nil UUID is not a project id",
            ));
        }
        Ok(Self(uuid))
    }

    /// Reads the text of a UUID (hyphenated, without hyphens, braced or a URN).
    ///
    /// # Errors
    ///
    /// [`ProjectError::InvalidField`] if `text` is not a UUID, or is the nil UUID.
    pub fn parse(text: &str) -> ProjectResult<Self> {
        let uuid = Uuid::parse_str(text.trim())
            .map_err(|err| ProjectError::field("id", format!("`{text}` is not a UUID ({err})")))?;
        Self::from_uuid(uuid)
    }

    /// The UUID.
    pub const fn as_uuid(&self) -> Uuid {
        self.0
    }
}

impl fmt::Display for ProjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.hyphenated())
    }
}

impl FromStr for ProjectId {
    type Err = ProjectError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

/// Checks a project name.
///
/// A name is also the name of the project folder and the stem of `<name>.coreproject`, so it has to be a legal
/// file name on Windows, Linux and macOS: not empty, at most [`MAX_NAME_LEN`] characters, no leading or trailing
/// whitespace, no control characters, none of `/ \ : * ? " < > |`, not starting or ending with a dot and not a
/// name Windows reserves for a device (`CON`, `NUL`, `COM1`, ... even with an extension).
///
/// # Errors
///
/// [`ProjectError::InvalidField`] with the reason.
pub fn validate_name(name: &str) -> ProjectResult<()> {
    check_file_name("name", name)
}

/// [`validate_name`] for any field whose value becomes a file name; `field` is the name of the field in errors.
pub(crate) fn check_file_name(field: &'static str, name: &str) -> ProjectResult<()> {
    let bad = |reason: String| Err(ProjectError::field(field, reason));
    if name.is_empty() {
        return bad("the value is empty".into());
    }
    if name != name.trim() {
        return bad(format!("`{name}` starts or ends with whitespace"));
    }
    let chars = name.chars().count();
    if chars > MAX_NAME_LEN {
        return bad(format!(
            "it has {chars} characters, the limit is {MAX_NAME_LEN}"
        ));
    }
    if let Some(c) = name
        .chars()
        .find(|c| c.is_control() || FORBIDDEN_NAME_CHARS.contains(c))
    {
        return bad(format!(
            "`{name}` contains {}, which is not allowed in a file name",
            describe_char(c)
        ));
    }
    if name.starts_with('.') || name.ends_with('.') {
        return bad(format!("`{name}` starts or ends with a dot"));
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    if RESERVED_NAMES.iter().any(|r| stem.eq_ignore_ascii_case(r)) {
        return bad(format!("`{name}` is a reserved name on Windows"));
    }
    Ok(())
}

fn describe_char(c: char) -> String {
    if c.is_control() {
        format!("the control character U+{:04X}", u32::from(c))
    } else {
        format!("`{c}`")
    }
}

fn validate_description(description: &str) -> ProjectResult<()> {
    let chars = description.chars().count();
    if chars > MAX_DESCRIPTION_LEN {
        return Err(ProjectError::field(
            "description",
            format!("the description has {chars} characters, the limit is {MAX_DESCRIPTION_LEN}"),
        ));
    }
    if let Some(c) = description
        .chars()
        .find(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(ProjectError::field(
            "description",
            format!("it contains {}", describe_char(c)),
        ));
    }
    Ok(())
}

/// Trims an author; `Ok(None)` for an author that is only whitespace.
fn normalize_author(author: &str) -> ProjectResult<Option<String>> {
    let author = author.trim();
    if author.is_empty() {
        return Ok(None);
    }
    let chars = author.chars().count();
    if chars > MAX_AUTHOR_LEN {
        return Err(ProjectError::field(
            "author",
            format!("the author has {chars} characters, the limit is {MAX_AUTHOR_LEN}"),
        ));
    }
    if let Some(c) = author.chars().find(|c| c.is_control()) {
        return Err(ProjectError::field(
            "author",
            format!("it contains {}", describe_char(c)),
        ));
    }
    Ok(Some(author.to_owned()))
}

/// Whether `text` has the shape of an RFC 3339 timestamp: `2026-12-12T09:30:00Z`, with optional fraction and a
/// `Z` or `+hh:mm` / `-hh:mm` offset. The ranges of the numbers are checked, the calendar is not (no leap years).
fn is_rfc3339(text: &str) -> bool {
    let b = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| -> Option<u32> {
        let part = b.get(range)?;
        if part.iter().all(u8::is_ascii_digit) {
            part.iter()
                .try_fold(0u32, |n, d| Some(n * 10 + u32::from(d - b'0')))
        } else {
            None
        }
    };
    let sep = |i: usize, c: u8| b.get(i) == Some(&c);
    let (Some(_year), Some(month), Some(day), Some(hour), Some(minute), Some(second)) = (
        digits(0..4),
        digits(5..7),
        digits(8..10),
        digits(11..13),
        digits(14..16),
        digits(17..19),
    ) else {
        return false;
    };
    if !(sep(4, b'-') && sep(7, b'-') && sep(10, b'T') && sep(13, b':') && sep(16, b':')) {
        return false;
    }
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return false;
    }
    let mut i = 19;
    if sep(i, b'.') {
        i += 1;
        let start = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    match b.get(i) {
        Some(b'Z') => i + 1 == b.len(),
        Some(b'+' | b'-') => {
            let (Some(oh), Some(om)) = (digits(i + 1..i + 3), digits(i + 4..i + 6)) else {
                return false;
            };
            sep(i + 3, b':') && oh <= 23 && om <= 59 && i + 6 == b.len()
        }
        _ => false,
    }
}

pub(crate) fn normalize_created_at(text: &str) -> ProjectResult<Option<String>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if !is_rfc3339(text) {
        return Err(ProjectError::field(
            "created_at",
            format!("`{text}` is not an RFC 3339 timestamp such as 2026-12-12T09:30:00Z"),
        ));
    }
    Ok(Some(text.to_owned()))
}

/// The version of the engine this crate belongs to (the version of the workspace).
pub fn engine_version() -> Version {
    let part = |text: &str| text.parse::<u32>().unwrap_or(0);
    Version::new(
        part(env!("CARGO_PKG_VERSION_MAJOR")),
        part(env!("CARGO_PKG_VERSION_MINOR")),
        part(env!("CARGO_PKG_VERSION_PATCH")),
    )
}

/// Parses the engine version of a manifest (`major.minor.patch`, numbers only).
pub fn parse_engine_version(text: &str) -> ProjectResult<Version> {
    let text = text.trim();
    if text.split('.').count() != 3 {
        return Err(ProjectError::field(
            "engine_version",
            format!("`{text}` is not of the form major.minor.patch"),
        ));
    }
    text.parse::<Version>()
        .map_err(|err| ProjectError::field("engine_version", err.to_string()))
}

/// The object model named in a manifest; empty (the field is missing) means ECS.
fn parse_object_model(text: &str) -> ProjectResult<ObjectModel> {
    if text.is_empty() {
        return Ok(ObjectModel::Ecs);
    }
    text.parse::<ObjectModel>()
        .map_err(|err| ProjectError::field("object_model", err.to_string()))
}

/// What a project is: its identity, name and the engine version it was made for.
///
/// The fields are private so that a manifest is always valid; build one with [`ProjectManifest::new`] and the
/// `with_*` methods, or read one from a file ([`crate::file`]).
///
/// ```
/// use ccore::Version;
/// use project_system::ProjectManifest;
///
/// let manifest = ProjectManifest::new("My Game", Version::new(0, 1, 0))
///     .unwrap()
///     .with_author("Ada")
///     .unwrap();
/// assert_eq!(manifest.name(), "My Game");
/// assert_eq!(manifest.file_name(), "My Game.coreproject");
/// assert!(ProjectManifest::new("a/b", Version::new(0, 1, 0)).is_err());
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectManifest {
    id: ProjectId,
    name: String,
    description: String,
    engine_version: Version,
    author: Option<String>,
    created_at: Option<String>,
    object_model: ObjectModel,
}

impl ProjectManifest {
    /// A manifest with a new random id, no description, no author, no creation time and the ECS object model.
    ///
    /// # Errors
    ///
    /// [`ProjectError::InvalidField`] if the name is not a legal project name ([`validate_name`]).
    pub fn new(name: impl Into<String>, engine_version: Version) -> ProjectResult<Self> {
        let name = name.into();
        validate_name(&name)?;
        Ok(Self {
            id: ProjectId::new_v4(),
            name,
            description: String::new(),
            engine_version,
            author: None,
            created_at: None,
            object_model: ObjectModel::Ecs,
        })
    }

    /// Builds a manifest from the raw texts of a file, checking every field.
    pub(crate) fn from_raw(
        id: &str,
        name: &str,
        description: &str,
        engine_version: &str,
        author: Option<&str>,
        created_at: &str,
        object_model: &str,
    ) -> ProjectResult<Self> {
        validate_name(name)?;
        validate_description(description)?;
        Ok(Self {
            id: ProjectId::parse(id)?,
            name: name.to_owned(),
            description: description.to_owned(),
            engine_version: parse_engine_version(engine_version)?,
            author: match author {
                Some(author) => normalize_author(author)?,
                None => None,
            },
            created_at: normalize_created_at(created_at)?,
            object_model: parse_object_model(object_model)?,
        })
    }

    /// The same manifest with another id.
    #[must_use]
    pub fn with_id(mut self, id: ProjectId) -> Self {
        self.id = id;
        self
    }

    /// The same manifest with another name.
    ///
    /// # Errors
    ///
    /// [`ProjectError::InvalidField`] if the name is not a legal project name ([`validate_name`]).
    pub fn with_name(mut self, name: impl Into<String>) -> ProjectResult<Self> {
        let name = name.into();
        validate_name(&name)?;
        self.name = name;
        Ok(self)
    }

    /// The same manifest with a description (at most [`MAX_DESCRIPTION_LEN`] characters, no control characters
    /// except line breaks and tabs).
    ///
    /// # Errors
    ///
    /// [`ProjectError::InvalidField`] with the reason.
    pub fn with_description(mut self, description: impl Into<String>) -> ProjectResult<Self> {
        let description = description.into();
        validate_description(&description)?;
        self.description = description;
        Ok(self)
    }

    /// The same manifest with another engine version.
    #[must_use]
    pub fn with_engine_version(mut self, engine_version: Version) -> Self {
        self.engine_version = engine_version;
        self
    }

    /// The same manifest with an author (trimmed; at most [`MAX_AUTHOR_LEN`] characters, no control characters).
    /// An author that is only whitespace means no author.
    ///
    /// # Errors
    ///
    /// [`ProjectError::InvalidField`] with the reason.
    pub fn with_author(mut self, author: impl AsRef<str>) -> ProjectResult<Self> {
        self.author = normalize_author(author.as_ref())?;
        Ok(self)
    }

    /// The same manifest with the time it was created, as an RFC 3339 timestamp (`2026-12-12T09:30:00Z`).
    ///
    /// # Errors
    ///
    /// [`ProjectError::InvalidField`] if `created_at` is not an RFC 3339 timestamp.
    pub fn with_created_at(mut self, created_at: impl AsRef<str>) -> ProjectResult<Self> {
        self.created_at = normalize_created_at(created_at.as_ref())?;
        Ok(self)
    }

    /// The same manifest with another object model.
    ///
    /// The model is chosen when a project is created. Changing it afterwards converts nothing: the code of the
    /// project was written for one model.
    #[must_use]
    pub fn with_object_model(mut self, object_model: ObjectModel) -> Self {
        self.object_model = object_model;
        self
    }

    /// The object model of the project; [`ObjectModel::Ecs`] if the manifest file does not say.
    pub const fn object_model(&self) -> ObjectModel {
        self.object_model
    }

    /// The id, which stays the same when the project is renamed or moved.
    pub const fn id(&self) -> ProjectId {
        self.id
    }

    /// The name of the project; also the stem of the manifest file.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The description, empty if there is none.
    pub fn description(&self) -> &str {
        &self.description
    }

    /// The engine version the project was made (or last upgraded) for.
    pub const fn engine_version(&self) -> Version {
        self.engine_version
    }

    /// The author, if the manifest names one.
    pub fn author(&self) -> Option<&str> {
        self.author.as_deref()
    }

    /// The creation time as an RFC 3339 timestamp, if the manifest has one.
    pub fn created_at(&self) -> Option<&str> {
        self.created_at.as_deref()
    }

    /// The name of the manifest file of this project: `<name>.coreproject`.
    pub fn file_name(&self) -> String {
        format!("{}.{MANIFEST_EXTENSION}", self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: Version = Version::new(0, 1, 0);

    #[test]
    fn accepts_ordinary_names() {
        for name in ["Game", "My Game", "game-2", "Ünïcode", "a.b", "Spaß 3D"] {
            validate_name(name).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    #[test]
    fn rejects_names_that_are_not_file_names() {
        let long = "x".repeat(MAX_NAME_LEN + 1);
        for name in [
            "",
            " ",
            " Game",
            "Game ",
            "a/b",
            "a\\b",
            "a:b",
            "a*b",
            "a?b",
            "a\"b",
            "a<b",
            "a>b",
            "a|b",
            ".hidden",
            "dot.",
            "tab\there",
            "nul\0",
            "CON",
            "con",
            "Nul.txt",
            "COM1",
            "lpt9.x",
            &long,
        ] {
            assert!(validate_name(name).is_err(), "{name:?} should be rejected");
        }
        // The longest name is fine.
        validate_name(&"x".repeat(MAX_NAME_LEN)).unwrap();
        // `CONSOLE` only starts like a reserved name.
        validate_name("CONSOLE").unwrap();
    }

    #[test]
    fn id_parses_every_uuid_form_and_prints_hyphenated() {
        let text = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let id = ProjectId::parse(text).unwrap();
        assert_eq!(id.to_string(), text);
        assert_eq!(ProjectId::parse(&text.to_uppercase()).unwrap(), id);
        assert_eq!(
            ProjectId::parse("67e5504410b1426f9247bb680e5fe0c8").unwrap(),
            id
        );
        assert_eq!(text.parse::<ProjectId>().unwrap(), id);
    }

    #[test]
    fn id_rejects_nil_and_garbage() {
        assert!(ProjectId::parse("00000000-0000-0000-0000-000000000000").is_err());
        assert!(ProjectId::parse("").is_err());
        assert!(ProjectId::parse("not a uuid").is_err());
        assert!(ProjectId::from_uuid(Uuid::nil()).is_err());
    }

    #[test]
    fn new_ids_differ() {
        assert_ne!(ProjectId::new_v4(), ProjectId::new_v4());
    }

    #[test]
    fn rfc3339_accepts_and_rejects() {
        for ok in [
            "2026-12-12T09:30:00Z",
            "2026-12-12T09:30:00.123456789Z",
            "2026-12-12T09:30:00+03:00",
            "2026-12-12T09:30:00-05:30",
            "2026-12-31T23:59:60Z",
        ] {
            assert!(is_rfc3339(ok), "{ok}");
        }
        for bad in [
            "",
            "2026-12-12",
            "2026-12-12 09:30:00Z",
            "2026-12-12T09:30:00",
            "2026-13-12T09:30:00Z",
            "2026-12-32T09:30:00Z",
            "2026-12-12T24:30:00Z",
            "2026-12-12T09:60:00Z",
            "2026-12-12T09:30:00.Z",
            "2026-12-12T09:30:00+0300",
            "2026-12-12T09:30:00Zjunk",
            "20x6-12-12T09:30:00Z",
            "2026-12-12T09:30:00+24:00",
        ] {
            assert!(!is_rfc3339(bad), "{bad}");
        }
    }

    #[test]
    fn engine_version_is_parsed_strictly() {
        assert_eq!(
            parse_engine_version("1.4.2").unwrap(),
            Version::new(1, 4, 2)
        );
        assert_eq!(parse_engine_version(" 0.1.0 ").unwrap(), V);
        for bad in [
            "",
            "1",
            "1.4",
            "1.4.2.1",
            "1.x.2",
            "1.4.2-beta",
            "-1.0.0",
            "v1.0.0",
        ] {
            assert!(parse_engine_version(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn this_crate_knows_the_engine_version() {
        assert_eq!(engine_version().to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn builder_validates_each_field() {
        let m = ProjectManifest::new("Game", V).unwrap();
        assert_eq!(m.description(), "");
        assert_eq!(m.author(), None);
        assert_eq!(m.created_at(), None);

        let m = m
            .with_description("line one\nline two\ttabbed")
            .unwrap()
            .with_author("  Ada  ")
            .unwrap()
            .with_created_at("2026-12-12T09:30:00Z")
            .unwrap();
        assert_eq!(m.author(), Some("Ada"));
        assert_eq!(m.created_at(), Some("2026-12-12T09:30:00Z"));

        assert_eq!(m.clone().with_author("   ").unwrap().author(), None);
        assert!(m.clone().with_author("bad\u{7}author").is_err());
        assert!(
            m.clone()
                .with_author("x".repeat(MAX_AUTHOR_LEN + 1))
                .is_err()
        );
        assert!(m.clone().with_description("bell\u{7}").is_err());
        assert!(
            m.clone()
                .with_description("x".repeat(MAX_DESCRIPTION_LEN + 1))
                .is_err()
        );
        assert!(m.clone().with_created_at("yesterday").is_err());
        assert!(m.clone().with_name("a|b").is_err());
        assert_eq!(
            m.with_name("Other").unwrap().file_name(),
            "Other.coreproject"
        );
    }

    #[test]
    fn from_raw_normalizes_empty_optionals() {
        let m = ProjectManifest::from_raw(
            "67e55044-10b1-426f-9247-bb680e5fe0c8",
            "Game",
            "",
            "0.1.0",
            Some("  "),
            "",
            "",
        )
        .unwrap();
        assert_eq!(m.author(), None);
        assert_eq!(m.created_at(), None);
        assert_eq!(m.object_model(), ObjectModel::Ecs);
    }
}
