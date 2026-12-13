//! Per-platform build configuration: `Build/<Platform>/Build.toml` (P5).
//!
//! ```toml
//! platform = "Windows"
//! target_triple = "x86_64-pc-windows-msvc"
//! optimization = "debug"
//! output_dir = "dist"
//! # output_name = "MyGame"    (optional)
//! ```
//!
//! This is the shape `project-generator` has always written, so existing files read unchanged. The file is TOML
//! because people edit it by hand; it has no `format_version` (a field this program does not know is ignored).
//! Values are checked when a file is read and when it is written ([`BuildConfig::validate`]).

use camino::{Utf8Path, Utf8PathBuf};
use fs::FileSystem;
use serde::{Deserialize, Serialize};

use crate::error::{ProjectError, ProjectResult};
use crate::manifest::check_file_name;
use crate::platform::Platform;
use crate::project::Project;
use crate::textio::{read_small_text, write_text};

/// The name of the file in `Build/<Platform>/`.
pub const BUILD_CONFIG_FILE_NAME: &str = "Build.toml";

/// How much the compiler optimises.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OptimizationLevel {
    /// For debugging.
    Debug,
    /// For a release of the game.
    Release,
    /// For distribution.
    Dist,
}

/// The longest target triple.
const MAX_TRIPLE_LEN: usize = 64;

/// The build configuration of one platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildConfig {
    /// The platform. It has to be the platform of the folder the file is in.
    pub platform: Platform,
    /// The target triple, for example `x86_64-unknown-linux-gnu`: letters, digits, `_`, `-` and `.`.
    pub target_triple: String,
    /// The optimisation level.
    pub optimization: OptimizationLevel,
    /// The output folder, relative to the folder of the `Build.toml`, written with `/`: no `..`, no empty parts.
    pub output_dir: String,
    /// The name of the built product; a legal file name. Without one the project name is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_name: Option<String>,
}

impl BuildConfig {
    /// The configuration a new project gets for `platform`: its default target triple, debug, output in `dist`.
    pub fn defaults_for(platform: Platform) -> Self {
        Self {
            platform,
            target_triple: platform.default_target_triple().to_owned(),
            optimization: OptimizationLevel::Debug,
            output_dir: "dist".to_owned(),
            output_name: None,
        }
    }

    /// Checks the values.
    ///
    /// # Errors
    ///
    /// [`ProjectError::InvalidField`] naming the field.
    pub fn validate(&self) -> ProjectResult<()> {
        let triple = &self.target_triple;
        if triple.is_empty()
            || triple.len() > MAX_TRIPLE_LEN
            || !triple
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            return Err(ProjectError::field(
                "target_triple",
                format!(
                    "`{triple}` is not a target triple (1 to {MAX_TRIPLE_LEN} letters, digits, `_`, `-` or `.`)"
                ),
            ));
        }
        let dir = &self.output_dir;
        let bad_dir = |reason: &str| {
            Err(ProjectError::field(
                "output_dir",
                format!("`{dir}` {reason}"),
            ))
        };
        if dir.is_empty() {
            return bad_dir("is empty");
        }
        if dir.chars().any(|c| c.is_control() || c == '\\' || c == ':') {
            return bad_dir(
                "has a control character, `\\` or `:` (write a relative folder with `/`)",
            );
        }
        if dir.starts_with('/') {
            return bad_dir("is not relative");
        }
        if dir
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return bad_dir("has an empty part, `.` or `..`");
        }
        if let Some(name) = &self.output_name {
            check_file_name("output_name", name)?;
        }
        Ok(())
    }

    /// The output folder of the build: `output_dir` inside `config_dir` (the folder of the `Build.toml`).
    pub fn output_path(&self, config_dir: &Utf8Path) -> Utf8PathBuf {
        config_dir.join(&self.output_dir)
    }

    /// Writes the configuration as the text of a `Build.toml`.
    ///
    /// # Errors
    ///
    /// [`ProjectError::InvalidField`] if a value is not valid, [`ProjectError::TomlWrite`] if the writer fails.
    pub fn to_toml_string(&self) -> ProjectResult<String> {
        self.validate()?;
        toml::to_string_pretty(self).map_err(|source| ProjectError::TomlWrite {
            path: "<memory>".into(),
            source,
        })
    }

    /// Reads the text of a `Build.toml`; `origin` is the path of the file, used in errors only.
    ///
    /// # Errors
    ///
    /// [`ProjectError::Toml`] for broken TOML, a missing field or a field of the wrong type,
    /// [`ProjectError::InvalidField`] for a value that is not valid.
    pub fn from_toml_str(text: &str, origin: &Utf8Path) -> ProjectResult<Self> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let config: Self = toml::from_str(text).map_err(|source| ProjectError::Toml {
            path: origin.to_path_buf(),
            source,
        })?;
        config.validate()?;
        Ok(config)
    }

    /// Reads the `Build.toml` at `path`.
    ///
    /// # Errors
    ///
    /// [`ProjectError::Io`], [`ProjectError::FileTooLarge`], [`ProjectError::FileNotUtf8`] and the errors of
    /// [`BuildConfig::from_toml_str`].
    pub fn read(fs: &dyn FileSystem, path: &Utf8Path) -> ProjectResult<Self> {
        Self::from_toml_str(&read_small_text(fs, path)?, path)
    }

    /// Writes the configuration to `path`, replacing the file that is there and creating the folders on the way.
    ///
    /// # Errors
    ///
    /// The errors of [`BuildConfig::to_toml_string`] and [`ProjectError::Io`].
    pub fn write(&self, fs: &dyn FileSystem, path: &Utf8Path) -> ProjectResult<()> {
        let text = self.to_toml_string().map_err(|err| match err {
            ProjectError::TomlWrite { source, .. } => ProjectError::TomlWrite {
                path: path.to_path_buf(),
                source,
            },
            other => other,
        })?;
        write_text(fs, path, &text)
    }
}

