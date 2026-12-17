//! The settings of a project: `Config/Project.json` (P5).
//!
//! ```json
//! {
//!   "format_version": 1,
//!   "startup_scene": "Scenes/Main.scene",
//!   "default_platform": "Linux",
//!   "packages": ["core-ui"]
//! }
//! ```
//!
//! The file is kept in version control (the `Config` folder is tracked), is plain JSON and is read like the
//! manifest ([`file`](mod@crate::file)): a `format_version`, migrations, newer versions refused, unknown fields
//! reported, and no file over [`MAX_CONFIG_FILE_BYTES`](crate::MAX_CONFIG_FILE_BYTES). A project without the file
//! has the default settings ([`SettingsRead::exists`] says which it was).
//!
//! The settings here are the ones that belong to *the project* and are the same for everyone who works on it.
//! Settings of a system (graphics, key bindings) and of a person are not part of this file.

use std::collections::BTreeSet;

use camino::{Utf8Path, Utf8PathBuf};
use fs::FileSystem;
use reflection::{Reflect, TypeRegistry};
use serialization::migrate::Migrations;

use crate::document::{self, FileWarning};
use crate::error::{ProjectError, ProjectResult};
use crate::manifest::check_file_name;
use crate::platform::Platform;
use crate::project::Project;
use crate::textio::{read_small_text, write_text};

/// The name of the settings file in `Config/`.
pub const SETTINGS_FILE_NAME: &str = "Project.json";

/// The newest format version of the settings file this program reads and the one it writes.
pub const CURRENT_SETTINGS_VERSION: u32 = 1;

/// The longest path of the startup scene, in characters.
pub const MAX_SCENE_PATH_LEN: usize = 512;

/// The most packages the settings list.
pub const MAX_PACKAGES: usize = 256;

const TYPE_PATH: &str = "project_system::SettingsFile";

/// The shape of the file, field for field.
#[derive(Reflect, Debug, Clone, PartialEq)]
#[reflect(name = "project_system::SettingsFile")]
struct SettingsFile {
    format_version: u32,
    #[reflect(default)]
    startup_scene: Option<String>,
    #[reflect(default)]
    default_platform: Option<String>,
    #[reflect(default)]
    packages: Vec<String>,
}

fn migrations() -> Migrations {
    Migrations::new()
}

fn registry() -> TypeRegistry {
    let mut registry = TypeRegistry::new();
    registry
        .register::<SettingsFile>()
        .expect("`SettingsFile` is a plain struct and always registers");
    registry
}

/// The settings of a project. The default has nothing set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectSettings {
    /// The scene the game starts with: a path inside `Assets/`, written with `/` (for example
    /// `Scenes/Main.scene`). No empty parts, no `.` or `..`, no `\` or `:`, at most [`MAX_SCENE_PATH_LEN`]
    /// characters. The project system does not check that the scene exists.
    pub startup_scene: Option<String>,
    /// The platform the editor builds and runs for when none is asked for. In the file it is written as the
    /// folder name (`Linux`, `macOS`, ...), read without regard to case.
    pub default_platform: Option<Platform>,
    /// The names of the packages (in `Packages/`) the project uses. Each is a legal file name; none twice; at
    /// most [`MAX_PACKAGES`].
    pub packages: Vec<String>,
}

impl ProjectSettings {
    /// Checks the values.
    ///
    /// # Errors
    ///
    /// [`ProjectError::InvalidField`] naming the field.
    pub fn validate(&self) -> ProjectResult<()> {
        if let Some(scene) = &self.startup_scene {
            validate_scene_path(scene)?;
        }
        if self.packages.len() > MAX_PACKAGES {
            return Err(ProjectError::field(
                "packages",
                format!(
                    "{} packages, the limit is {MAX_PACKAGES}",
                    self.packages.len()
                ),
            ));
        }
        let mut seen = BTreeSet::new();
        for package in &self.packages {
            check_file_name("packages", package)?;
            if !seen.insert(package.as_str()) {
                return Err(ProjectError::field(
                    "packages",
                    format!("`{package}` is listed twice"),
                ));
            }
        }
        Ok(())
    }

