//! Starting the VFS for a project in release mode.
//!
//! Its own test binary with a single test: the VFS can be started once per process (see `vfs::VfsContext`).
#![cfg(feature = "vfs")]

use std::sync::Arc;

use camino::Utf8Path;
use ccore::Version;
use fs::{FileSystem, MemoryFileSystem};
use project_system::{CreateOptions, Project, StartVfsOptions, VfsMode, started_project};
use root::Root;
use vfs::format::{self, PackedEntry};
use vfs::{VfsError, VfsPath, file_manager};

fn vpath(root: Root, rel: &str) -> VfsPath {
    VfsPath::new(root, rel).unwrap()
}

#[test]
fn release_serves_packed_roots_from_the_archive_and_the_rest_from_the_project() {
    let memory = Arc::new(MemoryFileSystem::new());
    let fs: Arc<dyn FileSystem> = memory.clone();
    let project = Project::create(
        &*memory,
        Utf8Path::new("games"),
        &CreateOptions::new("Game")
            .with_engine_version(Version::new(0, 1, 0))
            .with_created_at("2026-12-12T09:30:00Z"),
    )
    .unwrap();

    let archive = Utf8Path::new("dist/game.pak");
    format::write_archive(
        &*memory,
        &[
            PackedEntry {
                root: Root::Assets,
                rel: "packed.txt".into(),
                data: b"from the archive".to_vec(),
            },
            PackedEntry {
                root: Root::Source,
                rel: "main.cv".into(),
                data: b"fn main".to_vec(),
            },
        ],
        archive,
    )
    .unwrap();
    // A loose file next to the project overlays the archive; `Config` is loose even in release.
    memory.seed("games/Game/Assets/loose.txt", "from the folder");

    project
        .start_vfs(Arc::clone(&fs), &StartVfsOptions::release(archive))
        .unwrap();

    assert_eq!(
        file_manager::read_to_string(&vpath(Root::Assets, "packed.txt")).unwrap(),
        "from the archive"
    );
    assert_eq!(
        file_manager::read_to_string(&vpath(Root::Assets, "loose.txt")).unwrap(),
        "from the folder"
    );
    assert_eq!(
        file_manager::read_to_string(&vpath(Root::Source, "main.cv")).unwrap(),
        "fn main"
    );
    // The settings file is not packed: it is read from the project folder.
    assert!(
        file_manager::read_to_string(&vpath(Root::Config, "Project.json"))
            .unwrap()
            .contains("format_version")
    );
    // Packed files are read-only.
    assert!(matches!(
        file_manager::remove(&vpath(Root::Assets, "packed.txt")),
        Err(VfsError::ReadOnlyBackend(_))
    ));

    let running = started_project().unwrap();
    assert_eq!(running.mode, VfsMode::Release);
    assert_eq!(running.archive_path.as_deref(), Some(archive));
    // The same release start again is a no-op.
    project
        .start_vfs(fs, &StartVfsOptions::release(archive))
        .unwrap();
}
