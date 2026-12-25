//! The project manager: the current project, the list of recent projects and the saves that go through it.

use std::io;
use std::sync::{Arc, Mutex};

use camino::{Utf8Path, Utf8PathBuf};
use ccore::Version;
use fs::{FileSystem, FsMetadata, MemoryFileSystem, MmapHandle, ReadSeek};
use project_system::{
    BuildConfig, CreateOptions, OpenOptions, OptimizationLevel, Platform, ProjectError,
    ProjectManager, ProjectSettings, UserSettings, read_recents,
};

const V010: Version = Version::new(0, 1, 0);
const RECENTS: &str = "cfg/projects/recent-projects.json";

fn options(name: &str) -> CreateOptions {
    CreateOptions::new(name)
        .with_engine_version(V010)
        .with_created_at("2026-12-12T09:30:00Z")
}

fn open_options() -> OpenOptions {
    OpenOptions::default().with_engine_version(V010)
}

/// A fixed time, so that no test reads the clock.
fn clock() -> String {
    "2026-12-12T09:30:00Z".to_owned()
}

fn new_manager(fs: Arc<dyn FileSystem>) -> ProjectManager {
    ProjectManager::new(fs).with_clock(clock)
}

fn manager() -> (ProjectManager, Arc<MemoryFileSystem>) {
    let memory = Arc::new(MemoryFileSystem::new());
    let fs: Arc<dyn FileSystem> = memory.clone();
    (new_manager(fs), memory)
}

fn names(manager: &ProjectManager) -> Vec<String> {
    manager
        .recents()
        .entries()
        .iter()
        .map(|e| e.name.clone())
        .collect()
}

#[test]
fn nothing_is_open_at_first() {
    let (mut manager, _) = manager();
    assert!(manager.current().is_none());
    assert!(manager.recents().is_empty());
    assert!(manager.close().is_none());
}

#[test]
fn create_makes_the_project_current_and_recent() {
    let (mut manager, memory) = manager();
    let opened = manager
        .create(Utf8Path::new("games"), &options("Game"))
        .unwrap();
    assert_eq!(opened.project.manifest().name(), "Game");
    assert!(opened.recents_error.is_none());
    assert_eq!(manager.current().unwrap().root_dir(), "games/Game");
    assert_eq!(names(&manager), ["Game"]);
    assert!(memory.exists(Utf8Path::new("games/Game/Game.coreproject")));
}

#[test]
fn opening_another_project_replaces_the_current_one() {
    let (mut manager, _) = manager();
    manager.create(Utf8Path::new("g"), &options("A")).unwrap();
    manager.create(Utf8Path::new("g"), &options("B")).unwrap();
    assert_eq!(manager.current().unwrap().manifest().name(), "B");

    manager.open(Utf8Path::new("g/A"), &open_options()).unwrap();
    assert_eq!(manager.current().unwrap().manifest().name(), "A");
    // The newest is first and nobody is there twice.
    assert_eq!(names(&manager), ["A", "B"]);
}

#[test]
fn a_failed_open_leaves_everything_as_it_was() {
    let (mut manager, _) = manager();
    manager.create(Utf8Path::new("g"), &options("A")).unwrap();
    let before = manager.recents().clone();

    assert!(
        manager
            .open(Utf8Path::new("g/nowhere"), &open_options())
            .is_err()
    );
    // A project for a newer engine is refused too.
    let newer = options("New").with_engine_version(Version::new(0, 9, 0));
    manager.create(Utf8Path::new("g"), &newer).unwrap();
    manager.open(Utf8Path::new("g/A"), &open_options()).unwrap();
    let state = manager.recents().clone();
    assert!(matches!(
        manager.open(Utf8Path::new("g/New"), &open_options()),
        Err(ProjectError::ProjectNewerThanEngine { .. })
    ));
    assert_eq!(manager.current().unwrap().manifest().name(), "A");
    assert_eq!(manager.recents(), &state);
    assert_ne!(&before, &state);

    // A failed create changes nothing either.
    assert!(manager.create(Utf8Path::new("g"), &options("A")).is_err());
    assert_eq!(manager.current().unwrap().manifest().name(), "A");
}

#[test]
fn close_returns_the_project() {
    let (mut manager, _) = manager();
    manager.create(Utf8Path::new("g"), &options("A")).unwrap();
    let closed = manager.close().unwrap();
    assert_eq!(closed.manifest().name(), "A");
    assert!(manager.current().is_none());
    // Closing does not forget it.
    assert_eq!(names(&manager), ["A"]);
}

