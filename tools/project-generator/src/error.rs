use thiserror::Error;

/// The errors of the generator.
#[derive(Debug, Error)]
pub enum ProjectGeneratorError {
    /// The engine version is not `major.minor.patch`.
    #[error("invalid engine version: {0}")]
    InvalidEngineVersion(String),
    /// The project system refused or failed: an invalid name, a folder that is not empty, a file system error, ...
    #[error(transparent)]
    Project(#[from] project_system::ProjectError),
}
