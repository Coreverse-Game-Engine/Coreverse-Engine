//! Errors and warnings as diagnostics of the logging core (the `logging` feature, P8).
//!
//! The producer is `CV-PROJ`, the module is `project-system`. The codes are the ones of [`ProjectError::code`] (the
//! table is in the [`error`](mod@crate::error) module); the warnings are `CV-PROJ-FILE-0001`, `CV-PROJ-FILE-0002`,
//! `CV-PROJ-OPEN-0001`, `CV-PROJ-OPEN-0002` and `CV-PROJ-OPEN-0003`. Errors have severity `Error`, warnings
//! `Warning`. The values of an error go into the extra fields (`path`, `field`, `found`, ...).

use camino::Utf8Path;
use log_core::{Diagnostic, DiagnosticBuilder, Severity};

use crate::document::FileWarning;
use crate::error::{ErrorCode, ProjectError};
use crate::project::OpenWarning;

const PRODUCER: &str = "CV-PROJ";
const MODULE: &str = "project-system";

fn builder(code: ErrorCode, severity: Severity, message: String) -> DiagnosticBuilder {
    DiagnosticBuilder::new(
        PRODUCER,
        code.category,
        u32::from(code.number),
        severity,
        message,
    )
    .module(MODULE)
}

fn with_path(builder: DiagnosticBuilder, path: &Utf8Path) -> DiagnosticBuilder {
    builder.extra("path", path.as_str())
}

impl ProjectError {
    /// The error as a diagnostic of the logging core (severity `Error`). Available with the `logging` feature.
    pub fn to_diagnostic(&self) -> Diagnostic {
        let b = builder(self.code(), Severity::Error, self.to_string());
        let b = match self {
            Self::InvalidField { field, .. } => b
                .extra("field", *field)
                .suggestion("fix the value in the file, or in the options that were given"),
            Self::UnsupportedFormatVersion { found, supported } => b
                .extra("found", found.to_string())
                .extra("supported", supported.to_string())
                .suggestion("open the project with a newer engine"),
            Self::Read { path, .. }
            | Self::Write { path, .. }
            | Self::Toml { path, .. }
            | Self::TomlWrite { path, .. } => with_path(b, path),
            Self::ManifestTooLarge { path, len, max } | Self::FileTooLarge { path, len, max } => {
                with_path(b, path)
                    .extra("size", len.to_string())
                    .extra("max", max.to_string())
            }
            Self::ManifestNotUtf8(path)
            | Self::FileNotUtf8(path)
            | Self::NotAProject(path)
            | Self::DirectoryNotEmpty(path)
            | Self::NotADirectory(path) => with_path(b, path),
            Self::ManifestNotFound(dir) => with_path(b, dir)
                .suggestion("open the folder that holds the `.coreproject` file, or the file itself"),
            Self::MultipleManifests { dir, found } => with_path(b, dir)
                .extra("files", found.join(", "))
                .suggestion("remove or move the `.coreproject` files that are not this project's"),
            Self::ProjectNewerThanEngine { project, engine }
            | Self::EngineMajorMismatch { project, engine } => b
                .extra("project_engine", project.to_string())
                .extra("engine", engine.to_string()),
            Self::RootNotADirectory { root, path } | Self::MissingRoot { root, path } => {
                with_path(b, path).extra("root", format!("{root:?}"))
            }
            Self::Io { action, path, .. } => with_path(b, path).extra("action", *action),
            Self::NoProjectOpen => b.suggestion("open or create a project first"),
            #[cfg(feature = "vfs")]
            Self::VfsAlreadyStarted { project, root_dir } => with_path(b, root_dir)
                .extra("project", project.to_string())
                .suggestion("the virtual file system starts once per process: restart to serve another project"),
            #[cfg(feature = "vfs")]
            Self::Vfs(_) | Self::VfsAlreadyInitialized => b,
            #[cfg(feature = "user-dirs")]
            Self::UserDirs(_) => b,
            #[allow(unreachable_patterns)]
            _ => b,
        };
        b.build()
    }
}

impl FileWarning {
    /// The warning as a diagnostic (severity `Warning`). Available with the `logging` feature.
    pub fn to_diagnostic(&self) -> Diagnostic {
        match self {
            Self::UnknownField { field } => builder(
                ErrorCode::new("FILE", 1),
                Severity::Warning,
                self.to_string(),
            )
            .extra("field", field.as_str())
            .build(),
            Self::Other(_) => builder(
                ErrorCode::new("FILE", 2),
                Severity::Warning,
                self.to_string(),
            )
            .build(),
        }
    }
}

impl OpenWarning {
    /// The warning as a diagnostic (severity `Warning`). Available with the `logging` feature.
    pub fn to_diagnostic(&self) -> Diagnostic {
        match self {
            Self::Manifest(warning) => {
                let mut diagnostic = warning.to_diagnostic();
                diagnostic.message = self.to_string();
                builder(
                    ErrorCode::new("OPEN", 1),
                    Severity::Warning,
                    diagnostic.message,
                )
                .extra("cause", diagnostic.code.as_string())
                .build()
            }
            Self::NameDiffersFromFile { file_stem, name } => builder(
                ErrorCode::new("OPEN", 2),
                Severity::Warning,
                self.to_string(),
            )
            .extra("file_stem", file_stem.as_str())
            .extra("name", name.as_str())
            .suggestion("rename the file to match the project, or the project to match the file")
            .build(),
            Self::MissingRoot { root, path } => builder(
                ErrorCode::new("OPEN", 3),
                Severity::Warning,
                self.to_string(),
            )
            .extra("root", format!("{root:?}"))
            .extra("path", path.as_str())
            .suggestion("create the folder, or open the project with `create_missing_roots`")
            .build(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino::Utf8PathBuf;
    use root::Root;

    #[test]
    fn errors_carry_their_code_and_values() {
        let error = ProjectError::ManifestNotFound(Utf8PathBuf::from("games/Game"));
        let d = error.to_diagnostic();
        assert_eq!(d.code.as_string(), "CV-PROJ-LOCATE-0001");
        assert_eq!(d.severity, Severity::Error);
        assert!(
            d.extra
                .iter()
                .any(|(k, v)| k == "path" && v == "games/Game")
        );
        assert!(d.suggestion.is_some());
    }

    #[test]
    fn warnings_are_warnings() {
        let unknown = FileWarning::UnknownField { field: "x".into() };
        let d = unknown.to_diagnostic();
        assert_eq!(d.code.as_string(), "CV-PROJ-FILE-0001");
        assert_eq!(d.severity, Severity::Warning);
        assert!(d.extra.iter().any(|(k, v)| k == "field" && v == "x"));
        assert_eq!(
            FileWarning::Other("w".into())
                .to_diagnostic()
                .code
                .as_string(),
            "CV-PROJ-FILE-0002"
        );

        let open = OpenWarning::MissingRoot {
            root: Root::Assets,
            path: "p/Assets".into(),
        };
        assert_eq!(open.to_diagnostic().code.as_string(), "CV-PROJ-OPEN-0003");
        let wrapped = OpenWarning::Manifest(unknown);
        let d = wrapped.to_diagnostic();
        assert_eq!(d.code.as_string(), "CV-PROJ-OPEN-0001");
        assert!(
            d.extra
                .iter()
                .any(|(k, v)| k == "cause" && v == "CV-PROJ-FILE-0001")
        );
    }
}