// -- the recents file -------------------------------------------------------------------------------------

#[test]
fn the_list_is_written_and_read_by_the_next_manager() {
    let (mut first, memory) = manager();
    let fs: Arc<dyn FileSystem> = memory.clone();
    first = first.with_recents_file(RECENTS).unwrap();
    first.create(Utf8Path::new("g"), &options("A")).unwrap();
    first.create(Utf8Path::new("g"), &options("B")).unwrap();
    assert!(memory.exists(Utf8Path::new(RECENTS)));

    let second = new_manager(fs).with_recents_file(RECENTS).unwrap();
    assert_eq!(names(&second), ["B", "A"]);
    assert!(second.recents_warnings().is_empty());
    assert!(
        second.current().is_none(),
        "a new manager has no project open"
    );
}

#[test]
fn a_broken_recents_file_is_an_error_for_the_caller_to_handle() {
    let memory = Arc::new(MemoryFileSystem::new());
    memory.seed(RECENTS, "{ not json");
    let fs: Arc<dyn FileSystem> = memory;
    assert!(matches!(
        new_manager(fs).with_recents_file(RECENTS),
        Err(ProjectError::Read { .. })
    ));
}

#[test]
fn invalid_entries_in_the_file_are_skipped_and_reported() {
    let memory = Arc::new(MemoryFileSystem::new());
    memory.seed(
        RECENTS,
        r#"{"format_version": 1, "projects": [{"id": "nope", "name": "X", "path": "/x"}]}"#,
    );
    let fs: Arc<dyn FileSystem> = memory;
    let manager = new_manager(fs).with_recents_file(RECENTS).unwrap();
    assert!(manager.recents().is_empty());
    assert_eq!(manager.recents_warnings().len(), 1);
}

#[test]
fn forget_clear_and_prune_change_the_file_too() {
    let (manager, memory) = manager();
    let mut manager = manager.with_recents_file(RECENTS).unwrap();
    let a = manager
        .create(Utf8Path::new("g"), &options("A"))
        .unwrap()
        .project
        .manifest()
        .id();
    manager.create(Utf8Path::new("g"), &options("B")).unwrap();
    manager.create(Utf8Path::new("g"), &options("C")).unwrap();

    let file = |memory: &MemoryFileSystem| {
        read_recents(memory, Utf8Path::new(RECENTS))
            .unwrap()
            .recents
    };
    assert!(manager.forget_recent(a).unwrap());
    assert!(!manager.forget_recent(a).unwrap());
    assert_eq!(file(&memory), *manager.recents());
    assert_eq!(names(&manager), ["C", "B"]);

    memory.remove_dir_all(Utf8Path::new("g/B")).unwrap();
    let pruned = manager.prune_recents().unwrap();
    assert_eq!(pruned.len(), 1);
    assert_eq!(pruned[0].name, "B");
    assert_eq!(file(&memory), *manager.recents());

    manager.clear_recents().unwrap();
    assert!(file(&memory).is_empty());
}

/// A file system that cannot write the recents file.
struct NoRecents(MemoryFileSystem, Mutex<u32>);

impl FileSystem for NoRecents {
    fn open_read(&self, path: &Utf8Path) -> io::Result<Box<dyn ReadSeek + Send>> {
        self.0.open_read(path)
    }
    fn open_write(&self, path: &Utf8Path) -> io::Result<Box<dyn io::Write + Send>> {
        self.0.open_write(path)
    }
    fn create_dir_all(&self, path: &Utf8Path) -> io::Result<()> {
        self.0.create_dir_all(path)
    }
    fn rename(&self, from: &Utf8Path, to: &Utf8Path) -> io::Result<()> {
        self.0.rename(from, to)
    }
    fn remove_file(&self, path: &Utf8Path) -> io::Result<()> {
        self.0.remove_file(path)
    }
    fn remove_dir_all(&self, path: &Utf8Path) -> io::Result<()> {
        self.0.remove_dir_all(path)
    }
    fn exists(&self, path: &Utf8Path) -> bool {
        self.0.exists(path)
    }
    fn metadata(&self, path: &Utf8Path) -> io::Result<FsMetadata> {
        self.0.metadata(path)
    }
    fn read_dir(&self, path: &Utf8Path) -> io::Result<Vec<Utf8PathBuf>> {
        self.0.read_dir(path)
    }
    fn mmap_read(&self, path: &Utf8Path) -> io::Result<MmapHandle> {
        self.0.mmap_read(path)
    }
    fn write_bytes(&self, path: &Utf8Path, data: &[u8]) -> io::Result<()> {
        if path.file_name() == Some("recent-projects.json") {
            *self.1.lock().unwrap() += 1;
            return Err(io::Error::other("read-only config folder"));
        }
        self.0.write_bytes(path, data)
    }
}

