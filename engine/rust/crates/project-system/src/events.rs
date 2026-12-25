//! The events of the project system (P7).
//!
//! They are plain data. [`ProjectManager`](crate::ProjectManager) publishes them on an `event::EventBus` when it
//! has one (feature `events`, `ProjectManager::with_event_bus`); each event is its own type, so a handler
//! subscribes to exactly the ones it cares about. Without the feature the types still exist, and nothing is
//! published.
//!
//! Events are published **after** the change they report, on the thread that made it, and a failed operation
//! publishes nothing. The order for the common cases:
//!
//! * `open`: [`ProjectClosed`] (of the project that was open, if any), [`ProjectOpened`], then
//!   [`RecentProjectsChanged`].
//! * `create`: [`ProjectClosed`] (if any), [`ProjectCreated`], [`ProjectOpened`], [`RecentProjectsChanged`].
//! * `close`: [`ProjectClosed`].
//! * a save: [`ManifestSaved`], [`SettingsSaved`], [`UserSettingsSaved`] or [`BuildConfigSaved`].

use camino::Utf8PathBuf;

use crate::manifest::ProjectId;
use crate::platform::Platform;
use crate::project::Project;

macro_rules! project_event {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $name {
            /// The project.
            pub project: ProjectId,
            /// Its name.
            pub name: String,
            /// Its folder, as the manager holds it.
            pub root_dir: Utf8PathBuf,
        }

        impl $name {
            pub(crate) fn of(project: &Project) -> Self {
                Self {
                    project: project.manifest().id(),
                    name: project.manifest().name().to_owned(),
                    root_dir: project.root_dir().to_path_buf(),
                }
            }
        }
    };
}

project_event! {
    /// A project was created (and is about to be opened: [`ProjectOpened`] follows).
    ProjectCreated
}
project_event! {
    /// A project became the current one.
    ProjectOpened
}
project_event! {
    /// A project stopped being the current one (another was opened, or it was closed).
    ProjectClosed
}

/// The manifest of the current project was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestSaved {
    /// The project.
    pub project: ProjectId,
}

/// `Config/Project.json` of the current project was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsSaved {
    /// The project.
    pub project: ProjectId,
}

/// `Config/User.json` of the current project was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserSettingsSaved {
    /// The project.
    pub project: ProjectId,
}

/// A `Build.toml` of the current project was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildConfigSaved {
    /// The project.
    pub project: ProjectId,
    /// The platform of the file.
    pub platform: Platform,
}

/// The list of recent projects changed and was written (or only changed in memory, if the manager has no file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentProjectsChanged;
