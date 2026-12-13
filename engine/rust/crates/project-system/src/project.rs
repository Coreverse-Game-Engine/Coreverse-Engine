//! Opening a project (P3).
//!
//! [`Project::open`] takes a project folder (or its `.coreproject` file), reads the manifest, checks that the
//! project fits the running engine and looks at the folders of the layout. It works on any
//! `fs::FileSystem`: the real disk, or memory in tests. It does *not* start the virtual file system
//! (`vfs::VfsContext` can only be initialised once per process; that is a later milestone), so opening a project
//! has no effect outside the returned [`Project`] except for the folders it is asked to create.

use camino::{Utf8Path, Utf8PathBuf};
use ccore::Version;
use fs::FileSystem;
use root::Root;

use crate::error::{ProjectError, ProjectResult};
use crate::file::{self, ManifestWarning};
use crate::layout::ROOT_LAYOUT;
use crate::manifest::{MANIFEST_EXTENSION, ProjectManifest, engine_version};

/// How [`Project::open`] behaves.
///
/// ```
/// use project_system::OpenOptions;
///
/// let options = OpenOptions::default().with_strict_layout(true);
/// assert!(options.strict_layout);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct OpenOptions {
    /// The version of the running engine. Defaults to [`engine_version`]; tests and tools that open projects for
    /// another engine set it.
    pub engine_version: Version,
    /// Whether a project made for another engine version is refused: a *newer* one, or one of another *major*
    /// version. An *older* project is always opened and reported ([`OpenReport::engine_older`]). Default `true`.
    pub check_engine_version: bool,
    /// Whether the folders of the layout that are missing are created. Default `false`.
    pub create_missing_roots: bool,
    /// Whether a missing folder that the project keeps in version control (see
    /// [`RootLayout::tracked`](crate::RootLayout::tracked)) is an error ([`ProjectError::MissingRoot`]) instead of
    /// a warning. Default `false`.
    pub strict_layout: bool,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            engine_version: engine_version(),
            check_engine_version: true,
            create_missing_roots: false,
            strict_layout: false,
        }
    }
}

impl OpenOptions {
    /// The same options for another running engine version.
    #[must_use]
    pub const fn with_engine_version(mut self, engine_version: Version) -> Self {
        self.engine_version = engine_version;
        self
    }

    /// The same options with another [`check_engine_version`](OpenOptions::check_engine_version).
    #[must_use]
    pub const fn with_check_engine_version(mut self, check: bool) -> Self {
        self.check_engine_version = check;
        self
    }

    /// The same options with another [`create_missing_roots`](OpenOptions::create_missing_roots).
    #[must_use]
    pub const fn with_create_missing_roots(mut self, create: bool) -> Self {
        self.create_missing_roots = create;
        self
    }

    /// The same options with another [`strict_layout`](OpenOptions::strict_layout).
    #[must_use]
    pub const fn with_strict_layout(mut self, strict: bool) -> Self {
        self.strict_layout = strict;
        self
    }
}

/// What was found for one folder of the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RootState {
    /// The folder exists.
    Present,
    /// The folder does not exist.
    Missing,
    /// The folder did not exist and was created ([`OpenOptions::create_missing_roots`]).
    Created,
}

/// One folder of the layout, as [`Project::open`] found it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RootStatus {
    /// The root.
    pub root: Root,
    /// Where its folder is (or should be).
    pub path: Utf8PathBuf,
    /// Whether it is there.
    pub state: RootState,
}

/// Something [`Project::open`] noticed that does not stop the project from opening.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum OpenWarning {
    /// The manifest reader worked around something.
    Manifest(ManifestWarning),
    /// The name of the manifest file is not the name of the project (the folder or the file was renamed by
    /// hand). The name in the manifest wins.
    NameDiffersFromFile {
        /// The file name without the extension.
        file_stem: String,
        /// The name in the manifest.
        name: String,
    },
    /// A folder the project keeps in version control is missing.
    MissingRoot {
        /// Which root.
        root: Root,
        /// Where its folder should be.
        path: Utf8PathBuf,
    },
}

impl std::fmt::Display for OpenWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Manifest(warning) => write!(f, "manifest: {warning}"),
            Self::NameDiffersFromFile { file_stem, name } => write!(
                f,
                "the manifest file is called `{file_stem}` but the project is called `{name}`"
            ),
            Self::MissingRoot { root, path } => {
                write!(f, "the {root:?} folder is missing: `{path}`")
            }
        }
    }
}

