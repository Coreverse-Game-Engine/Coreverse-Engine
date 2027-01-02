//! Creating a project (P4).
//!
//! [`Project::create`] scaffolds a new project folder: the nine folders of the layout, a `Build.toml` per platform,
//! `.gitkeep` files, a `.gitignore`, a `README.md`, a default `Config/Project.json` and the manifest. It is what
//! `tools/project-generator` used to do by itself; the tool is now a thin command on top of this function.

use crate::build_config::{BUILD_CONFIG_FILE_NAME, BuildConfig};
use crate::error::{ProjectError, ProjectResult};
use crate::layout::ROOT_LAYOUT;
use crate::manifest::{ProjectManifest, engine_version};
use crate::platform::Platform;
use crate::project::{OpenOptions, Project};
use crate::settings::{ProjectSettings, SETTINGS_FILE_NAME, settings_to_string};
use camino::{Utf8Path, Utf8PathBuf};
use ccore::Version;
use fs::FileSystem;
use object_system::ObjectModel;

const GITIGNORE: &str = include_str!("templates/gitignore.tmpl");
const README_TEMPLATE: &str = include_str!("templates/readme.md.tmpl");

/// What [`Project::create`] needs to know, and how it behaves.
///
/// ```
/// use project_system::{CreateOptions, Platform};
///
/// let options = CreateOptions::new("My Game")
///     .with_author("Ada")
///     .with_platforms(vec![Platform::Linux, Platform::Windows]);
/// assert_eq!(options.platforms.len(), 2);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CreateOptions {
    /// The name of the project; also the name of its folder. See [`validate_name`](crate::validate_name).
    pub name: String,
    /// The description; empty for none.
    pub description: String,
    /// The author, if any.
    pub author: Option<String>,
    /// The engine version the project is made for. Defaults to [`engine_version`].
    pub engine_version: Version,
    /// The platforms that get a `Build/<Platform>/` folder with a `Build.toml`. Defaults to every platform; a
    /// platform listed twice counts once.
    pub platforms: Vec<Platform>,
    /// Whether a project folder that exists and is not empty is used anyway. Nothing is ever deleted; the files
    /// the scaffold writes are replaced. Default `false`.
    pub overwrite: bool,
    /// The creation time as an RFC 3339 timestamp. `None` (the default) is now.
    pub created_at: Option<String>,
    /// The object model of the project, fixed from now on. Default [`ObjectModel::Ecs`].
    pub object_model: ObjectModel,
}

impl CreateOptions {
    /// The options for a project called `name`: no description, no author, this engine version, every platform.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: String::new(),
            author: None,
            engine_version: engine_version(),
            platforms: Platform::ALL.to_vec(),
            overwrite: false,
            created_at: None,
            object_model: ObjectModel::Ecs,
        }
    }

    /// The same options with a description.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// The same options with an author.
    #[must_use]
    pub fn with_author(mut self, author: impl Into<String>) -> Self {
        self.author = Some(author.into());
        self
    }

    /// The same options for another engine version.
    #[must_use]
    pub const fn with_engine_version(mut self, engine_version: Version) -> Self {
        self.engine_version = engine_version;
        self
    }

    /// The same options with another object model.
    #[must_use]
    pub const fn with_object_model(mut self, object_model: ObjectModel) -> Self {
        self.object_model = object_model;
        self
    }

    /// The same options with other platforms.
    #[must_use]
    pub fn with_platforms(mut self, platforms: Vec<Platform>) -> Self {
        self.platforms = platforms;
        self
    }

    /// The same options with another [`overwrite`](CreateOptions::overwrite).
    #[must_use]
    pub const fn with_overwrite(mut self, overwrite: bool) -> Self {
        self.overwrite = overwrite;
        self
    }

    /// The same options with a fixed creation time (for tests and reproducible builds).
    #[must_use]
    pub fn with_created_at(mut self, created_at: impl Into<String>) -> Self {
        self.created_at = Some(created_at.into());
        self
    }
}

