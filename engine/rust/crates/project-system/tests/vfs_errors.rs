//! Starts of the VFS that are refused. None of them may succeed, because this binary shares one process (and so
//! one VFS) between its tests: that is why the successful starts have their own test binaries. (If one of these
//! tests ever does succeed in starting, the others fail with `VfsAlreadyStarted`; look for the first failure.)
#![cfg(feature = "vfs")]

use std::sync::Arc;

use camino::Utf8Path;
use ccore::Version;
use fs::{FileSystem, MemoryFileSystem};
use project_system::{CreateOptions, Project, ProjectError, StartVfsOptions, started_project};

fn project(memory: &MemoryFileSystem) -> Project {
    Project::create(
        memory,
        Utf8Path::new("games"),
        &CreateOptions::new("Game")
            .with_engine_version(Version::new(0, 1, 0))
            .with_created_at("2026-12-12T09:30:00Z"),
    )
    .unwrap()
}

#[test]
fn release_without_an_archive_is_refused_by_the_vfs() {
    let memory = Arc::new(MemoryFileSystem::new());
    let project = project(&memory);
    let mut options = StartVfsOptions::release("unused.pak");
    options.archive_path = None;
    let fs: Arc<dyn FileSystem> = memory;
    assert!(matches!(
        project.start_vfs(fs, &options),
        Err(ProjectError::Vfs(vfs::VfsError::InvalidPath(_)))
    ));
    assert_eq!(started_project(), None, "a refused start records nothing");
}

#[test]
fn release_with_an_archive_that_is_not_there_is_refused() {
    let memory = Arc::new(MemoryFileSystem::new());
    let project = project(&memory);
    let fs: Arc<dyn FileSystem> = memory;
    let result = project.start_vfs(fs, &StartVfsOptions::release("missing.pak"));
    assert!(matches!(result, Err(ProjectError::Vfs(_))), "{result:?}");
    assert_eq!(started_project(), None);
}

#[test]
fn release_with_a_broken_archive_is_refused() {
    let memory = Arc::new(MemoryFileSystem::new());
    let project = project(&memory);
    memory.seed("broken.pak", b"this is not an archive".to_vec());
    let fs: Arc<dyn FileSystem> = memory;
    let result = project.start_vfs(fs, &StartVfsOptions::release("broken.pak"));
    assert!(matches!(result, Err(ProjectError::Vfs(_))), "{result:?}");
    assert_eq!(started_project(), None);
}

#[test]
fn a_project_folder_that_is_gone_is_refused() {
    let memory = MemoryFileSystem::new();
    let project = project(&memory);
    // The VFS is asked to start on a file system where the project folder does not exist.
    let elsewhere: Arc<dyn FileSystem> = Arc::new(MemoryFileSystem::new());
    match project.start_vfs(elsewhere, &StartVfsOptions::development()) {
        Err(ProjectError::Io { source, .. }) => {
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(started_project(), None);
}

#[test]
fn a_project_folder_that_became_a_file_is_refused() {
    let memory = MemoryFileSystem::new();
    let project = project(&memory);
    // ... and where the same path is a file.
    let other = MemoryFileSystem::new();
    other.seed(project.root_dir().to_path_buf(), "now a file");
    let fs: Arc<dyn FileSystem> = Arc::new(other);
    assert!(matches!(
        project.start_vfs(fs, &StartVfsOptions::development()),
        Err(ProjectError::NotADirectory(_))
    ));
    assert_eq!(started_project(), None);
}
