//! The project that is open in a program, and the programs around it (P7).
//!
//! [`ProjectManager`] holds the *current* project and ties the pieces of the crate together the way an editor or a
//! launcher needs them:
//!
//! * [`open`](ProjectManager::open) and [`create`](ProjectManager::create) make a project the current one. The new
//!   project is read **first**: if that fails, the project that was open stays open and nothing is published.
//! * every opened or created project goes to the list of recent projects ([`RecentProjects`]), which is written to
//!   a file if the manager was given one ([`with_recents_file`](ProjectManager::with_recents_file)). Writing the list is
//!   best effort: if it fails, the project is still open and [`Opened::recents_error`] says what happened.
//! * saving the manifest, the settings, the user settings and a build configuration goes through the manager too, so
//!   that the events ([`crate::events`]) say what changed. The files themselves can still be written with the
//!   functions of the other modules; the manager is the way to *announce* it.
//! * with the feature `events` (`ProjectManager::with_event_bus`) the events are published on an
//!   `event::EventBus`; without it nothing is published.
//!
//! The manager does not start the virtual file system: that happens once per process
//! (`Project::start_vfs`, feature `vfs`), whichever project is current when a program decides to.

use std::sync::Arc;

use camino::{Utf8Path, Utf8PathBuf};
use fs::FileSystem;

use crate::build_config::BuildConfig;
use crate::clock::now_rfc3339;
use crate::create::CreateOptions;
use crate::document::FileWarning;
use crate::error::{ProjectError, ProjectResult};
use crate::events::{
    BuildConfigSaved, ManifestSaved, ProjectClosed, ProjectCreated, ProjectOpened,
    RecentProjectsChanged, SettingsSaved, UserSettingsSaved,
};
use crate::manifest::ProjectId;
use crate::project::{OpenOptions, Project};
use crate::recent::{RecentProject, RecentProjects, read_recents, write_recents};
use crate::settings::ProjectSettings;
use crate::user_settings::UserSettings;

/// The result of opening or creating a project through the manager.
#[derive(Debug)]
#[non_exhaustive]
pub struct Opened<'a> {
    /// The project, now the current one.
    pub project: &'a Project,
    /// Why the list of recent projects could not be written, if it could not. The project is open anyway.
    pub recents_error: Option<ProjectError>,
}

/// The current project, the list of recent projects and the events around them. See the [module](self) documentation.
pub struct ProjectManager {
    fs: Arc<dyn FileSystem>,
    current: Option<Project>,
    recents: RecentProjects,
    recents_path: Option<Utf8PathBuf>,
    recents_warnings: Vec<FileWarning>,
    clock: fn() -> String,
    #[cfg(feature = "events")]
    bus: Option<event::EventBus>,
}

impl std::fmt::Debug for ProjectManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectManager")
            .field(
                "current",
                &self.current.as_ref().map(|p| p.manifest().name()),
            )
            .field("recents", &self.recents.len())
            .field("recents_path", &self.recents_path)
            .finish_non_exhaustive()
    }
}

impl ProjectManager {
    /// A manager with no project open, an empty list of recent projects that is not stored anywhere, and no events.
    pub fn new(fs: Arc<dyn FileSystem>) -> Self {
        Self {
            fs,
            current: None,
            recents: RecentProjects::new(),
            recents_path: None,
            recents_warnings: Vec::new(),
            clock: now_rfc3339,
            #[cfg(feature = "events")]
            bus: None,
        }
    }

    /// The same manager keeping its list of recent projects in the file at `path`. An existing file is read now
    /// (entries that are not valid are skipped; see [`recents_warnings`](ProjectManager::recents_warnings)); a
    /// missing file starts an empty list that is written when something changes.
    ///
    /// # Errors
    ///
    /// The errors of [`read_recents`]: a file that cannot be read, is not JSON or has a newer format version. The
    /// caller decides what to do (tell the user, move the file away, ...).
    pub fn with_recents_file(mut self, path: impl Into<Utf8PathBuf>) -> ProjectResult<Self> {
        let path = path.into();
        let read = read_recents(&*self.fs, &path)?;
        self.recents = read.recents;
        self.recents_warnings = read.warnings;
        self.recents_path = Some(path);
        Ok(self)
    }

    /// The same manager publishing its events on `bus` (feature `events`).
    #[cfg(feature = "events")]
    #[must_use]
    pub fn with_event_bus(mut self, bus: event::EventBus) -> Self {
        self.bus = Some(bus);
        self
    }

    /// The same manager reading the time from `clock` (an RFC 3339 timestamp) when it records an opened project. The
    /// default is the system clock; tests use a fixed one so that they do not depend on the time (or, under Miri,
    /// on a clock the interpreter does not allow).
    #[must_use]
    pub fn with_clock(mut self, clock: fn() -> String) -> Self {
        self.clock = clock;
        self
    }

    /// The file system the manager works on.
    pub fn fs(&self) -> &Arc<dyn FileSystem> {
        &self.fs
    }

    /// The current project, if one is open.
    pub fn current(&self) -> Option<&Project> {
        self.current.as_ref()
    }

    /// The current project, to change its manifest in memory ([`save_manifest`](ProjectManager::save_manifest) writes
    /// it).
    pub fn current_mut(&mut self) -> Option<&mut Project> {
        self.current.as_mut()
    }

    /// The list of recent projects.
    pub fn recents(&self) -> &RecentProjects {
        &self.recents
    }

    /// What the reader skipped or worked around when the list was loaded.
    pub fn recents_warnings(&self) -> &[FileWarning] {
        &self.recents_warnings
    }