    /// The settings with the user's own settings on top: a value the user set wins, the rest stays. See
    /// [`UserSettings`](crate::UserSettings).
    #[must_use]
    pub fn with_user(&self, user: &crate::user_settings::UserSettings) -> ProjectSettings {
        ProjectSettings {
            startup_scene: user
                .startup_scene
                .clone()
                .or_else(|| self.startup_scene.clone()),
            default_platform: user.default_platform.or(self.default_platform),
            packages: self.packages.clone(),
        }
    }

    fn to_file(&self) -> SettingsFile {
        SettingsFile {
            format_version: CURRENT_SETTINGS_VERSION,
            startup_scene: self.startup_scene.clone(),
            default_platform: self.default_platform.map(|p| p.dir_name().to_owned()),
            packages: self.packages.clone(),
        }
    }

    fn from_file(file: SettingsFile) -> ProjectResult<Self> {
        let settings = Self {
            startup_scene: file.startup_scene.filter(|scene| !scene.trim().is_empty()),
            default_platform: parse_default_platform(file.default_platform.as_deref())?,
            packages: file.packages,
        };
        settings.validate()?;
        Ok(settings)
    }
}

/// The `default_platform` of a file: empty means unset.
pub(crate) fn parse_default_platform(text: Option<&str>) -> ProjectResult<Option<Platform>> {
    match text.map(str::trim) {
        None | Some("") => Ok(None),
        Some(text) => text.parse::<Platform>().map(Some).map_err(|err| match err {
            ProjectError::InvalidField { reason, .. } => {
                ProjectError::field("default_platform", reason)
            }
            other => other,
        }),
    }
}

pub(crate) fn validate_scene_path(scene: &str) -> ProjectResult<()> {
    let bad = |reason: &str| {
        Err(ProjectError::field(
            "startup_scene",
            format!("`{scene}` {reason}"),
        ))
    };
    let chars = scene.chars().count();
    if chars > MAX_SCENE_PATH_LEN {
        return bad(&format!(
            "has {chars} characters, the limit is {MAX_SCENE_PATH_LEN}"
        ));
    }
    if scene
        .chars()
        .any(|c| c.is_control() || c == '\\' || c == ':')
    {
        return bad("has a control character, `\\` or `:` (write the path with `/`)");
    }
    if scene
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return bad("is not a path inside Assets (empty part, `.`, `..` or a leading `/`)");
    }
    Ok(())
}

/// Settings that were read, with what the reader had to do for them.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SettingsRead {
    /// The settings.
    pub settings: ProjectSettings,
    /// Whether the file exists. If not, `settings` are the defaults and the other fields are not meaningful.
    pub exists: bool,
    /// The format version the file was written at.
    pub stored_version: u32,
    /// The format version this program reads and writes ([`CURRENT_SETTINGS_VERSION`]).
    pub current_version: u32,
    /// What the reader worked around.
    pub warnings: Vec<FileWarning>,
}

impl SettingsRead {
    /// Whether the file was written at an older format version and its data was migrated.
    pub fn was_migrated(&self) -> bool {
        self.exists && self.stored_version != self.current_version
    }
}

/// Writes settings as the text of a settings file (pretty JSON, a line break at the end).
///
/// # Errors
///
/// [`ProjectError::InvalidField`] if a value is not valid.
pub fn settings_to_string(settings: &ProjectSettings) -> ProjectResult<String> {
    settings.validate()?;
    document::write_versioned(&settings.to_file(), &registry(), None)
}

/// Reads the text of a settings file; `origin` is the path of the file, used in errors only.
///
/// # Errors
///
/// [`ProjectError::Read`], [`ProjectError::MissingFormatVersion`], [`ProjectError::UnsupportedFormatVersion`] and
/// [`ProjectError::InvalidField`], as for the manifest.
pub fn settings_from_str(text: &str, origin: &Utf8Path) -> ProjectResult<SettingsRead> {
    let read = document::read_versioned::<SettingsFile>(
        text,
        origin,
        TYPE_PATH,
        &migrations(),
        &registry(),
    )?;
    Ok(SettingsRead {
        settings: ProjectSettings::from_file(read.value)?,
        exists: true,
        stored_version: read.stored_version,
        current_version: read.current_version,
        warnings: read.warnings,
    })
}

