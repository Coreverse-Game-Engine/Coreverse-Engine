//! Creating projects, and the build configuration and settings of a project, in memory and on the real disk.

use std::io;
use std::sync::Mutex;

use camino::{Utf8Path, Utf8PathBuf};
use ccore::Version;
use fs::{FileSystem, FsMetadata, MemoryFileSystem, MmapHandle, OsFileSystem, ReadSeek};
use project_system::{
    BuildConfig, CreateOptions, OpenOptions, OptimizationLevel, Platform, Project, ProjectError,
    ProjectSettings, ROOT_LAYOUT, RootState,
};
use root::Root;

const V010: Version = Version::new(0, 1, 0);
const WHEN: &str = "2026-12-12T09:30:00Z";

fn options(name: &str) -> CreateOptions {
    CreateOptions::new(name)
        .with_engine_version(V010)
        .with_created_at(WHEN)
}

fn text(fs: &MemoryFileSystem, path: &str) -> String {
    String::from_utf8(fs.read_bytes(Utf8Path::new(path)).unwrap()).unwrap()
}

/// All files and folders below `dir`, relative, sorted.
fn tree(fs: &dyn FileSystem, dir: &Utf8Path) -> Vec<String> {
    fn walk(fs: &dyn FileSystem, base: &Utf8Path, dir: &Utf8Path, out: &mut Vec<String>) {
        for entry in fs.read_dir(dir).unwrap() {
            // `/` on every platform, so the lists below read the same on Windows.
            out.push(
                entry
                    .strip_prefix(base)
                    .unwrap()
                    .as_str()
                    .replace('\\', "/"),
            );
            if fs.metadata(&entry).unwrap().is_dir {
                walk(fs, base, &entry, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(fs, dir, dir, &mut out);
    out.sort();
    out
}

// -- creating ---------------------------------------------------------------------------------------------

#[test]
fn creates_the_whole_layout() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(&fs, Utf8Path::new("games"), &options("Game")).unwrap();

    assert_eq!(project.root_dir(), "games/Game");
    assert_eq!(project.manifest_path(), "games/Game/Game.coreproject");
    assert!(project.report().is_clean(), "{:?}", project.report());
    assert!(
        project
            .report()
            .roots
            .iter()
            .all(|s| s.state == RootState::Present)
    );

    let mut expected: Vec<&str> = vec![
        ".gitignore",
        "Assets",
        "Assets/.gitkeep",
        "Build",
        "Build/Android",
        "Build/Android/Build.toml",
        "Build/Android/dist",
        "Build/Linux",
        "Build/Linux/Build.toml",
        "Build/Linux/dist",
        "Build/Windows",
        "Build/Windows/Build.toml",
        "Build/Windows/dist",
        "Build/iOS",
        "Build/iOS/Build.toml",
        "Build/iOS/dist",
        "Build/macOS",
        "Build/macOS/Build.toml",
        "Build/macOS/dist",
        "Cache",
        "Config",
        "Config/.gitkeep",
        "Config/Project.json",
        "Game.coreproject",
        "Logs",
        "Mods",
        "Mods/.gitkeep",
        "Packages",
        "Packages/.gitkeep",
        "README.md",
        "Source",
        "Source/.gitkeep",
        "Temp",
    ];
    expected.sort_unstable();
    assert_eq!(tree(&fs, Utf8Path::new("games/Game")), expected);
}

#[test]
fn the_manifest_carries_everything_that_was_asked_for() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(
        &fs,
        Utf8Path::new("p"),
        &options("My Game")
            .with_description("A space adventure")
            .with_author("Alex"),
    )
    .unwrap();
    let m = project.manifest();
    assert_eq!(m.name(), "My Game");
    assert_eq!(m.description(), "A space adventure");
    assert_eq!(m.author(), Some("Alex"));
    assert_eq!(m.created_at(), Some(WHEN));
    assert_eq!(m.engine_version(), V010);

    // And it is what is on disk.
    let again = Project::open(
        &fs,
        Utf8Path::new("p/My Game"),
        &OpenOptions::default().with_engine_version(V010),
    )
    .unwrap();
    assert_eq!(again.manifest(), m);
    assert!(again.report().is_clean());
}

#[test]
fn two_projects_get_different_ids() {
    let fs = MemoryFileSystem::new();
    let a = Project::create(&fs, Utf8Path::new("p"), &options("A")).unwrap();
    let b = Project::create(&fs, Utf8Path::new("p"), &options("B")).unwrap();
    assert_ne!(a.manifest().id(), b.manifest().id());
}

#[test]
#[cfg_attr(miri, ignore = "reads the real clock, which Miri's isolation forbids")]
fn the_creation_time_defaults_to_now() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(
        &fs,
        Utf8Path::new("p"),
        &CreateOptions::new("Now").with_engine_version(V010),
    )
    .unwrap();
    let created = project.manifest().created_at().expect("a timestamp");
    assert!(created.starts_with("20"), "{created}");
}

#[test]
fn a_new_project_is_for_this_engine_by_default() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(
        &fs,
        Utf8Path::new("p"),
        // A fixed time, so the test does not read the clock.
        &CreateOptions::new("Dflt").with_created_at(WHEN),
    )
    .unwrap();
    assert_eq!(
        project.manifest().engine_version(),
        project_system::engine_version()
    );
}