    /// Opens the project at `path` (a folder or its `.coreproject` file) and makes it the current one.
    ///
    /// The project that was open is closed only once the new one has been read: on an error nothing changes.
    ///
    /// # Errors
    ///
    /// The errors of [`Project::open`].
    pub fn open(&mut self, path: &Utf8Path, options: &OpenOptions) -> ProjectResult<Opened<'_>> {
        let project = Project::open(&*self.fs, path, options)?;
        Ok(self.install(project, false))
    }

    /// Creates a project in `parent_dir/<name>` and makes it the current one.
    ///
    /// # Errors
    ///
    /// The errors of [`Project::create`]; on an error nothing changes.
    pub fn create(
        &mut self,
        parent_dir: &Utf8Path,
        options: &CreateOptions,
    ) -> ProjectResult<Opened<'_>> {
        let project = Project::create(&*self.fs, parent_dir, options)?;
        Ok(self.install(project, true))
    }

    /// Closes the current project and returns it.
    pub fn close(&mut self) -> Option<Project> {
        let project = self.current.take()?;
        self.emit(ProjectClosed::of(&project));
        Some(project)
    }

    fn install(&mut self, project: Project, created: bool) -> Opened<'_> {
        if let Some(old) = self.current.take() {
            self.emit(ProjectClosed::of(&old));
        }
        let created_event = created.then(|| ProjectCreated::of(&project));
        let opened_event = ProjectOpened::of(&project);
        let when = (self.clock)();
        self.recents.record(&project, Some(&when));
        self.current = Some(project);

        if let Some(event) = created_event {
            self.emit(event);
        }
        self.emit(opened_event);
        let recents_error = self.persist_recents().err();
        if recents_error.is_none() {
            self.emit(RecentProjectsChanged);
        }
        Opened {
            project: self.current.as_ref().expect("the project was just stored"),
            recents_error,
        }
    }

    /// Writes the manifest of the current project.
    ///
    /// # Errors
    ///
    /// [`ProjectError::NoProjectOpen`] and the errors of [`Project::save_manifest`].
    pub fn save_manifest(&self) -> ProjectResult<()> {
        let project = self.require()?;
        project.save_manifest(&*self.fs)?;
        self.emit(ManifestSaved {
            project: project.manifest().id(),
        });
        Ok(())
    }

    /// Writes `Config/Project.json` of the current project.
    ///
    /// # Errors
    ///
    /// [`ProjectError::NoProjectOpen`] and the errors of [`Project::save_settings`].
    pub fn save_settings(&self, settings: &ProjectSettings) -> ProjectResult<()> {
        let project = self.require()?;
        project.save_settings(&*self.fs, settings)?;
        self.emit(SettingsSaved {
            project: project.manifest().id(),
        });
        Ok(())
    }

    /// Writes `Config/User.json` of the current project.
    ///
    /// # Errors
    ///
    /// [`ProjectError::NoProjectOpen`] and the errors of [`Project::save_user_settings`].
    pub fn save_user_settings(&self, settings: &UserSettings) -> ProjectResult<()> {
        let project = self.require()?;
        project.save_user_settings(&*self.fs, settings)?;
        self.emit(UserSettingsSaved {
            project: project.manifest().id(),
        });
        Ok(())
    }

    /// Writes a `Build.toml` of the current project.
    ///
    /// # Errors
    ///
    /// [`ProjectError::NoProjectOpen`] and the errors of [`Project::save_build_config`].
    pub fn save_build_config(&self, config: &BuildConfig) -> ProjectResult<()> {
        let project = self.require()?;
        project.save_build_config(&*self.fs, config)?;
        self.emit(BuildConfigSaved {
            project: project.manifest().id(),
            platform: config.platform,
        });
        Ok(())
    }

    /// Takes a project out of the list of recent projects (the project itself is not touched). Returns whether it was in
    /// the list.
    ///
    /// # Errors
    ///
    /// The errors of writing the list; the entry is gone from memory either way.
    pub fn forget_recent(&mut self, id: ProjectId) -> ProjectResult<bool> {
        let removed = self.recents.remove(id);
        if removed {
            self.persist_recents()?;
            self.emit(RecentProjectsChanged);
        }
        Ok(removed)
    }

    /// Empties the list of recent projects.
    ///
    /// # Errors
    ///
    /// The errors of writing the list.
    pub fn clear_recents(&mut self) -> ProjectResult<()> {
        if !self.recents.is_empty() {
            self.recents.clear();
            self.persist_recents()?;
            self.emit(RecentProjectsChanged);
        }
        Ok(())
    }

    /// Takes the projects whose folder is gone out of the list and returns them.
    ///
    /// # Errors
    ///
    /// The errors of writing the list.
    pub fn prune_recents(&mut self) -> ProjectResult<Vec<RecentProject>> {
        let removed = self.recents.prune_missing(&*self.fs);
        if !removed.is_empty() {
            self.persist_recents()?;
            self.emit(RecentProjectsChanged);
        }
        Ok(removed)
    }

    fn require(&self) -> ProjectResult<&Project> {
        self.current.as_ref().ok_or(ProjectError::NoProjectOpen)
    }

    fn persist_recents(&self) -> ProjectResult<()> {
        match &self.recents_path {
            Some(path) => write_recents(&*self.fs, path, &self.recents),
            None => Ok(()),
        }
    }

    #[cfg(feature = "events")]
    fn emit<E: 'static>(&self, event: E) {
        if let Some(bus) = &self.bus {
            bus.publish(&event);
        }
    }

    #[cfg(not(feature = "events"))]
    #[allow(clippy::unused_self)]
    fn emit<E>(&self, event: E) {
        drop(event);
    }
}
