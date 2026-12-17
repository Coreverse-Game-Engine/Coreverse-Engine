//! The settings of one person on one project: `Config/User.json` (P7).
//!
//! ```json
//! {
//!   "format_version": 1,
//!   "startup_scene": "Scenes/Sandbox.scene",
//!   "default_platform": "macOS"
//! }
//! ```
//!
//! The file is **not** kept in version control: the `.gitignore` of a new project lists `/Config/User.json`
//! (a project made before P7 needs that line added by hand). It is read exactly like
//! [`Config/Project.json`](mod@crate::settings) (plain versioned JSON with migrations, unknown fields reported, a
//! 1 MiB limit) and holds only what a person may want to differ from the team: today the startup scene and the
//! default platform. [`ProjectSettings::with_user`] puts the two together; [`Project::load_effective_settings`] does it
//! from the files.

use camino::{Utf8Path, Utf8PathBuf};
use fs::FileSystem;
use reflection::{Reflect, TypeRegistry};
use serialization::migrate::Migrations;

use crate::document::{self, FileWarning};
#[cfg(doc)]
use crate::error::ProjectError;
use crate::error::ProjectResult;
use crate::platform::Platform;
use crate::project::Project;
use crate::settings::{ProjectSettings, parse_default_platform, validate_scene_path};
use crate::textio::{read_small_text, write_text};

/// The name of the user settings file in `Config/`.
pub const USER_SETTINGS_FILE_NAME: &str = "User.json";

/// The newest format version of the user settings file this program reads and the one it writes.
pub const CURRENT_USER_SETTINGS_VERSION: u32 = 1;

const TYPE_PATH: &str = "project_system::UserSettingsFile";

/// The shape of the file, field for field.
#[derive(Reflect, Debug, Clone, PartialEq)]
#[reflect(name = "project_system::UserSettingsFile")]
struct UserSettingsFile {
    format_version: u32,
    #[reflect(default)]
    startup_scene: Option<String>,
    #[reflect(default)]
    default_platform: Option<String>,
}

fn migrations() -> Migrations {
    Migrations::new()
}

fn registry() -> TypeRegistry {
    let mut registry = TypeRegistry::new();
    registry
        .register::<UserSettingsFile>()
        .expect("`UserSettingsFile` is a plain struct and always registers");
    registry
}

/// What one person wants differently on one project. Every value is optional; the default has nothing set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserSettings {
    /// The scene to start with instead of the project's; the same rules as
    /// [`ProjectSettings::startup_scene`].
    pub startup_scene: Option<String>,
    /// The platform to build and run for instead of the project's.
    pub default_platform: Option<Platform>,
}

impl UserSettings {
    /// Checks the values.
    ///
    /// # Errors
    ///
    /// [`ProjectError::InvalidField`] naming the field.
    pub fn validate(&self) -> ProjectResult<()> {
        if let Some(scene) = &self.startup_scene {
            validate_scene_path(scene)?;
        }
        Ok(())
    }

    fn to_file(&self) -> UserSettingsFile {
        UserSettingsFile {
            format_version: CURRENT_USER_SETTINGS_VERSION,
            startup_scene: self.startup_scene.clone(),
            default_platform: self.default_platform.map(|p| p.dir_name().to_owned()),
        }
    }

    fn from_file(file: UserSettingsFile) -> ProjectResult<Self> {
        let settings = Self {
            startup_scene: file.startup_scene.filter(|scene| !scene.trim().is_empty()),
            default_platform: parse_default_platform(file.default_platform.as_deref())?,
        };
        settings.validate()?;
        Ok(settings)
    }
}

/// User settings that were read, with what the reader had to do for them.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct UserSettingsRead {
    /// The settings.
    pub settings: UserSettings,
    /// Whether the file exists. If not, `settings` are the defaults (nothing set).
    pub exists: bool,
    /// The format version the file was written at.
    pub stored_version: u32,
    /// The format version this program reads and writes ([`CURRENT_USER_SETTINGS_VERSION`]).
    pub current_version: u32,
    /// What the reader worked around.
    pub warnings: Vec<FileWarning>,
}

/// Writes user settings as the text of a `User.json` (pretty JSON, a line break at the end).
///
/// # Errors
///
/// [`ProjectError::InvalidField`] if a value is not valid.
pub fn user_settings_to_string(settings: &UserSettings) -> ProjectResult<String> {
    settings.validate()?;
    document::write_versioned(&settings.to_file(), &registry(), None)
}

/// Reads the text of a `User.json`; `origin` is the path of the file, used in errors only.
///
/// # Errors
///
/// The same as for the project settings: [`ProjectError::Read`], [`ProjectError::MissingFormatVersion`],
/// [`ProjectError::UnsupportedFormatVersion`] and [`ProjectError::InvalidField`].
pub fn user_settings_from_str(text: &str, origin: &Utf8Path) -> ProjectResult<UserSettingsRead> {
    let read = document::read_versioned::<UserSettingsFile>(
        text,
        origin,
        TYPE_PATH,
        &migrations(),
        &registry(),
    )?;
    Ok(UserSettingsRead {
        settings: UserSettings::from_file(read.value)?,
        exists: true,
        stored_version: read.stored_version,
        current_version: read.current_version,
        warnings: read.warnings,
    })
}

/// Reads the user settings file at `path`. A file that does not exist gives nothing set.
///
/// # Errors
///
/// [`ProjectError::Io`], [`ProjectError::FileTooLarge`], [`ProjectError::FileNotUtf8`] and the errors of
/// [`user_settings_from_str`].
pub fn read_user_settings(fs: &dyn FileSystem, path: &Utf8Path) -> ProjectResult<UserSettingsRead> {
    if !fs.exists(path) {
        return Ok(UserSettingsRead {
            settings: UserSettings::default(),
            exists: false,
            stored_version: CURRENT_USER_SETTINGS_VERSION,
            current_version: CURRENT_USER_SETTINGS_VERSION,
            warnings: Vec::new(),
        });
    }
    user_settings_from_str(&read_small_text(fs, path)?, path)
}