/// Reads the settings file at `path`. A file that does not exist gives the default settings.
///
/// # Errors
///
/// [`ProjectError::Io`], [`ProjectError::FileTooLarge`], [`ProjectError::FileNotUtf8`] and the errors of
/// [`settings_from_str`].
pub fn read_settings(fs: &dyn FileSystem, path: &Utf8Path) -> ProjectResult<SettingsRead> {
    if !fs.exists(path) {
        return Ok(SettingsRead {
            settings: ProjectSettings::default(),
            exists: false,
            stored_version: CURRENT_SETTINGS_VERSION,
            current_version: CURRENT_SETTINGS_VERSION,
            warnings: Vec::new(),
        });
    }
    settings_from_str(&read_small_text(fs, path)?, path)
}

/// Writes settings to `path`, replacing the file that is there and creating the folders on the way. The file is
/// always written at [`CURRENT_SETTINGS_VERSION`].
///
/// # Errors
///
/// [`ProjectError::InvalidField`] and [`ProjectError::Io`].
pub fn write_settings(
    fs: &dyn FileSystem,
    path: &Utf8Path,
    settings: &ProjectSettings,
) -> ProjectResult<()> {
    let text = settings_to_string(settings)?;
    write_text(fs, path, &text)
}

impl Project {
    /// The path of the settings file: `Config/Project.json`.
    pub fn settings_path(&self) -> Utf8PathBuf {
        self.root_path(root::Root::Config).join(SETTINGS_FILE_NAME)
    }

    /// Reads the settings of the project; a project without a settings file has the defaults.
    ///
    /// # Errors
    ///
    /// See [`read_settings`].
    pub fn load_settings(&self, fs: &dyn FileSystem) -> ProjectResult<SettingsRead> {
        read_settings(fs, &self.settings_path())
    }