#[test]
fn only_the_asked_platforms_get_a_build_folder() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(
        &fs,
        Utf8Path::new("p"),
        &options("Some").with_platforms(vec![Platform::Linux, Platform::Linux, Platform::IOS]),
    )
    .unwrap();
    assert_eq!(
        project.build_platforms(&fs),
        [Platform::Linux, Platform::IOS]
    );
    assert!(fs.exists(Utf8Path::new("p/Some/Build/Linux/dist")));
    assert!(!fs.exists(Utf8Path::new("p/Some/Build/Windows")));
    // `Build` itself is always there.
    assert!(fs.exists(&project.root_path(Root::Build)));
}

#[test]
fn no_platforms_is_allowed() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(
        &fs,
        Utf8Path::new("p"),
        &options("None").with_platforms(vec![]),
    )
    .unwrap();
    assert!(project.build_platforms(&fs).is_empty());
}

#[test]
fn build_toml_is_what_project_generator_wrote() {
    let fs = MemoryFileSystem::new();
    Project::create(&fs, Utf8Path::new("p"), &options("G")).unwrap();
    assert_eq!(
        text(&fs, "p/G/Build/macOS/Build.toml"),
        "platform = \"MacOS\"\ntarget_triple = \"aarch64-apple-darwin\"\noptimization = \"debug\"\noutput_dir = \"dist\"\n"
    );
}

#[test]
fn the_template_files_are_written() {
    let fs = MemoryFileSystem::new();
    Project::create(
        &fs,
        Utf8Path::new("p"),
        &options("Tpl").with_description("Hello"),
    )
    .unwrap();
    let gitignore = text(&fs, "p/Tpl/.gitignore");
    assert!(gitignore.contains("/Build/*/dist/") && gitignore.contains("/Temp/"));
    let readme = text(&fs, "p/Tpl/README.md");
    assert!(readme.starts_with("# Tpl\n\nHello\n"), "{readme}");
    assert!(readme.contains("`0.1.0`"));
    // `.gitkeep` only where the project keeps files in version control.
    for layout in &ROOT_LAYOUT {
        assert_eq!(
            fs.exists(&Utf8PathBuf::from(format!(
                "p/Tpl/{}/.gitkeep",
                layout.dir_name
            ))),
            layout.tracked,
            "{}",
            layout.dir_name
        );
    }
}

#[test]
fn a_new_project_has_default_settings_in_a_file() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(&fs, Utf8Path::new("p"), &options("Set")).unwrap();
    let read = project.load_settings(&fs).unwrap();
    assert!(read.exists);
    assert_eq!(read.settings, ProjectSettings::default());
}

#[test]
fn the_parent_folder_may_be_missing_and_may_hold_other_things() {
    let fs = MemoryFileSystem::new();
    fs.seed("games/other.txt", "keep me");
    Project::create(&fs, Utf8Path::new("games/deeper/still"), &options("A")).unwrap();
    Project::create(&fs, Utf8Path::new("games"), &options("B")).unwrap();
    assert_eq!(text(&fs, "games/other.txt"), "keep me");
}

// -- refusing ---------------------------------------------------------------------------------------------

