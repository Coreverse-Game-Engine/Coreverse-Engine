//! `project-system` — what a Coreverse project is, and how to open one.
//!
//! The crate is built in milestones (see `docs/src/project-system.md`). This is **P6**: the manifest model (P1),
//! the `.coreproject` file with versions and migrations (P2), opening a project folder (P3), creating a project (P4)
//! the project settings and per-platform build configurations (P5) and, with the `vfs` feature, starting the virtual
//! file system for a project (P6).
//!
//! # What is here today
//!
//! * [`ProjectManifest`] ([`manifest`]): the validated identity of a project: [`ProjectId`], name, description,
//!   engine version, author and creation time. A manifest cannot hold a value a project cannot have; see
//!   [`validate_name`] for what a name may be.
//! * The [`file`](mod@crate::file) module: the `.coreproject` file. Plain pretty JSON that the files of `project-generator` already
//!   are; [`read_manifest`] and [`write_manifest`] work on any `fs::FileSystem`, [`manifest_from_str`] and
//!   [`manifest_to_string`] on text. The file has a `format_version`; older versions are migrated with the
//!   machinery of the `serialization` crate, newer ones are refused, unknown fields are reported, and nothing
//!   bigger than [`MAX_MANIFEST_BYTES`] is read.
//! * [`Project::open`] ([`project`]): opens a project folder or its `.coreproject` file, checks the project against
//!   the running engine ([`OpenOptions`]), inspects the nine folders of the layout ([`ROOT_LAYOUT`], one per
//!   `root::Root`), optionally creates the missing ones and returns a [`Project`] with an [`OpenReport`].
//!
//! * [`Project::create`] ([`create`](mod@crate::create)): scaffolds a new project folder (folders, a `Build.toml` per
//!   platform, `.gitignore`, `README.md`, default settings, and the manifest last) and returns it opened;
//!   [`CreateOptions`] says what to make. `tools/project-generator` is a thin command on top of it.
//! * [`BuildConfig`] ([`build_config`](mod@crate::build_config)): `Build/<Platform>/Build.toml` (TOML, the shape
//!   `project-generator` always wrote), validated when read and written, with [`Platform`] and
//!   [`OptimizationLevel`]; `Project::load_build_config`, `save_build_config` and `build_platforms`.
//! * [`ProjectSettings`] ([`settings`](mod@crate::settings)): `Config/Project.json`, plain versioned JSON like the
//!   manifest (startup scene, default platform, packages); `Project::load_settings` and `save_settings`. A project
//!   without the file has the defaults.
//!
//! * `Project::start_vfs` (module `start`, **feature `vfs`**): starts the process-wide `vfs::VfsContext`
//!   for the project (development: every root loose; release: packed roots from an archive). It can run once per
//!   process, and the crate remembers for which project (`started_project`).
//!
//! The crate contains no `unsafe` code.
//!
//! # Example
//!
//! ```
//! use camino::Utf8Path;
//! use ccore::Version;
//! use fs::{FileSystem, MemoryFileSystem};
//! use project_system::{OpenOptions, Project, ProjectManifest, write_manifest};
//!
//! let fs = MemoryFileSystem::new();
//! let manifest = ProjectManifest::new("My Game", Version::new(0, 1, 0)).unwrap();
//! write_manifest(&fs, Utf8Path::new("games/My Game/My Game.coreproject"), &manifest).unwrap();
//!
//! let options = OpenOptions::default()
//!     .with_engine_version(Version::new(0, 1, 0))
//!     .with_create_missing_roots(true);
//! let project = Project::open(&fs, Utf8Path::new("games/My Game"), &options).unwrap();
//! assert_eq!(project.manifest().name(), "My Game");
//! assert!(project.report().is_clean());
//! assert!(fs.exists(&project.root_path(root::Root::Assets)));
//! ```

pub mod build_config;
pub mod create;
mod document;
pub mod error;
pub mod file;
pub mod layout;
pub mod manifest;
pub mod platform;
pub mod project;
pub mod settings;
#[cfg(feature = "vfs")]
pub mod start;
mod textio;

pub use build_config::{BUILD_CONFIG_FILE_NAME, BuildConfig, OptimizationLevel};
pub use create::CreateOptions;
pub use document::{FORMAT_VERSION_FIELD, FileWarning};
pub use error::{ProjectError, ProjectResult};
pub use file::{
    CURRENT_FORMAT_VERSION, MAX_MANIFEST_BYTES, ManifestRead, ManifestWarning, manifest_from_str,
    manifest_to_string, read_manifest, write_manifest,
};
pub use layout::{ROOT_LAYOUT, RootLayout, root_dir_name};
pub use manifest::{
    MANIFEST_EXTENSION, MAX_AUTHOR_LEN, MAX_DESCRIPTION_LEN, MAX_NAME_LEN, ProjectId,
    ProjectManifest, engine_version, validate_name,
};
pub use platform::Platform;
pub use project::{
    OpenOptions, OpenReport, OpenWarning, Project, RootState, RootStatus, find_manifest,
};
pub use settings::{
    CURRENT_SETTINGS_VERSION, MAX_PACKAGES, MAX_SCENE_PATH_LEN, ProjectSettings,
    SETTINGS_FILE_NAME, SettingsRead, read_settings, settings_from_str, settings_to_string,
    write_settings,
};
#[cfg(feature = "vfs")]
pub use start::{StartVfsOptions, VfsMode, VfsStart, started_project};
pub use textio::MAX_CONFIG_FILE_BYTES;