impl Project {
    /// The folder `Build/<Platform>/` of a platform.
    pub fn build_dir(&self, platform: Platform) -> Utf8PathBuf {
        self.root_path(root::Root::Build).join(platform.dir_name())
    }

    /// The path of the `Build.toml` of a platform.
    pub fn build_config_path(&self, platform: Platform) -> Utf8PathBuf {
        self.build_dir(platform).join(BUILD_CONFIG_FILE_NAME)
    }

    /// The platforms that have a `Build.toml`, in the order of [`Platform::ALL`].
    pub fn build_platforms(&self, fs: &dyn FileSystem) -> Vec<Platform> {
        Platform::ALL
            .into_iter()
            .filter(|platform| fs.exists(&self.build_config_path(*platform)))
            .collect()
    }

    /// Reads the build configuration of a platform.
    ///
    /// # Errors
    ///
    /// The errors of [`BuildConfig::read`] (a platform without a `Build.toml` is an [`ProjectError::Io`] of kind
    /// `NotFound`), and [`ProjectError::InvalidField`] if the file says another platform than its folder.
    pub fn load_build_config(
        &self,
        fs: &dyn FileSystem,
        platform: Platform,
    ) -> ProjectResult<BuildConfig> {
        let path = self.build_config_path(platform);
        let config = BuildConfig::read(fs, &path)?;
        if config.platform != platform {
            return Err(ProjectError::field(
                "platform",
                format!(
                    "`{path}` is the file of {platform} but says {}",
                    config.platform
                ),
            ));
        }
        Ok(config)
    }

