//! Project generator: scaffolds a new Coreverse project.
//!
//! The work is done by [`project_system::Project::create`]; this crate keeps the small interface the tool always
//! had ([`ProjectOptions`] and [`generate`]) and the command-line tool `project-generator` (`src/main.rs`).

mod error;

pub use error::ProjectGeneratorError;
pub use project_system::{BuildConfig, ObjectModel, OptimizationLevel, Platform};

use camino::{Utf8Path, Utf8PathBuf};
use fs::OsFileSystem;
use project_system::{CreateOptions, Project};

/// Options controlling how a new project is scaffolded. Construct with [`ProjectOptions::new`], then chain the
/// `with_*` setters for anything beyond the defaults.
#[derive(Debug, Clone)]
pub struct ProjectOptions {
    /// Project name; also the name of the project folder.
    pub name: String,
    /// Project description.
    pub description: String,
    /// Project owner.
    pub author: Option<String>,
    /// Engine version, `major.minor.patch`.
    pub engine_version: String,
    /// The platforms that get a `Build/<Platform>/` folder.
    pub platforms: Vec<Platform>,
    /// Whether a project folder that exists and is not empty is used anyway.
    pub overwrite: bool,
    /// The object model of the project.
    pub object_model: ObjectModel,
}

impl ProjectOptions {
    /// Options for a project called `name`, for this engine version and every platform.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: String::new(),
            author: None,
            engine_version: project_system::engine_version().to_string(),
            platforms: Platform::ALL.to_vec(),
            overwrite: false,
            object_model: ObjectModel::Ecs,
        }
    }

    /// Adds a description.
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// Adds an author.
    pub fn with_author(mut self, author: impl Into<String>) -> Self {
        self.author = Some(author.into());
        self
    }

    /// Sets the engine version.
    pub fn with_engine_version(mut self, version: impl Into<String>) -> Self {
        self.engine_version = version.into();
        self
    }

    /// Sets the supported platforms.
    pub fn with_platforms(mut self, platforms: Vec<Platform>) -> Self {
        self.platforms = platforms;
        self
    }

    /// Sets the object model (ECS unless said otherwise).
    pub fn with_object_model(mut self, object_model: ObjectModel) -> Self {
        self.object_model = object_model;
        self
    }

    /// Sets whether a non-empty project folder may be used.
    pub fn overwrite(mut self, overwrite: bool) -> Self {
        self.overwrite = overwrite;
        self
    }

    fn to_create_options(&self) -> Result<CreateOptions, ProjectGeneratorError> {
        let engine_version = self
            .engine_version
            .trim()
            .parse()
            .ok()
            .filter(|_| self.engine_version.trim().split('.').count() == 3)
            .ok_or_else(|| {
                ProjectGeneratorError::InvalidEngineVersion(self.engine_version.clone())
            })?;
        let mut options = CreateOptions::new(&self.name)
            .with_description(&self.description)
            .with_engine_version(engine_version)
            .with_platforms(self.platforms.clone())
            .with_overwrite(self.overwrite)
            .with_object_model(self.object_model);
        if let Some(author) = &self.author {
            options = options.with_author(author);
        }
        Ok(options)
    }
}

/// Scaffolds a new project inside `parent_dir` on the real file system: the project gets its own folder,
/// `parent_dir.join(&options.name)`. Returns the project folder.
///
/// See [`project_system::Project::create`] for what is written, in which order and what is refused.
///
/// # Errors
///
/// [`ProjectGeneratorError::InvalidEngineVersion`] and [`ProjectGeneratorError::Project`].
pub fn generate(
    parent_dir: &Utf8Path,
    options: &ProjectOptions,
) -> Result<Utf8PathBuf, ProjectGeneratorError> {
    let project = Project::create(&OsFileSystem, parent_dir, &options.to_create_options()?)?;
    Ok(project.root_dir().to_path_buf())
}