#[test]
fn a_recents_file_that_cannot_be_written_does_not_stop_a_project_from_opening() {
    let fs: Arc<dyn FileSystem> = Arc::new(NoRecents(MemoryFileSystem::new(), Mutex::new(0)));
    let mut manager = new_manager(fs).with_recents_file(RECENTS).unwrap();
    let opened = manager.create(Utf8Path::new("g"), &options("A")).unwrap();
    assert!(matches!(
        opened.recents_error,
        Some(ProjectError::Io {
            action: "writing",
            ..
        })
    ));
    assert_eq!(opened.project.manifest().name(), "A");
    // It is in the list in memory.
    assert_eq!(names(&manager), ["A"]);
}

// -- saving -----------------------------------------------------------------------------------------------

#[test]
fn saving_needs_a_project() {
    let (manager, _) = manager();
    assert!(matches!(
        manager.save_manifest(),
        Err(ProjectError::NoProjectOpen)
    ));
    assert!(matches!(
        manager.save_settings(&ProjectSettings::default()),
        Err(ProjectError::NoProjectOpen)
    ));
    assert!(matches!(
        manager.save_user_settings(&UserSettings::default()),
        Err(ProjectError::NoProjectOpen)
    ));
    assert!(matches!(
        manager.save_build_config(&BuildConfig::defaults_for(Platform::Linux)),
        Err(ProjectError::NoProjectOpen)
    ));
}

#[test]
fn everything_is_saved_into_the_current_project() {
    let (mut manager, memory) = manager();
    manager.create(Utf8Path::new("g"), &options("A")).unwrap();

    let changed = manager
        .current()
        .unwrap()
        .manifest()
        .clone()
        .with_description("new")
        .unwrap();
    *manager.current_mut().unwrap().manifest_mut() = changed;
    manager.save_manifest().unwrap();

    let settings = ProjectSettings {
        startup_scene: Some("Scenes/Main.scene".into()),
        default_platform: Some(Platform::Linux),
        packages: vec![],
    };
    manager.save_settings(&settings).unwrap();
    let user = UserSettings {
        startup_scene: None,
        default_platform: Some(Platform::Windows),
    };
    manager.save_user_settings(&user).unwrap();
    let mut build = BuildConfig::defaults_for(Platform::Linux);
    build.optimization = OptimizationLevel::Release;
    manager.save_build_config(&build).unwrap();

    // Read it all back from the files.
    let reopened =
        project_system::Project::open(&*memory, Utf8Path::new("g/A"), &open_options()).unwrap();
    assert_eq!(reopened.manifest().description(), "new");
    assert_eq!(reopened.load_settings(&*memory).unwrap().settings, settings);
    assert_eq!(
        reopened.load_user_settings(&*memory).unwrap().settings,
        user
    );
    assert_eq!(
        reopened
            .load_build_config(&*memory, Platform::Linux)
            .unwrap(),
        build
    );

    // The effective settings: the user's platform on top of the team's scene.
    let effective = reopened.load_effective_settings(&*memory).unwrap();
    assert_eq!(
        effective.startup_scene.as_deref(),
        Some("Scenes/Main.scene")
    );
    assert_eq!(effective.default_platform, Some(Platform::Windows));
}

#[test]
fn a_new_project_ignores_the_user_settings_in_git() {
    let (mut manager, memory) = manager();
    manager.create(Utf8Path::new("g"), &options("A")).unwrap();
    let gitignore =
        String::from_utf8(memory.read_bytes(Utf8Path::new("g/A/.gitignore")).unwrap()).unwrap();
    assert!(
        gitignore.lines().any(|line| line == "/Config/User.json"),
        "{gitignore}"
    );
}

#[test]
fn a_failed_save_is_an_error_and_publishes_nothing_new() {
    let (mut manager, _) = manager();
    manager.create(Utf8Path::new("g"), &options("A")).unwrap();
    let bad = ProjectSettings {
        startup_scene: Some("../up".into()),
        ..ProjectSettings::default()
    };
    assert!(matches!(
        manager.save_settings(&bad),
        Err(ProjectError::InvalidField { .. })
    ));
}
