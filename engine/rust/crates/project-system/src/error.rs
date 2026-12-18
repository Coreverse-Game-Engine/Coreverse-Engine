//! The error type of the project system.
//!
//! Every [`ProjectError`] has a stable code ([`ProjectError::code`]), written `CV-PROJ-<CATEGORY>-<number>`; the code
//! is what logs, the FFI and the tools show, and it never changes meaning. With the feature `logging`
//! `ProjectError::to_diagnostic` turns an error into a diagnostic of the logging core with that code.
//!
//! | code | error |
//! |:-----|:------|
//! | `CV-PROJ-FIELD-0001` | [`ProjectError::InvalidField`] |
//! | `CV-PROJ-FORMAT-0001` | [`ProjectError::MissingFormatVersion`] |
//! | `CV-PROJ-FORMAT-0002` | [`ProjectError::UnsupportedFormatVersion`] |
//! | `CV-PROJ-FORMAT-0003` | [`ProjectError::Read`] |
//! | `CV-PROJ-FORMAT-0004` | [`ProjectError::Write`] |
//! | `CV-PROJ-FORMAT-0005` | [`ProjectError::Toml`] |
//! | `CV-PROJ-FORMAT-0006` | [`ProjectError::TomlWrite`] |
//! | `CV-PROJ-FORMAT-0007` | [`ProjectError::ManifestTooLarge`] |
//! | `CV-PROJ-FORMAT-0008` | [`ProjectError::ManifestNotUtf8`] |
//! | `CV-PROJ-FORMAT-0009` | [`ProjectError::FileTooLarge`] |
//! | `CV-PROJ-FORMAT-0010` | [`ProjectError::FileNotUtf8`] |
//! | `CV-PROJ-LOCATE-0001` | [`ProjectError::ManifestNotFound`] |
//! | `CV-PROJ-LOCATE-0002` | [`ProjectError::MultipleManifests`] |
//! | `CV-PROJ-LOCATE-0003` | [`ProjectError::NotAProject`] |
//! | `CV-PROJ-ENGINE-0001` | [`ProjectError::ProjectNewerThanEngine`] |
//! | `CV-PROJ-ENGINE-0002` | [`ProjectError::EngineMajorMismatch`] |
//! | `CV-PROJ-LAYOUT-0001` | [`ProjectError::RootNotADirectory`] |
//! | `CV-PROJ-LAYOUT-0002` | [`ProjectError::MissingRoot`] |
//! | `CV-PROJ-CREATE-0001` | [`ProjectError::DirectoryNotEmpty`] |
//! | `CV-PROJ-CREATE-0002` | [`ProjectError::NotADirectory`] |
//! | `CV-PROJ-VFS-0001` | `ProjectError::Vfs` (feature `vfs`) |
//! | `CV-PROJ-VFS-0002` | `ProjectError::VfsAlreadyInitialized` (feature `vfs`) |
//! | `CV-PROJ-VFS-0003` | `ProjectError::VfsAlreadyStarted` (feature `vfs`) |
//! | `CV-PROJ-STATE-0001` | [`ProjectError::NoProjectOpen`] |
//! | `CV-PROJ-SYSTEM-0001` | [`ProjectError::Io`] |
//! | `CV-PROJ-SYSTEM-0002` | `ProjectError::UserDirs` (feature `user-dirs`) |
//!
//! Warnings have codes too: `CV-PROJ-FILE-0001` (an unknown field), `CV-PROJ-FILE-0002` (any other workaround of a
//! reader), `CV-PROJ-OPEN-0001` (a warning of the manifest reader while opening), `CV-PROJ-OPEN-0002` (the manifest
//! file has another name than the project) and `CV-PROJ-OPEN-0003` (a tracked folder is missing).

use camino::Utf8PathBuf;
use ccore::Version;
use root::Root;
use serialization::{DeserializeError, SerializeError};

