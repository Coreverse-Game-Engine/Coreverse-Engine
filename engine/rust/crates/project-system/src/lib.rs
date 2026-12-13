//! `project-system` — what a Coreverse project is, and how to open one.
//!
//! The crate is built in milestones (see `docs/src/project-system.md`). This is **P3**: the manifest model (P1),
//! the `.coreproject` file with versions and migrations (P2) and opening a project folder (P3).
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
//! The crate contains no `unsafe` code. It does not start the virtual file system, create projects or read
//! settings yet; those are later milestones.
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

pub mod error;
pub mod file;
pub mod layout;
pub mod manifest;
pub mod project;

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
pub use project::{
    OpenOptions, OpenReport, OpenWarning, Project, RootState, RootStatus, find_manifest,
};
