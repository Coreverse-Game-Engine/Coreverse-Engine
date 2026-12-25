//! Starting the virtual file system for a project (P6, feature `vfs`).
//!
//! The VFS (`vfs::VfsContext`) is a process-wide singleton that can be initialised **once per process**; switching
//! projects in the editor is a process restart (see the `vfs` crate). [`Project::start_vfs`] is the one place that
//! starts it for a project, and it remembers for which project, so that
//!
//! * starting the same project again in the same way is a no-op (an editor may call it twice),
//! * starting another project, or the same one in another mode, is a clear error
//!   ([`ProjectError::VfsAlreadyStarted`]) instead of the VFS's bare `AlreadyInitialized`,
//! * the rest of the program can ask which project the VFS serves ([`started_project`]).
//!
//! Every root of the VFS is mounted at `<project folder>/<folder of the root>` (see [`ROOT_LAYOUT`]):
//! the folders are the ones `vfs` registers, and `tests/layout_matches_vfs.rs` checks that both agree.

use std::sync::{Arc, Mutex, MutexGuard};

use camino::Utf8PathBuf;
use fs::FileSystem;
use vfs::VfsContext;
pub use vfs::VfsMode;

use crate::error::{ProjectError, ProjectResult};
use crate::layout::ROOT_LAYOUT;
use crate::manifest::ProjectId;
use crate::project::Project;

/// How [`Project::start_vfs`] starts the VFS.
///
/// ```
/// use project_system::{StartVfsOptions, VfsMode};
///
/// let dev = StartVfsOptions::development();
/// assert_eq!(dev.mode, VfsMode::Development);
/// let release = StartVfsOptions::release("game.pak");
/// assert_eq!(release.mode, VfsMode::Release);
/// assert_eq!(release.archive_path.as_deref().map(|p| p.as_str()), Some("game.pak"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct StartVfsOptions {
    /// `Development`: every root is the loose folder of the project. `Release`: the packed roots (`Assets`,
    /// `Packages`, `Source`) are served from the archive, with the loose folder as an overlay; the other roots stay
    /// loose.
    pub mode: VfsMode,
    /// The exported archive. Needed in `Release` mode (the VFS refuses to start without it); ignored in
    /// `Development`.
    pub archive_path: Option<Utf8PathBuf>,
    /// Whether the folders of the layout that are missing are created first. Default `false`.
    pub create_missing_roots: bool,
}

impl StartVfsOptions {
    /// Development mode: every root loose.
    pub fn development() -> Self {
        Self {
            mode: VfsMode::Development,
            archive_path: None,
            create_missing_roots: false,
        }
    }

    /// Release mode with the archive at `archive_path`.
    pub fn release(archive_path: impl Into<Utf8PathBuf>) -> Self {
        Self {
            mode: VfsMode::Release,
            archive_path: Some(archive_path.into()),
            create_missing_roots: false,
        }
    }

    /// The same options with another [`create_missing_roots`](StartVfsOptions::create_missing_roots).
    #[must_use]
    pub const fn with_create_missing_roots(mut self, create: bool) -> Self {
        self.create_missing_roots = create;
        self
    }
}

/// What the VFS of this process was started for.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VfsStart {
    /// The project.
    pub project: ProjectId,
    /// The project folder, as the VFS was given it.
    pub root_dir: Utf8PathBuf,
    /// The mode.
    pub mode: VfsMode,
    /// The archive, in release mode.
    pub archive_path: Option<Utf8PathBuf>,
}

static STARTED: Mutex<Option<VfsStart>> = Mutex::new(None);

/// A panic in another thread must not make the record unusable.
fn started() -> MutexGuard<'static, Option<VfsStart>> {
    STARTED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The project the VFS of this process was started for through [`Project::start_vfs`], if it was.
pub fn started_project() -> Option<VfsStart> {
    started().clone()
}

impl Project {
    /// Starts the process-wide VFS for this project, on `fs` (the real disk in a program, memory in tests).
    ///
    /// Nothing is written unless [`StartVfsOptions::create_missing_roots`] is on. The project folder is given to the
    /// VFS as it is stored in the [`Project`] (see [`Project::open`]).
    ///
    /// Starting the same project in the same way again does nothing and succeeds.
    ///
    /// # Errors
    ///
    /// * [`ProjectError::Io`] / [`ProjectError::NotADirectory`] if the project folder is gone or is not a folder.
    /// * [`ProjectError::VfsAlreadyStarted`] if the VFS runs for another project, or for this one in another mode
    ///   or with another archive.
    /// * [`ProjectError::VfsAlreadyInitialized`] if the VFS was started by something else (not this function).
    /// * [`ProjectError::Vfs`] for what the VFS refuses (release mode without an archive, an archive that cannot be
    ///   read, ...). A refused start leaves nothing recorded and can be retried.
    pub fn start_vfs(
        &self,
        fs: Arc<dyn FileSystem>,
        options: &StartVfsOptions,
    ) -> ProjectResult<()> {
        let wanted = VfsStart {
            project: self.manifest().id(),
            root_dir: self.root_dir().to_path_buf(),
            mode: options.mode,
            archive_path: match options.mode {
                VfsMode::Development => None,
                VfsMode::Release => options.archive_path.clone(),
            },
        };

        // Held until the end: two threads starting at once must not both reach the VFS.
        let mut record = started();
        if let Some(running) = record.as_ref() {
            return if *running == wanted {
                Ok(())
            } else {
                Err(ProjectError::VfsAlreadyStarted {
                    project: running.project,
                    root_dir: running.root_dir.clone(),
                })
            };
        }

        let root_dir = self.root_dir();
        match fs.metadata(root_dir) {
            Ok(meta) if meta.is_dir => {}
            Ok(_) => return Err(ProjectError::NotADirectory(root_dir.to_path_buf())),
            Err(err) => return Err(ProjectError::io("starting the VFS in", root_dir, err)),
        }
        if options.create_missing_roots {
            for layout in &ROOT_LAYOUT {
                let path = root_dir.join(layout.dir_name);
                if !fs.exists(&path) {
                    fs.create_dir_all(&path)
                        .map_err(|err| ProjectError::io("creating directory", &path, err))?;
                }
            }
        }

        VfsContext::init_with_fs(root_dir, wanted.archive_path.as_deref(), options.mode, fs)
            .map_err(|err| match err {
                vfs::VfsError::AlreadyInitialized => ProjectError::VfsAlreadyInitialized,
                other => ProjectError::Vfs(other),
            })?;
        *record = Some(wanted);
        Ok(())
    }
}