#[test]
fn bad_input_writes_nothing() {
    let cases = [
        options("a/b"),
        options(""),
        options("CON"),
        options("Ok").with_description("bell\u{7}"),
        options("Ok").with_author("x".repeat(1000)),
        options("Ok").with_created_at("yesterday"),
    ];
    for case in cases {
        let fs = MemoryFileSystem::new();
        let error = Project::create(&fs, Utf8Path::new("p"), &case).unwrap_err();
        assert!(
            matches!(error, ProjectError::InvalidField { .. }),
            "{case:?}: {error:?}"
        );
        assert!(!fs.exists(Utf8Path::new("p")), "{case:?} wrote something");
    }
}

#[test]
fn a_non_empty_folder_is_refused_and_left_alone() {
    let fs = MemoryFileSystem::new();
    fs.seed("p/Game/notes.txt", "mine");
    let error = Project::create(&fs, Utf8Path::new("p"), &options("Game")).unwrap_err();
    assert!(matches!(error, ProjectError::DirectoryNotEmpty(dir) if dir == "p/Game"));
    assert_eq!(tree(&fs, Utf8Path::new("p/Game")), ["notes.txt"]);
}

#[test]
fn an_empty_existing_folder_is_fine() {
    let fs = MemoryFileSystem::new();
    fs.create_dir_all(Utf8Path::new("p/Game")).unwrap();
    Project::create(&fs, Utf8Path::new("p"), &options("Game")).unwrap();
}

#[test]
fn overwrite_uses_a_non_empty_folder_and_deletes_nothing() {
    let fs = MemoryFileSystem::new();
    fs.seed("p/Game/notes.txt", "mine");
    fs.seed("p/Game/README.md", "old readme");
    fs.seed("p/Game/Assets/model.bin", "asset");
    let project = Project::create(
        &fs,
        Utf8Path::new("p"),
        &options("Game").with_overwrite(true),
    )
    .unwrap();
    assert_eq!(text(&fs, "p/Game/notes.txt"), "mine");
    assert_eq!(text(&fs, "p/Game/Assets/model.bin"), "asset");
    assert!(text(&fs, "p/Game/README.md").starts_with("# Game"));
    assert!(project.report().is_clean());
}

#[test]
fn a_file_in_the_way_is_not_a_directory() {
    let fs = MemoryFileSystem::new();
    fs.seed("p/Game", "a file");
    assert!(matches!(
        Project::create(&fs, Utf8Path::new("p"), &options("Game")),
        Err(ProjectError::NotADirectory(_))
    ));
}

/// A file system that fails when the manifest is written, to see what a creation leaves behind.
struct FailsOnManifest(MemoryFileSystem, Mutex<u32>);

impl FileSystem for FailsOnManifest {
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
        if path.extension() == Some("coreproject") {
            *self.1.lock().unwrap() += 1;
            return Err(io::Error::other("disk full"));
        }
        self.0.write_bytes(path, data)
    }
}

#[test]
fn a_failed_creation_leaves_a_folder_that_is_not_a_project() {
    let fs = FailsOnManifest(MemoryFileSystem::new(), Mutex::new(0));
    let error = Project::create(&fs, Utf8Path::new("p"), &options("Half")).unwrap_err();
    assert!(
        matches!(
            error,
            ProjectError::Io {
                action: "writing",
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        *fs.1.lock().unwrap(),
        1,
        "the manifest write was tried once"
    );
    // Everything else is there, but without the manifest it is not a project.
    assert!(fs.exists(Utf8Path::new("p/Half/Assets")));
    assert!(matches!(
        Project::open(&fs, Utf8Path::new("p/Half"), &OpenOptions::default()),
        Err(ProjectError::ManifestNotFound(_))
    ));
}

// -- build configuration ----------------------------------------------------------------------------------

#[test]
fn build_configs_load_save_and_list() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(
        &fs,
        Utf8Path::new("p"),
        &options("B").with_platforms(vec![Platform::Linux]),
    )
    .unwrap();

    let mut config = project.load_build_config(&fs, Platform::Linux).unwrap();
    assert_eq!(config, BuildConfig::defaults_for(Platform::Linux));
    config.optimization = OptimizationLevel::Release;
    config.output_name = Some("B".into());
    project.save_build_config(&fs, &config).unwrap();
    assert_eq!(
        project.load_build_config(&fs, Platform::Linux).unwrap(),
        config
    );

    // A platform that had no folder gets one when its configuration is saved.
    let windows = BuildConfig::defaults_for(Platform::Windows);
    project.save_build_config(&fs, &windows).unwrap();
    assert_eq!(
        project.build_platforms(&fs),
        [Platform::Windows, Platform::Linux]
    );
}

#[test]
fn a_missing_build_config_is_not_found() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(
        &fs,
        Utf8Path::new("p"),
        &options("B").with_platforms(vec![]),
    )
    .unwrap();
    match project.load_build_config(&fs, Platform::Linux) {
        Err(ProjectError::Io { source, .. }) => assert_eq!(source.kind(), io::ErrorKind::NotFound),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_build_config_must_belong_to_its_folder() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(&fs, Utf8Path::new("p"), &options("B")).unwrap();
    // The file of Windows says Linux.
    fs.seed(
        "p/B/Build/Windows/Build.toml",
        "platform = \"Linux\"\ntarget_triple = \"x\"\noptimization = \"debug\"\noutput_dir = \"dist\"\n",
    );
    assert!(matches!(
        project.load_build_config(&fs, Platform::Windows),
        Err(ProjectError::InvalidField {
            field: "platform",
            ..
        })
    ));
}

#[test]
fn an_invalid_build_config_is_not_saved() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(&fs, Utf8Path::new("p"), &options("B")).unwrap();
    let before = text(&fs, "p/B/Build/Linux/Build.toml");
    let mut config = BuildConfig::defaults_for(Platform::Linux);
    config.output_dir = "../escape".into();
    assert!(project.save_build_config(&fs, &config).is_err());
    assert_eq!(text(&fs, "p/B/Build/Linux/Build.toml"), before);
}

