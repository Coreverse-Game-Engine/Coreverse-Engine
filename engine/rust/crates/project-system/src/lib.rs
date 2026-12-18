//! `project-system` — what a Coreverse project is, and how to open one.
//!
//! The crate is built in milestones (see `docs/src/project-system.md`). This is **P8** (the FFI is in the `ffi` crate): the manifest model (P1),
//! the `.coreproject` file with versions and migrations (P2), opening a project folder (P3), creating a project (P4)
//! the project settings and per-platform build configurations (P5) starting the virtual
//! file system for a project with the `vfs` feature (P6), and per-user settings, the recent projects and the project
//! manager with its events (P7), and stable `CV-PROJ-*` error codes with diagnostics (P8).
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
//! * [`UserSettings`] (`Config/User.json`, not in version control) and [`Project::load_effective_settings`]: one
//!   person's overrides on top of the project's settings.
//! * [`RecentProjects`] ([`recent`](mod@crate::recent)): the list of recently opened projects as a plain versioned JSON
//!   file that other programs (the launcher) can share; reading skips invalid entries instead of failing.
//! * [`ProjectManager`] ([`manager`](mod@crate::manager)): the current project, the recent projects, the saves, and the
//!   [`events`](mod@crate::events) that announce them (published on an `event::EventBus` with the feature `events`).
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
mod clock;
pub mod create;
#[cfg(feature = "logging")]
pub mod diagnostics;
mod document;
pub mod error;
pub mod events;
pub mod file;
pub mod layout;
pub mod manager;
pub mod manifest;
pub mod platform;
pub mod project;
pub mod recent;
pub mod settings;
#[cfg(feature = "vfs")]
pub mod start;
mod textio;
pub mod user_settings;

pub use build_config::{BUILD_CONFIG_FILE_NAME, BuildConfig, OptimizationLevel};
pub use create::CreateOptions;
pub use document::{FORMAT_VERSION_FIELD, FileWarning};
pub use error::{ErrorCode, ProjectError, ProjectResult};
pub use events::{
    BuildConfigSaved, ManifestSaved, ProjectClosed, ProjectCreated, ProjectOpened,
    RecentProjectsChanged, SettingsSaved, UserSettingsSaved,
};
pub use file::{
    CURRENT_FORMAT_VERSION, MAX_MANIFEST_BYTES, ManifestRead, ManifestWarning, manifest_from_str,
    manifest_to_string, read_manifest, write_manifest,
};
pub use layout::{ROOT_LAYOUT, RootLayout, root_dir_name};
pub use manager::{Opened, ProjectManager};
pub use manifest::{
    MANIFEST_EXTENSION, MAX_AUTHOR_LEN, MAX_DESCRIPTION_LEN, MAX_NAME_LEN, ProjectId,
    ProjectManifest, engine_version, parse_engine_version, validate_name,
};
pub use platform::Platform;
pub use project::{
    OpenOptions, OpenReport, OpenWarning, Project, RootState, RootStatus, find_manifest,
};
pub use recent::{
    CURRENT_RECENT_VERSION, DEFAULT_MAX_RECENT, MAX_RECENT_LIMIT, RECENT_PROJECTS_FILE_NAME,
    RecentProject, RecentProjects, RecentRead, read_recents, recents_from_str, recents_to_string,
    write_recents,
};
#[cfg(feature = "user-dirs")]
pub use recent::{RECENT_PROJECTS_APP, default_recent_projects_path};
pub use settings::{
    CURRENT_SETTINGS_VERSION, MAX_PACKAGES, MAX_SCENE_PATH_LEN, ProjectSettings,
    SETTINGS_FILE_NAME, SettingsRead, read_settings, settings_from_str, settings_to_string,
    write_settings,
};
#[cfg(feature = "vfs")]
pub use start::{StartVfsOptions, VfsMode, VfsStart, started_project};
pub use textio::MAX_CONFIG_FILE_BYTES;
pub use user_settings::{
    CURRENT_USER_SETTINGS_VERSION, USER_SETTINGS_FILE_NAME, UserSettings, UserSettingsRead,
    read_user_settings, user_settings_from_str, user_settings_to_string, write_user_settings,
};