    /// Writes the settings of the project.
    ///
    /// # Errors
    ///
    /// See [`write_settings`].
    pub fn save_settings(
        &self,
        fs: &dyn FileSystem,
        settings: &ProjectSettings,
    ) -> ProjectResult<()> {
        write_settings(fs, &self.settings_path(), settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs::MemoryFileSystem;
    use reflection::Typed;

    fn origin() -> Utf8PathBuf {
        "Config/Project.json".into()
    }

    fn sample() -> ProjectSettings {
        ProjectSettings {
            startup_scene: Some("Scenes/Main.scene".into()),
            default_platform: Some(Platform::MacOS),
            packages: vec!["core-ui".into(), "physics".into()],
        }
    }

    #[test]
    fn the_registry_and_the_version_agree() {
        assert!(registry().get_by_path(TYPE_PATH).is_some());
        assert_eq!(SettingsFile::static_type_info().path(), TYPE_PATH);
        assert_eq!(
            migrations().current_version(TYPE_PATH),
            CURRENT_SETTINGS_VERSION
        );
    }

    #[test]
    fn writes_the_documented_shape() {
        let text = settings_to_string(&sample()).unwrap();
        assert_eq!(
            text,
            "{\n  \"format_version\": 1,\n  \"startup_scene\": \"Scenes/Main.scene\",\n  \"default_platform\": \"macOS\",\n  \"packages\": [\"core-ui\", \"physics\"]\n}\n"
        );
    }

    #[test]
    fn round_trips() {
        for settings in [sample(), ProjectSettings::default()] {
            let text = settings_to_string(&settings).unwrap();
            let read = settings_from_str(&text, &origin()).unwrap();
            assert!(read.exists && !read.was_migrated() && read.warnings.is_empty());
            assert_eq!(read.settings, settings, "{text}");
        }
    }

    #[test]
    fn missing_fields_take_their_defaults() {
        let read = settings_from_str("{\"format_version\": 1}", &origin()).unwrap();
        assert_eq!(read.settings, ProjectSettings::default());
        assert!(read.warnings.is_empty());
    }

    #[test]
    fn empty_values_mean_unset_and_the_platform_ignores_case() {
        let text = r#"{"format_version": 1, "startup_scene": " ", "default_platform": "", "packages": []}"#;
        assert_eq!(
            settings_from_str(text, &origin()).unwrap().settings,
            ProjectSettings::default()
        );
        let text = r#"{"format_version": 1, "default_platform": "MACOS"}"#;
        assert_eq!(
            settings_from_str(text, &origin())
                .unwrap()
                .settings
                .default_platform,
            Some(Platform::MacOS)
        );
    }

    #[test]
    fn unknown_fields_are_reported() {
        let text = r#"{"format_version": 1, "theme": "dark"}"#;
        let read = settings_from_str(text, &origin()).unwrap();
        assert_eq!(
            read.warnings,
            vec![FileWarning::UnknownField {
                field: "theme".into()
            }]
        );
    }

    #[test]
    fn versions_and_broken_files_are_refused() {
        assert!(matches!(
            settings_from_str("{\"format_version\": 2}", &origin()),
            Err(ProjectError::UnsupportedFormatVersion {
                found: 2,
                supported: 1
            })
        ));
        assert!(matches!(
            settings_from_str("{}", &origin()),
            Err(ProjectError::MissingFormatVersion(_))
        ));
        for text in [
            "",
            "{",
            "[]",
            "{\"format_version\": 1, \"packages\": \"x\"}",
        ] {
            assert!(settings_from_str(text, &origin()).is_err(), "{text:?}");
        }
    }

    fn field_of(text: &str) -> &'static str {
        match settings_from_str(text, &origin()) {
            Err(ProjectError::InvalidField { field, .. }) => field,
            other => panic!("{text}: {other:?}"),
        }
    }

    #[test]
    fn invalid_values_name_their_field() {
        for scene in ["/abs", "a//b", "../x", "a/./b", "a\\\\b", "C:/x", "a/"] {
            let text = format!(r#"{{"format_version": 1, "startup_scene": "{scene}"}}"#);
            assert_eq!(field_of(&text), "startup_scene", "{scene}");
        }
        assert_eq!(
            field_of(r#"{"format_version": 1, "default_platform": "Beos"}"#),
            "default_platform"
        );
        assert_eq!(
            field_of(r#"{"format_version": 1, "packages": ["a", "a"]}"#),
            "packages"
        );
        assert_eq!(
            field_of(r#"{"format_version": 1, "packages": ["a/b"]}"#),
            "packages"
        );
    }

    #[test]
    fn limits_are_enforced() {
        let mut settings = ProjectSettings {
            startup_scene: Some("x".repeat(MAX_SCENE_PATH_LEN + 1)),
            ..ProjectSettings::default()
        };
        assert!(settings.validate().is_err());
        settings.startup_scene = Some("x".repeat(MAX_SCENE_PATH_LEN));
        assert!(settings.validate().is_ok());
        settings.packages = (0..=MAX_PACKAGES).map(|i| format!("p{i}")).collect();
        assert!(settings_to_string(&settings).is_err());
    }

    #[test]
    fn file_system_round_trip_and_defaults_for_a_missing_file() {
        let fs = MemoryFileSystem::new();
        let path = Utf8PathBuf::from("p/Config/Project.json");
        let missing = read_settings(&fs, &path).unwrap();
        assert!(!missing.exists);
        assert_eq!(missing.settings, ProjectSettings::default());

        write_settings(&fs, &path, &sample()).unwrap();
        let read = read_settings(&fs, &path).unwrap();
        assert!(read.exists);
        assert_eq!(read.settings, sample());
    }

    #[test]
    fn a_huge_or_binary_file_is_not_read() {
        let fs = MemoryFileSystem::new();
        fs.seed(
            "big.json",
            vec![b' '; crate::MAX_CONFIG_FILE_BYTES as usize + 1],
        );
        assert!(matches!(
            read_settings(&fs, Utf8Path::new("big.json")),
            Err(ProjectError::FileTooLarge { .. })
        ));
        fs.seed("bin.json", vec![0xff, 0xfe]);
        assert!(matches!(
            read_settings(&fs, Utf8Path::new("bin.json")),
            Err(ProjectError::FileNotUtf8(_))
        ));
    }
}