/// Why a project could not be read, written, validated or opened.
///
/// The type is `#[non_exhaustive]`: later milestones add variants.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProjectError {
    /// A field of the manifest has a value a project cannot have.
    #[error("invalid project {field}: {reason}")]
    InvalidField {
        /// The name of the field, as it is written in the manifest file (`name`, `id`, ...).
        field: &'static str,
        /// What is wrong with it.
        reason: String,
    },

    /// The manifest file has no `format_version`, or one that is not a positive number.
    #[error("the file has no valid `format_version`: {0}")]
    MissingFormatVersion(String),

    /// The file was written by a newer engine than this one: it cannot be read safely.
    #[error("the file has format version {found}, but this engine reads up to version {supported}")]
    UnsupportedFormatVersion {
        /// The version the file says.
        found: u32,
        /// The newest version this program reads.
        supported: u32,
    },

    /// A versioned JSON file (the manifest, the project settings) is not valid (broken JSON, a field of the wrong
    /// type, a missing field, ...).
    #[error("cannot read `{path}`: {source}")]
    Read {
        /// The file.
        path: Utf8PathBuf,
        /// What the reader says.
        #[source]
        source: DeserializeError,
    },

    /// A versioned JSON file could not be turned into data.
    #[error("cannot write `{path}`: {source}")]
    Write {
        /// The file.
        path: Utf8PathBuf,
        /// What the writer says.
        #[source]
        source: SerializeError,
    },

    /// The manifest file is bigger than any real manifest can be; it is not read.
    #[error("the manifest `{path}` is {len} bytes, more than the limit of {max} bytes")]
    ManifestTooLarge {
        /// The file.
        path: Utf8PathBuf,
        /// Its size.
        len: u64,
        /// The limit.
        max: u64,
    },

    /// The manifest file is not UTF-8 text.
    #[error("the manifest `{0}` is not valid UTF-8 text")]
    ManifestNotUtf8(Utf8PathBuf),

    /// The directory holds no `*.coreproject` file.
    #[error("no `.coreproject` file found in `{0}`")]
    ManifestNotFound(Utf8PathBuf),

    /// The directory holds more than one `*.coreproject` file, so it is not clear which one is the project.
    #[error("more than one `.coreproject` file in `{dir}`: {}", found.join(", "))]
    MultipleManifests {
        /// The directory.
        dir: Utf8PathBuf,
        /// The file names, sorted.
        found: Vec<String>,
    },

    /// The path to open is not a directory and not a `.coreproject` file.
    #[error("`{0}` is neither a project directory nor a `.coreproject` file")]
    NotAProject(Utf8PathBuf),

    /// The project was made for a newer engine than the one that opens it.
    #[error(
        "the project needs engine {project} or newer in the same major version, this is engine {engine}"
    )]
    ProjectNewerThanEngine {
        /// The engine version the project says.
        project: Version,
        /// The running engine.
        engine: Version,
    },

    /// The project was made for another major version of the engine.
    #[error(
        "the project was made for engine {project}, this is engine {engine}: another major version"
    )]
    EngineMajorMismatch {
        /// The engine version the project says.
        project: Version,
        /// The running engine.
        engine: Version,
    },

    /// A folder that is a root of the project exists as something else (a file, ...).
    #[error("the {root:?} root of the project, `{path}`, is not a directory")]
    RootNotADirectory {
        /// Which root.
        root: Root,
        /// Where it is.
        path: Utf8PathBuf,
    },

    /// A root the project keeps in version control is missing and the layout is checked strictly.
    #[error("the {root:?} root of the project is missing: `{path}`")]
    MissingRoot {
        /// Which root.
        root: Root,
        /// Where it should be.
        path: Utf8PathBuf,
    },

    /// A TOML file (a `Build.toml`) is not valid.
    #[error("cannot read `{path}`: {source}")]
    Toml {
        /// The file.
        path: Utf8PathBuf,
        /// What the TOML reader says.
        #[source]
        source: toml::de::Error,
    },

    /// A TOML file could not be written.
    #[error("cannot write `{path}`: {source}")]
    TomlWrite {
        /// The file.
        path: Utf8PathBuf,
        /// What the TOML writer says.
        #[source]
        source: toml::ser::Error,
    },

    /// A settings or build file is bigger than any real one can be; it is not read.
    #[error("`{path}` is {len} bytes, more than the limit of {max} bytes")]
    FileTooLarge {
        /// The file.
        path: Utf8PathBuf,
        /// Its size.
        len: u64,
        /// The limit.
        max: u64,
    },

    /// A settings or build file is not UTF-8 text.
    #[error("`{0}` is not valid UTF-8 text")]
    FileNotUtf8(Utf8PathBuf),

    /// The folder of a new project exists, is not empty, and replacing was not asked for.
    #[error("the project folder `{0}` already exists and is not empty")]
    DirectoryNotEmpty(Utf8PathBuf),

    /// The place of a new project's folder exists and is not a folder.
    #[error("`{0}` exists and is not a directory")]
    NotADirectory(Utf8PathBuf),

    /// The virtual file system refused to start (feature `vfs`): a packed root without an archive, an archive that
    /// cannot be read, ...
    #[cfg(feature = "vfs")]
    #[error("the virtual file system: {0}")]
    Vfs(#[source] vfs::VfsError),

    /// The virtual file system of this process was already started by someone else, not through
    /// [`Project::start_vfs`](crate::Project::start_vfs) (feature `vfs`).
    #[cfg(feature = "vfs")]
    #[error("the virtual file system of this process is already started")]
    VfsAlreadyInitialized,

    /// The virtual file system of this process is already running for another project, or for the same one in
    /// another mode: it can be started once per process (feature `vfs`).
    #[cfg(feature = "vfs")]
    #[error("the virtual file system is already running for project {project} (`{root_dir}`)")]
    VfsAlreadyStarted {
        /// The project it runs for.
        project: crate::ProjectId,
        /// Its folder.
        root_dir: Utf8PathBuf,
    },

    /// The operation needs a project to be open and none is ([`ProjectManager`](crate::ProjectManager)).
    #[error("no project is open")]
    NoProjectOpen,

    /// The folders of the current user cannot be found (feature `user-dirs`).
    #[cfg(feature = "user-dirs")]
    #[error("the folder of the user: {0}")]
    UserDirs(#[source] platform::PlatformError),

    /// A file system operation failed.
    #[error("{action} `{path}`: {source}")]
    Io {
        /// What was being done (`reading`, `creating directory`, ...).
        action: &'static str,
        /// The path.
        path: Utf8PathBuf,
        /// The error of the file system.
        #[source]
        source: std::io::Error,
    },
}

/// The stable code of an error or a warning: `CV-PROJ-<category>-<number>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ErrorCode {
    /// The category: `FIELD`, `FORMAT`, `LOCATE`, `ENGINE`, `LAYOUT`, `CREATE`, `VFS`, `STATE`, `SYSTEM`, `FILE` or
    /// `OPEN`.
    pub category: &'static str,
    /// The number within the category, from 1.
    pub number: u16,
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CV-PROJ-{}-{:04}", self.category, self.number)
    }
}

