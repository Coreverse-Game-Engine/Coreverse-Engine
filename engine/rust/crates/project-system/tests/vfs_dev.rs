//! Starting the VFS for a project in development mode.
//!
//! Its own test binary with a single test: the VFS can be started once per process (see `vfs::VfsContext`).
#![cfg(feature = "vfs")]

use std::sync::Arc;

use camino::Utf8Path;
use ccore::Version;
use fs::{FileSystem, MemoryFileSystem};
use project_system::{
    CreateOptions, Project, ProjectError, StartVfsOptions, VfsMode, started_project,
};
use root::Root;
use vfs::{VfsPath, file_manager};

fn vpath(root: Root, rel: &str) -> VfsPath {
    VfsPath::new(root, rel).unwrap()
}

#[test]
fn a_project_is_served_by_the_vfs_and_it_starts_once() {
    let memory = Arc::new(MemoryFileSystem::new());
    let fs: Arc<dyn FileSystem> = memory.clone();
    let options = |name: &str| {
        CreateOptions::new(name)
            .with_engine_version(Version::new(0, 1, 0))
            .with_created_at("2026-12-12T09:30:00Z")
    };
    let project = Project::create(&*memory, Utf8Path::new("games"), &options("Game")).unwrap();
    let other = Project::create(&*memory, Utf8Path::new("games"), &options("Other")).unwrap();
    memory.seed("games/Game/Assets/hello.txt", "hello from the project");

    // Nothing runs yet.
    assert_eq!(started_project(), None);
    assert!(matches!(
        file_manager::read_to_string(&vpath(Root::Assets, "hello.txt")),
        Err(vfs::VfsError::NotInitialized)
    ));

    // A missing folder is created on request, before the VFS starts.
    memory
        .remove_dir_all(Utf8Path::new("games/Game/Logs"))
        .unwrap();
    project
        .start_vfs(
            Arc::clone(&fs),
            &StartVfsOptions::development().with_create_missing_roots(true),
        )
        .unwrap();
    assert!(memory.exists(Utf8Path::new("games/Game/Logs")));

    // The roots are the folders of the project.
    assert_eq!(
        file_manager::read_to_string(&vpath(Root::Assets, "hello.txt")).unwrap(),
        "hello from the project"
    );
    // ... including the settings file the project system wrote.
    let settings = file_manager::read_to_string(&vpath(Root::Config, "Project.json")).unwrap();
    assert!(settings.contains("\"format_version\": 1"), "{settings}");
    // Writes go to the project folder.
    file_manager::write_bytes(&vpath(Root::Temp, "scratch.bin"), b"abc").unwrap();
    assert_eq!(
        memory
            .read_bytes(Utf8Path::new("games/Game/Temp/scratch.bin"))
            .unwrap(),
        b"abc"
    );

    // The crate knows what the VFS was started for.
    let running = started_project().expect("the VFS was started");
    assert_eq!(running.project, project.manifest().id());
    assert_eq!(running.root_dir, "games/Game");
    assert_eq!(running.mode, VfsMode::Development);
    assert_eq!(running.archive_path, None);

    // The same start again is fine, even with other harmless options.
    project
        .start_vfs(Arc::clone(&fs), &StartVfsOptions::development())
        .unwrap();
    // A dev start ignores an archive, so it is the same start.
    let mut with_archive = StartVfsOptions::development();
    with_archive.archive_path = Some("ignored.pak".into());
    project.start_vfs(Arc::clone(&fs), &with_archive).unwrap();

    // Another project, or this one in release mode, is refused and names who runs.
    for (who, options) in [
        (&other, StartVfsOptions::development()),
        (&project, StartVfsOptions::release("game.pak")),
    ] {
        match who.start_vfs(Arc::clone(&fs), &options) {
            Err(ProjectError::VfsAlreadyStarted {
                project: id,
                root_dir,
            }) => {
                assert_eq!(id, project.manifest().id());
                assert_eq!(root_dir, "games/Game");
            }
            other => panic!("{other:?}"),
        }
    }
    // The refusals changed nothing.
    assert_eq!(started_project(), Some(running));
}