/// What opening a project found out.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct OpenReport {
    /// The format version the manifest file was written at.
    pub stored_format_version: u32,
    /// Whether the manifest was migrated from an older format version. Saving it writes the current one.
    pub manifest_migrated: bool,
    /// Whether the project was made for an older engine version than the running one (an upgrade of the
    /// project is possible).
    pub engine_older: bool,
    /// Every folder of the layout, in [`ROOT_LAYOUT`] order.
    pub roots: Vec<RootStatus>,
    /// Things that were noticed but do not stop the project from opening.
    pub warnings: Vec<OpenWarning>,
}

impl OpenReport {
    /// Whether nothing was noticed: no migration, no warning.
    pub fn is_clean(&self) -> bool {
        !self.manifest_migrated && self.warnings.is_empty()
    }
}

/// An open project: where it is, who it is and what was found when it was opened.
///
/// A `Project` is plain data; it does not hold the file system it was opened on. Methods that touch files take
/// the file system as an argument.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    root_dir: Utf8PathBuf,
    manifest_path: Utf8PathBuf,
    manifest: ProjectManifest,
    report: OpenReport,
}

impl Project {
    /// Opens the project at `path`: its folder, or its `.coreproject` file.
    ///
    /// `path` is used as given (not made absolute, no symbolic links resolved), so what the caller passes to the
    /// virtual file system later is the same folder.
    ///
    /// # Errors
    ///
    /// * [`ProjectError::Io`] if `path` does not exist or cannot be read.
    /// * [`ProjectError::NotAProject`] if `path` is a file that is not a `.coreproject` file.
    /// * [`ProjectError::ManifestNotFound`] and [`ProjectError::MultipleManifests`] for a folder.
    /// * The errors of [`file::read_manifest`].
    /// * [`ProjectError::ProjectNewerThanEngine`] and [`ProjectError::EngineMajorMismatch`] unless
    ///   [`OpenOptions::check_engine_version`] is off.
    /// * [`ProjectError::RootNotADirectory`] if a folder of the layout is a file, and
    ///   [`ProjectError::MissingRoot`] with [`OpenOptions::strict_layout`].
    pub fn open(
        fs: &dyn FileSystem,
        path: &Utf8Path,
        options: &OpenOptions,
    ) -> ProjectResult<Self> {
        let (root_dir, manifest_path) = locate(fs, path)?;
        let read = file::read_manifest(fs, &manifest_path)?;
        let manifest = read.manifest;

        let engine_older = if options.check_engine_version {
            check_engine(manifest.engine_version(), options.engine_version)?
        } else {
            manifest.engine_version() < options.engine_version
        };

        let mut warnings: Vec<OpenWarning> = read
            .warnings
            .into_iter()
            .map(OpenWarning::Manifest)
            .collect();
        if let Some(stem) = manifest_path.file_stem()
            && stem != manifest.name()
        {
            warnings.push(OpenWarning::NameDiffersFromFile {
                file_stem: stem.to_owned(),
                name: manifest.name().to_owned(),
            });
        }

        let roots = inspect_roots(fs, &root_dir, options, &mut warnings)?;

        Ok(Self {
            root_dir,
            manifest_path,
            manifest,
            report: OpenReport {
                stored_format_version: read.stored_version,
                manifest_migrated: read.stored_version != read.current_version,
                engine_older,
                roots,
                warnings,
            },
        })
    }

    /// The project folder, as it was given to [`Project::open`] (or its parent folder, if the `.coreproject`
    /// file was given).
    pub fn root_dir(&self) -> &Utf8Path {
        &self.root_dir
    }

    /// The `.coreproject` file.
    pub fn manifest_path(&self) -> &Utf8Path {
        &self.manifest_path
    }

    /// The manifest.
    pub fn manifest(&self) -> &ProjectManifest {
        &self.manifest
    }

    /// The manifest, to change. [`Project::save_manifest`] writes the change to the file.
    pub fn manifest_mut(&mut self) -> &mut ProjectManifest {
        &mut self.manifest
    }

    /// What opening the project found out.
    pub fn report(&self) -> &OpenReport {
        &self.report
    }

    /// The folder of a root: `<project folder>/<Assets, Build, ...>`. It may not exist (see
    /// [`OpenReport::roots`]).
    pub fn root_path(&self, root: Root) -> Utf8PathBuf {
        self.root_dir.join(crate::layout::root_dir_name(root))
    }