impl ErrorCode {
    pub(crate) const fn new(category: &'static str, number: u16) -> Self {
        Self { category, number }
    }
}

impl ProjectError {
    /// The stable code of the error (see the table in the [module](self) documentation).
    pub fn code(&self) -> ErrorCode {
        let (category, number) = match self {
            Self::InvalidField { .. } => ("FIELD", 1),
            Self::MissingFormatVersion(_) => ("FORMAT", 1),
            Self::UnsupportedFormatVersion { .. } => ("FORMAT", 2),
            Self::Read { .. } => ("FORMAT", 3),
            Self::Write { .. } => ("FORMAT", 4),
            Self::Toml { .. } => ("FORMAT", 5),
            Self::TomlWrite { .. } => ("FORMAT", 6),
            Self::ManifestTooLarge { .. } => ("FORMAT", 7),
            Self::ManifestNotUtf8(_) => ("FORMAT", 8),
            Self::FileTooLarge { .. } => ("FORMAT", 9),
            Self::FileNotUtf8(_) => ("FORMAT", 10),
            Self::ManifestNotFound(_) => ("LOCATE", 1),
            Self::MultipleManifests { .. } => ("LOCATE", 2),
            Self::NotAProject(_) => ("LOCATE", 3),
            Self::ProjectNewerThanEngine { .. } => ("ENGINE", 1),
            Self::EngineMajorMismatch { .. } => ("ENGINE", 2),
            Self::RootNotADirectory { .. } => ("LAYOUT", 1),
            Self::MissingRoot { .. } => ("LAYOUT", 2),
            Self::DirectoryNotEmpty(_) => ("CREATE", 1),
            Self::NotADirectory(_) => ("CREATE", 2),
            #[cfg(feature = "vfs")]
            Self::Vfs(_) => ("VFS", 1),
            #[cfg(feature = "vfs")]
            Self::VfsAlreadyInitialized => ("VFS", 2),
            #[cfg(feature = "vfs")]
            Self::VfsAlreadyStarted { .. } => ("VFS", 3),
            Self::NoProjectOpen => ("STATE", 1),
            #[cfg(feature = "user-dirs")]
            Self::UserDirs(_) => ("SYSTEM", 2),
            Self::Io { .. } => ("SYSTEM", 1),
        };
        ErrorCode::new(category, number)
    }

    pub(crate) fn field(field: &'static str, reason: impl Into<String>) -> Self {
        Self::InvalidField {
            field,
            reason: reason.into(),
        }
    }

    pub(crate) fn io(
        action: &'static str,
        path: impl Into<Utf8PathBuf>,
        source: std::io::Error,
    ) -> Self {
        Self::Io {
            action,
            path: path.into(),
            source,
        }
    }
}

/// The result of the project system.
pub type ProjectResult<T> = Result<T, ProjectError>;