// -- settings ---------------------------------------------------------------------------------------------

#[test]
fn settings_load_and_save() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(&fs, Utf8Path::new("p"), &options("S")).unwrap();
    let settings = ProjectSettings {
        startup_scene: Some("Scenes/Main.scene".into()),
        default_platform: Some(Platform::Linux),
        packages: vec!["core-ui".into()],
    };
    project.save_settings(&fs, &settings).unwrap();
    assert_eq!(project.settings_path(), "p/S/Config/Project.json");
    assert_eq!(project.load_settings(&fs).unwrap().settings, settings);
}

#[test]
fn a_project_without_a_settings_file_has_the_defaults() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(&fs, Utf8Path::new("p"), &options("S")).unwrap();
    fs.remove_file(&project.settings_path()).unwrap();
    let read = project.load_settings(&fs).unwrap();
    assert!(!read.exists);
    assert_eq!(read.settings, ProjectSettings::default());
}

#[test]
fn invalid_settings_are_not_saved() {
    let fs = MemoryFileSystem::new();
    let project = Project::create(&fs, Utf8Path::new("p"), &options("S")).unwrap();
    let before = text(&fs, "p/S/Config/Project.json");
    let bad = ProjectSettings {
        startup_scene: Some("../up".into()),
        ..ProjectSettings::default()
    };
    assert!(project.save_settings(&fs, &bad).is_err());
    assert_eq!(text(&fs, "p/S/Config/Project.json"), before);
}

// -- the real disk ----------------------------------------------------------------------------------------

#[test]
#[cfg_attr(miri, ignore = "uses the real disk, which Miri's isolation forbids")]
fn creates_a_project_on_the_real_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let base = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).unwrap();
    let project = Project::create(
        &OsFileSystem,
        &base,
        &options("Real")
            .with_author("Ada")
            .with_description("On disk"),
    )
    .unwrap();

    let root = base.join("Real");
    assert_eq!(project.root_dir(), root);
    for layout in &ROOT_LAYOUT {
        assert!(root.join(layout.dir_name).is_dir(), "{}", layout.dir_name);
    }
    assert!(root.join("Build/macOS/Build.toml").is_file());
    assert!(root.join("Build/iOS/dist").is_dir());
    assert!(
        std::fs::read_to_string(root.join(".gitignore"))
            .unwrap()
            .contains("/Cache/")
    );
    assert!(
        std::fs::read_to_string(root.join("README.md"))
            .unwrap()
            .contains("On disk")
    );

    let reopened = Project::open(
        &OsFileSystem,
        &root,
        &OpenOptions::default()
            .with_engine_version(V010)
            .with_strict_layout(true),
    )
    .unwrap();
    assert_eq!(reopened.manifest(), project.manifest());
    assert_eq!(reopened.build_platforms(&OsFileSystem).len(), 5);

    // The same name again is refused.
    assert!(matches!(
        Project::create(&OsFileSystem, &base, &options("Real")),
        Err(ProjectError::DirectoryNotEmpty(_))
    ));
}