    /// Writes the manifest back to the file it was read from, at the current format version.
    ///
    /// # Errors
    ///
    /// See [`file::write_manifest`].
    pub fn save_manifest(&self, fs: &dyn FileSystem) -> ProjectResult<()> {
        file::write_manifest(fs, &self.manifest_path, &self.manifest)
    }
}

/// Finds the `*.coreproject` file directly inside `dir`.
///
/// Names that start with a dot (the `._Game.coreproject` files macOS leaves on other file systems) and folders
/// that happen to end in `.coreproject` do not count; the extension is compared without regard to case.
///
/// # Errors
///
/// [`ProjectError::Io`] if the folder cannot be listed, [`ProjectError::ManifestNotFound`] if there is no such
/// file and [`ProjectError::MultipleManifests`] if there are several.
pub fn find_manifest(fs: &dyn FileSystem, dir: &Utf8Path) -> ProjectResult<Utf8PathBuf> {
    let entries = fs
        .read_dir(dir)
        .map_err(|err| ProjectError::io("listing", dir, err))?;
    let mut found: Vec<Utf8PathBuf> = entries
        .into_iter()
        .filter(|entry| is_manifest_name(entry))
        .filter(|entry| fs.metadata(entry).is_ok_and(|meta| !meta.is_dir))
        .collect();
    found.sort();
    match found.len() {
        0 => Err(ProjectError::ManifestNotFound(dir.to_path_buf())),
        1 => Ok(found.remove(0)),
        _ => Err(ProjectError::MultipleManifests {
            dir: dir.to_path_buf(),
            found: found
                .iter()
                .filter_map(|path| path.file_name().map(str::to_owned))
                .collect(),
        }),
    }
}

fn is_manifest_name(path: &Utf8Path) -> bool {
    path.file_name().is_some_and(|name| !name.starts_with('.'))
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(MANIFEST_EXTENSION))
}

/// The project folder and the manifest file for a path that is one of the two.
fn locate(fs: &dyn FileSystem, path: &Utf8Path) -> ProjectResult<(Utf8PathBuf, Utf8PathBuf)> {
    let meta = fs
        .metadata(path)
        .map_err(|err| ProjectError::io("opening", path, err))?;
    if meta.is_dir {
        let manifest = find_manifest(fs, path)?;
        return Ok((path.to_path_buf(), manifest));
    }
    if is_manifest_name(path) {
        let dir = match path.parent() {
            Some(parent) if !parent.as_str().is_empty() => parent.to_path_buf(),
            _ => Utf8PathBuf::from("."),
        };
        return Ok((dir, path.to_path_buf()));
    }
    Err(ProjectError::NotAProject(path.to_path_buf()))
}

/// Whether the project is older than the engine; an error if it is newer or of another major version.
fn check_engine(project: Version, engine: Version) -> ProjectResult<bool> {
    if project.major != engine.major {
        return Err(ProjectError::EngineMajorMismatch { project, engine });
    }
    if project > engine {
        return Err(ProjectError::ProjectNewerThanEngine { project, engine });
    }
    Ok(project < engine)
}

fn inspect_roots(
    fs: &dyn FileSystem,
    root_dir: &Utf8Path,
    options: &OpenOptions,
    warnings: &mut Vec<OpenWarning>,
) -> ProjectResult<Vec<RootStatus>> {
    let mut roots = Vec::with_capacity(ROOT_LAYOUT.len());
    for layout in &ROOT_LAYOUT {
        let path = root_dir.join(layout.dir_name);
        let mut state = match fs.metadata(&path) {
            Ok(meta) if meta.is_dir => RootState::Present,
            Ok(_) => {
                return Err(ProjectError::RootNotADirectory {
                    root: layout.root,
                    path,
                });
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => RootState::Missing,
            Err(err) => return Err(ProjectError::io("inspecting", path, err)),
        };
        if state == RootState::Missing && options.create_missing_roots {
            fs.create_dir_all(&path)
                .map_err(|err| ProjectError::io("creating directory", &path, err))?;
            state = RootState::Created;
        }
        if state == RootState::Missing && layout.tracked {
            if options.strict_layout {
                return Err(ProjectError::MissingRoot {
                    root: layout.root,
                    path,
                });
            }
            warnings.push(OpenWarning::MissingRoot {
                root: layout.root,
                path: path.clone(),
            });
        }
        roots.push(RootStatus {
            root: layout.root,
            path,
            state,
        });
    }
    Ok(roots)
}