/// Fills `{{key}}` places of a template in one pass, so a value that contains `{{...}}` is not expanded again.
fn render(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let key = &after[..end];
                match values.iter().find(|(name, _)| *name == key) {
                    Some((_, value)) => out.push_str(value),
                    None => {
                        out.push_str("{{");
                        out.push_str(key);
                        out.push_str("}}");
                    }
                }
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Line breaks as `\n`. The templates are text files in the repository, and a checkout on Windows may have turned
/// their line breaks into `\r\n`; a project must get the same files wherever the engine was checked out.
fn lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

fn render_readme(manifest: &ProjectManifest) -> String {
    render_readme_from(README_TEMPLATE, manifest)
}

fn render_readme_from(template: &str, manifest: &ProjectManifest) -> String {
    let description = if manifest.description().trim().is_empty() {
        "_No description yet._"
    } else {
        manifest.description()
    };
    render(
        &lf(template),
        &[
            ("project_name", manifest.name()),
            ("description", description),
            ("engine_version", &manifest.engine_version().to_string()),
        ],
    )
}

fn write(fs: &dyn FileSystem, path: &Utf8Path, bytes: &[u8]) -> ProjectResult<()> {
    fs.write_bytes(path, bytes)
        .map_err(|err| ProjectError::io("writing", path, err))
}

fn make_dir(fs: &dyn FileSystem, path: &Utf8Path) -> ProjectResult<()> {
    fs.create_dir_all(path)
        .map_err(|err| ProjectError::io("creating directory", path, err))
}

impl Project {
    /// Creates a new project in the folder `parent_dir/<name>` and returns it, opened.
    ///
    /// Everything is checked *before* anything is written: a bad name, description, author or timestamp, or a
    /// project folder that is not empty, leaves the file system untouched. Then the project is written in this
    /// order: the folders, the `Build.toml` files, the `.gitkeep` files (in the folders kept in version control),
    /// `.gitignore`, `README.md`, `Config/Project.json`, and **the manifest last**. A creation that fails half way
    /// therefore leaves a folder that is not a project (it has no manifest) and not a broken one.
    ///
    /// `parent_dir` may hold anything and may not exist yet; nothing is written into it directly. The returned
    /// [`Project`] is the result of [`Project::open`] on the new folder (without the engine version check, so a
    /// project can be made for any engine version).
    ///
    /// # Errors
    ///
    /// * [`ProjectError::InvalidField`] for a value of the options that is not valid.
    /// * [`ProjectError::DirectoryNotEmpty`] if the project folder exists, is not empty and
    ///   [`CreateOptions::overwrite`] is off; [`ProjectError::NotADirectory`] if it is a file.
    /// * [`ProjectError::Io`] if the file system fails.
    pub fn create(
        fs: &dyn FileSystem,
        parent_dir: &Utf8Path,
        options: &CreateOptions,
    ) -> ProjectResult<Project> {
        // 1. Check everything that can be checked without touching the file system.
        let mut manifest = ProjectManifest::new(&options.name, options.engine_version)?
            .with_description(&options.description)?
            .with_object_model(options.object_model);
        if let Some(author) = &options.author {
            manifest = manifest.with_author(author)?;
        }
        let created_at = options
            .created_at
            .clone()
            .unwrap_or_else(crate::clock::now_rfc3339);
        manifest = manifest.with_created_at(created_at)?;
        let settings = ProjectSettings::default();
        let settings_text = settings_to_string(&settings)?;
        let mut platforms: Vec<Platform> = Vec::new();
        for platform in &options.platforms {
            if !platforms.contains(platform) {
                platforms.push(*platform);
            }
        }
        let configs: Vec<(Platform, String)> = platforms
            .iter()
            .map(|platform| {
                BuildConfig::defaults_for(*platform)
                    .to_toml_string()
                    .map(|text| (*platform, text))
            })
            .collect::<ProjectResult<_>>()?;

        // 2. The place.
        let root_dir: Utf8PathBuf = parent_dir.join(manifest.name());
        match fs.metadata(&root_dir) {
            Ok(meta) if !meta.is_dir => return Err(ProjectError::NotADirectory(root_dir)),
            Ok(_) => {
                let entries = fs
                    .read_dir(&root_dir)
                    .map_err(|err| ProjectError::io("listing", &root_dir, err))?;
                if !entries.is_empty() && !options.overwrite {
                    return Err(ProjectError::DirectoryNotEmpty(root_dir));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(ProjectError::io("inspecting", &root_dir, err)),
        }

        // 3. Write.
        make_dir(fs, &root_dir)?;
        for layout in &ROOT_LAYOUT {
            make_dir(fs, &root_dir.join(layout.dir_name))?;
        }
        let build_dir = root_dir.join(crate::layout::root_dir_name(root::Root::Build));
        for (platform, text) in &configs {
            let platform_dir = build_dir.join(platform.dir_name());
            make_dir(fs, &platform_dir.join("dist"))?;
            write(
                fs,
                &platform_dir.join(BUILD_CONFIG_FILE_NAME),
                text.as_bytes(),
            )?;
        }
        for layout in ROOT_LAYOUT.iter().filter(|layout| layout.tracked) {
            write(fs, &root_dir.join(layout.dir_name).join(".gitkeep"), b"")?;
        }
        write(fs, &root_dir.join(".gitignore"), lf(GITIGNORE).as_bytes())?;
        write(
            fs,
            &root_dir.join("README.md"),
            render_readme(&manifest).as_bytes(),
        )?;
        let config_dir = root_dir.join(crate::layout::root_dir_name(root::Root::Config));
        write(
            fs,
            &config_dir.join(SETTINGS_FILE_NAME),
            settings_text.as_bytes(),
        )?;
        // The manifest is what makes the folder a project, so it comes last.
        crate::file::write_manifest(fs, &root_dir.join(manifest.file_name()), &manifest)?;

        // 4. Open what was made: the same code path every project goes through.
        Project::open(
            fs,
            &root_dir,
            &OpenOptions::default()
                .with_check_engine_version(false)
                .with_strict_layout(true),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_fills_known_keys_once() {
        let out = render(
            "# {{a}} / {{b}} / {{missing}} / {{a",
            &[("a", "{{b}}"), ("b", "B")],
        );
        assert_eq!(out, "# {{b}} / B / {{missing}} / {{a");
    }

    #[test]
    fn render_keeps_text_without_keys() {
        assert_eq!(render("plain {text}", &[]), "plain {text}");
        assert_eq!(render("", &[]), "");
    }

    #[test]
    fn templates_get_unix_line_breaks_even_if_they_were_checked_out_with_windows_ones() {
        assert_eq!(lf("a\r\nb\nc\r\n"), "a\nb\nc\n");
        let manifest = ProjectManifest::new("Game", Version::new(0, 1, 0)).unwrap();
        let crlf = README_TEMPLATE.replace("\r\n", "\n").replace('\n', "\r\n");
        let readme = render_readme_from(&crlf, &manifest);
        assert!(!readme.contains('\r'), "{readme:?}");
        assert!(readme.starts_with("# Game\n"));
        assert!(!lf(GITIGNORE).contains('\r'));
    }

    #[test]
    fn the_readme_has_name_description_and_engine() {
        let manifest = ProjectManifest::new("Game", Version::new(1, 2, 3))
            .unwrap()
            .with_description("About {{project_name}}")
            .unwrap();
        let readme = render_readme(&manifest);
        assert!(readme.starts_with("# Game\n"));
        assert!(readme.contains("About {{project_name}}"));
        assert!(readme.contains("Coreverse Engine `1.2.3`"));
        let bare = render_readme(&ProjectManifest::new("Bare", Version::new(0, 1, 0)).unwrap());
        assert!(bare.contains("_No description yet._"));
    }
}