/// Writes user settings to `path`, replacing the file that is there and creating the folders on the way.
///
/// # Errors
///
/// [`ProjectError::InvalidField`] and [`ProjectError::Io`].
pub fn write_user_settings(
    fs: &dyn FileSystem,
    path: &Utf8Path,
    settings: &UserSettings,
) -> ProjectResult<()> {
    let text = user_settings_to_string(settings)?;
    write_text(fs, path, &text)
}

impl Project {
    /// The path of the user settings file: `Config/User.json`.
    pub fn user_settings_path(&self) -> Utf8PathBuf {
        self.root_path(root::Root::Config)
            .join(USER_SETTINGS_FILE_NAME)
    }

    /// Reads the user settings of the project; without the file nothing is set.
    ///
    /// # Errors
    ///
    /// See [`read_user_settings`].
    pub fn load_user_settings(&self, fs: &dyn FileSystem) -> ProjectResult<UserSettingsRead> {
        read_user_settings(fs, &self.user_settings_path())
    }

    /// Writes the user settings of the project.
    ///
    /// # Errors
    ///
    /// See [`write_user_settings`].
    pub fn save_user_settings(
        &self,
        fs: &dyn FileSystem,
        settings: &UserSettings,
    ) -> ProjectResult<()> {
        write_user_settings(fs, &self.user_settings_path(), settings)
    }

    /// The settings that apply: those of the project with the user's on top ([`ProjectSettings::with_user`]).
    ///
    /// # Errors
    ///
    /// The errors of [`Project::load_settings`] and [`Project::load_user_settings`].
    pub fn load_effective_settings(&self, fs: &dyn FileSystem) -> ProjectResult<ProjectSettings> {
        let project = self.load_settings(fs)?.settings;
        let user = self.load_user_settings(fs)?.settings;
        Ok(project.with_user(&user))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ProjectError;
    use fs::MemoryFileSystem;

    fn origin() -> Utf8PathBuf {
        "Config/User.json".into()
    }

    fn sample() -> UserSettings {
        UserSettings {
            startup_scene: Some("Scenes/Sandbox.scene".into()),
            default_platform: Some(Platform::MacOS),
        }
    }

    #[test]
    fn the_registry_and_the_version_agree() {
        assert!(registry().get_by_path(TYPE_PATH).is_some());
        assert_eq!(
            migrations().current_version(TYPE_PATH),
            CURRENT_USER_SETTINGS_VERSION
        );
    }

    #[test]
    fn writes_the_documented_shape() {
        assert_eq!(
            user_settings_to_string(&sample()).unwrap(),
            "{\n  \"format_version\": 1,\n  \"startup_scene\": \"Scenes/Sandbox.scene\",\n  \"default_platform\": \"macOS\"\n}\n"
        );
    }

    #[test]
    fn round_trips_and_defaults() {
        for settings in [sample(), UserSettings::default()] {
            let text = user_settings_to_string(&settings).unwrap();
            let read = user_settings_from_str(&text, &origin()).unwrap();
            assert_eq!(read.settings, settings);
            assert!(read.warnings.is_empty());
        }
        let read = user_settings_from_str("{\"format_version\": 1}", &origin()).unwrap();
        assert_eq!(read.settings, UserSettings::default());
    }

    #[test]
    fn bad_files_and_values_are_refused() {
        assert!(matches!(
            user_settings_from_str("{\"format_version\": 2}", &origin()),
            Err(ProjectError::UnsupportedFormatVersion {
                found: 2,
                supported: 1
            })
        ));
        for text in [
            r#"{"format_version": 1, "startup_scene": "../up"}"#,
            r#"{"format_version": 1, "default_platform": "Beos"}"#,
        ] {
            assert!(
                matches!(
                    user_settings_from_str(text, &origin()),
                    Err(ProjectError::InvalidField { .. })
                ),
                "{text}"
            );
        }
        let read =
            user_settings_from_str(r#"{"format_version": 1, "theme": 1}"#, &origin()).unwrap();
        assert_eq!(read.warnings.len(), 1);
    }

    #[test]
    fn the_user_wins_where_they_set_a_value() {
        let project = ProjectSettings {
            startup_scene: Some("Scenes/Main.scene".into()),
            default_platform: Some(Platform::Linux),
            packages: vec!["core-ui".into()],
        };
        assert_eq!(project.with_user(&UserSettings::default()), project);
        let both = project.with_user(&sample());
        assert_eq!(both.startup_scene.as_deref(), Some("Scenes/Sandbox.scene"));
        assert_eq!(both.default_platform, Some(Platform::MacOS));
        assert_eq!(both.packages, ["core-ui"]);
        let only_platform = project.with_user(&UserSettings {
            startup_scene: None,
            default_platform: Some(Platform::Windows),
        });
        assert_eq!(
            only_platform.startup_scene.as_deref(),
            Some("Scenes/Main.scene")
        );
        assert_eq!(only_platform.default_platform, Some(Platform::Windows));
    }

    #[test]
    fn file_system_round_trip_and_nothing_set_for_a_missing_file() {
        let fs = MemoryFileSystem::new();
        let path = Utf8PathBuf::from("p/Config/User.json");
        let missing = read_user_settings(&fs, &path).unwrap();
        assert!(!missing.exists);
        write_user_settings(&fs, &path, &sample()).unwrap();
        let read = read_user_settings(&fs, &path).unwrap();
        assert!(read.exists);
        assert_eq!(read.settings, sample());
    }
}