    /// Writes the build configuration to the `Build.toml` of its platform, creating `Build/<Platform>/` if needed.
    ///
    /// # Errors
    ///
    /// The errors of [`BuildConfig::write`].
    pub fn save_build_config(
        &self,
        fs: &dyn FileSystem,
        config: &BuildConfig,
    ) -> ProjectResult<()> {
        config.write(fs, &self.build_config_path(config.platform))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin() -> Utf8PathBuf {
        "Build/Linux/Build.toml".into()
    }

    #[test]
    fn writes_the_shape_project_generator_always_wrote() {
        let text = BuildConfig::defaults_for(Platform::MacOS)
            .to_toml_string()
            .unwrap();
        assert_eq!(
            text,
            "platform = \"MacOS\"\ntarget_triple = \"aarch64-apple-darwin\"\noptimization = \"debug\"\noutput_dir = \"dist\"\n"
        );
        let text = BuildConfig::defaults_for(Platform::IOS)
            .to_toml_string()
            .unwrap();
        assert!(text.starts_with("platform = \"IOS\"\n"));
    }

    #[test]
    fn reads_what_project_generator_wrote() {
        let text = "platform = \"Windows\"\ntarget_triple = \"x86_64-pc-windows-msvc\"\noptimization = \"debug\"\noutput_dir = \"dist\"\n";
        let config = BuildConfig::from_toml_str(text, &origin()).unwrap();
        assert_eq!(config, BuildConfig::defaults_for(Platform::Windows));
    }

    #[test]
    fn the_folder_spellings_of_the_platform_are_accepted() {
        for (spelling, platform) in [("macOS", Platform::MacOS), ("iOS", Platform::IOS)] {
            let text = format!(
                "platform = \"{spelling}\"\ntarget_triple = \"x\"\noptimization = \"dist\"\noutput_dir = \"out\"\n"
            );
            let config = BuildConfig::from_toml_str(&text, &origin()).unwrap();
            assert_eq!(config.platform, platform);
            assert_eq!(config.optimization, OptimizationLevel::Dist);
        }
    }

    #[test]
    fn round_trips_with_an_output_name() {
        let mut config = BuildConfig::defaults_for(Platform::Linux);
        config.optimization = OptimizationLevel::Release;
        config.output_dir = "out/linux".into();
        config.output_name = Some("My Game".into());
        let text = config.to_toml_string().unwrap();
        assert!(text.contains("output_name = \"My Game\""));
        assert_eq!(
            BuildConfig::from_toml_str(&text, &origin()).unwrap(),
            config
        );
    }

    #[test]
    fn unknown_fields_and_a_byte_order_mark_are_tolerated() {
        let text = format!(
            "\u{feff}{}extra = 1\n",
            BuildConfig::defaults_for(Platform::Linux)
                .to_toml_string()
                .unwrap()
        );
        assert!(BuildConfig::from_toml_str(&text, &origin()).is_ok());
    }

    #[test]
    fn broken_files_are_toml_errors_with_the_path() {
        for text in [
            "",
            "platform = ",
            "platform = \"Beos\"\ntarget_triple = \"x\"\noptimization = \"debug\"\noutput_dir = \"d\"\n",
            "platform = \"Linux\"\ntarget_triple = \"x\"\noptimization = \"fast\"\noutput_dir = \"d\"\n",
            "platform = \"Linux\"\ntarget_triple = 5\noptimization = \"debug\"\noutput_dir = \"d\"\n",
            "platform = \"Linux\"\noptimization = \"debug\"\noutput_dir = \"d\"\n",
        ] {
            match BuildConfig::from_toml_str(text, &origin()) {
                Err(ProjectError::Toml { path, .. }) => assert_eq!(path, origin()),
                other => panic!("{text:?}: {other:?}"),
            }
        }
    }

    fn invalid(change: impl FnOnce(&mut BuildConfig)) -> ProjectError {
        let mut config = BuildConfig::defaults_for(Platform::Linux);
        change(&mut config);
        config.validate().unwrap_err()
    }

    fn field_of(error: ProjectError) -> &'static str {
        match error {
            ProjectError::InvalidField { field, .. } => field,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn validates_every_value() {
        for triple in [
            "",
            "has space",
            "a/b",
            "ünï",
            &"x".repeat(MAX_TRIPLE_LEN + 1),
        ] {
            let error = invalid(|c| c.target_triple = triple.to_owned());
            assert_eq!(field_of(error), "target_triple", "{triple:?}");
        }
        for dir in [
            "", "/abs", "../up", "a/../b", "a//b", "dist/", "./dist", "C:\\out", "a\\b", "tab\t",
        ] {
            let error = invalid(|c| c.output_dir = dir.to_owned());
            assert_eq!(field_of(error), "output_dir", "{dir:?}");
        }
        for name in ["", "a/b", " x", "CON", ".hidden"] {
            let error = invalid(|c| c.output_name = Some(name.to_owned()));
            assert_eq!(field_of(error), "output_name", "{name:?}");
        }
    }

    #[test]
    fn accepts_ordinary_values() {
        let mut config = BuildConfig::defaults_for(Platform::Android);
        config.target_triple = "armv7-linux-androideabi".into();
        config.output_dir = "out/android.v2".into();
        config.output_name = Some("My Game 2".into());
        config.validate().unwrap();
        assert_eq!(
            config.output_path(Utf8Path::new("p/Build/Android")),
            "p/Build/Android/out/android.v2"
        );
    }

    #[test]
    fn writing_refuses_invalid_values() {
        let mut config = BuildConfig::defaults_for(Platform::Linux);
        config.output_dir = "../outside".into();
        assert!(config.to_toml_string().is_err());
    }
}
