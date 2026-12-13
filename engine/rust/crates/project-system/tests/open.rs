//! Opening projects on a real disk and in memory.

use camino::{Utf8Path, Utf8PathBuf};
use ccore::Version;
use fs::{FileSystem, MemoryFileSystem, OsFileSystem};
use project_system::{
    OpenOptions, OpenWarning, Project, ProjectError, ProjectManifest, ROOT_LAYOUT, RootState,
    find_manifest, write_manifest,
};
use root::Root;

const V010: Version = Version::new(0, 1, 0);

/// What `project-generator` writes today.
const GENERATOR_OUTPUT: &str = r#"{
  "format_version": 1,
  "id": "67e55044-10b1-426f-9247-bb680e5fe0c8",
  "name": "Generated",
  "engine_version": "0.1.0",
  "author": null,
  "created_at": "2026-12-12T09:30:00.123456789Z"
}"#;

fn options() -> OpenOptions {
    OpenOptions::default().with_engine_version(V010)
}

fn utf8(path: &std::path::Path) -> Utf8PathBuf {
    Utf8PathBuf::from_path_buf(path.to_path_buf()).expect("the temp dir is UTF-8")
}

/// A project folder with a manifest and all nine folders, in memory.
fn full_project(fs: &MemoryFileSystem, dir: &str, name: &str) -> Utf8PathBuf {
    let dir = Utf8PathBuf::from(dir);
    let manifest = ProjectManifest::new(name, V010).unwrap();
    write_manifest(fs, &dir.join(manifest.file_name()), &manifest).unwrap();
    for layout in &ROOT_LAYOUT {
        fs.create_dir_all(&dir.join(layout.dir_name)).unwrap();
    }
    dir
}

#[test]
fn opens_a_complete_project_by_folder() {
    let fs = MemoryFileSystem::new();
    let dir = full_project(&fs, "games/Game", "Game");
    let project = Project::open(&fs, &dir, &options()).unwrap();

    assert_eq!(project.root_dir(), dir);
    assert_eq!(project.manifest_path(), dir.join("Game.coreproject"));
    assert_eq!(project.manifest().name(), "Game");
    assert!(project.report().is_clean(), "{:?}", project.report());
    assert!(!project.report().engine_older);
    assert_eq!(project.report().stored_format_version, 1);
    assert_eq!(project.report().roots.len(), ROOT_LAYOUT.len());
    assert!(
        project
            .report()
            .roots
            .iter()
            .all(|status| status.state == RootState::Present)
    );
    assert_eq!(project.root_path(Root::Assets), dir.join("Assets"));
}

#[test]
fn opens_a_project_by_its_manifest_file() {
    let fs = MemoryFileSystem::new();
    let dir = full_project(&fs, "games/Game", "Game");
    let project = Project::open(&fs, &dir.join("Game.coreproject"), &options()).unwrap();
    assert_eq!(project.root_dir(), dir);
    assert_eq!(project.manifest().name(), "Game");
}

#[test]
fn a_bare_manifest_file_name_means_the_current_folder() {
    let fs = MemoryFileSystem::new();
    let manifest = ProjectManifest::new("Here", V010).unwrap();
    write_manifest(&fs, Utf8Path::new("Here.coreproject"), &manifest).unwrap();
    let project = Project::open(&fs, Utf8Path::new("Here.coreproject"), &options()).unwrap();
    assert_eq!(project.root_dir(), ".");
    assert_eq!(project.root_path(Root::Assets), "./Assets");
}

#[test]
fn the_extension_is_case_insensitive() {
    let fs = MemoryFileSystem::new();
    fs.seed("p/Game.COREPROJECT", GENERATOR_OUTPUT);
    let project = Project::open(&fs, Utf8Path::new("p"), &options()).unwrap();
    assert_eq!(project.manifest().name(), "Generated");
}

#[test]
fn reads_a_manifest_that_project_generator_wrote() {
    let fs = MemoryFileSystem::new();
    fs.seed("p/Generated.coreproject", GENERATOR_OUTPUT);
    let project = Project::open(&fs, Utf8Path::new("p"), &options()).unwrap();
    assert_eq!(project.manifest().name(), "Generated");
    assert_eq!(project.manifest().author(), None);
}

// -- finding the manifest --------------------------------------------------------------------------------

#[test]
fn a_folder_without_a_manifest_is_not_a_project() {
    let fs = MemoryFileSystem::new();
    fs.seed("p/readme.md", "hello");
    assert!(matches!(
        Project::open(&fs, Utf8Path::new("p"), &options()),
        Err(ProjectError::ManifestNotFound(dir)) if dir == "p"
    ));
}

#[test]
fn two_manifests_are_ambiguous() {
    let fs = MemoryFileSystem::new();
    fs.seed("p/B.coreproject", GENERATOR_OUTPUT);
    fs.seed("p/A.coreproject", GENERATOR_OUTPUT);
    match Project::open(&fs, Utf8Path::new("p"), &options()) {
        Err(ProjectError::MultipleManifests { dir, found }) => {
            assert_eq!(dir, "p");
            assert_eq!(found, ["A.coreproject", "B.coreproject"]);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn hidden_files_and_folders_do_not_count_as_manifests() {
    let fs = MemoryFileSystem::new();
    fs.seed("p/Game.coreproject", GENERATOR_OUTPUT);
    // macOS leaves these next to files on other file systems.
    fs.seed("p/._Game.coreproject", [0u8, 5, 22]);
    // A folder that merely ends in the extension.
    fs.create_dir_all(Utf8Path::new("p/Archive.coreproject"))
        .unwrap();
    let found = find_manifest(&fs, Utf8Path::new("p")).unwrap();
    assert_eq!(found, "p/Game.coreproject");
}

#[test]
fn a_file_that_is_not_a_manifest_is_not_a_project() {
    let fs = MemoryFileSystem::new();
    fs.seed("p/notes.txt", "x");
    assert!(matches!(
        Project::open(&fs, Utf8Path::new("p/notes.txt"), &options()),
        Err(ProjectError::NotAProject(_))
    ));
}

#[test]
fn a_path_that_does_not_exist_is_an_io_error() {
    let fs = MemoryFileSystem::new();
    match Project::open(&fs, Utf8Path::new("nowhere"), &options()) {
        Err(ProjectError::Io { source, .. }) => {
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_broken_manifest_is_reported_with_its_path() {
    let fs = MemoryFileSystem::new();
    fs.seed("p/Game.coreproject", "{ not json");
    match Project::open(&fs, Utf8Path::new("p"), &options()) {
        Err(ProjectError::Read { path, .. }) => assert_eq!(path, "p/Game.coreproject"),
        other => panic!("{other:?}"),
    }
}

// -- warnings ---------------------------------------------------------------------------------------------

#[test]
fn a_renamed_manifest_file_is_a_warning() {
    let fs = MemoryFileSystem::new();
    fs.seed("p/Renamed.coreproject", GENERATOR_OUTPUT);
    let project = Project::open(&fs, Utf8Path::new("p"), &options()).unwrap();
    assert!(
        project
            .report()
            .warnings
            .contains(&OpenWarning::NameDiffersFromFile {
                file_stem: "Renamed".into(),
                name: "Generated".into(),
            })
    );
    // The name in the manifest wins.
    assert_eq!(project.manifest().name(), "Generated");
}

#[test]
fn manifest_warnings_are_passed_on() {
    let fs = MemoryFileSystem::new();
    let text = GENERATOR_OUTPUT.replace("\"author\": null,", "\"author\": null, \"extra\": 1,");
    fs.seed("p/Generated.coreproject", text);
    let project = Project::open(&fs, Utf8Path::new("p"), &options()).unwrap();
    assert!(!project.report().is_clean());
    assert!(project.report().warnings.iter().any(|w| matches!(
        w,
        OpenWarning::Manifest(project_system::ManifestWarning::UnknownField { field }) if field == "extra"
    )));
}

#[test]
fn warnings_print_as_sentences() {
    let fs = MemoryFileSystem::new();
    fs.seed("p/Other.coreproject", GENERATOR_OUTPUT);
    let project = Project::open(&fs, Utf8Path::new("p"), &options()).unwrap();
    let text: Vec<String> = project
        .report()
        .warnings
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(
        text.iter()
            .any(|t| t.contains("`Other`") && t.contains("`Generated`"))
    );
    assert!(
        text.iter()
            .any(|t| t.contains("Assets") && t.contains("missing"))
    );
}

// -- the engine version -----------------------------------------------------------------------------------

fn project_for_engine(version: &str) -> MemoryFileSystem {
    let fs = MemoryFileSystem::new();
    fs.seed(
        "p/Generated.coreproject",
        GENERATOR_OUTPUT.replace(
            "\"engine_version\": \"0.1.0\"",
            &format!("\"engine_version\": \"{version}\""),
        ),
    );
    fs
}

#[test]
fn an_older_project_opens_and_says_so() {
    let fs = project_for_engine("0.1.0");
    let newer_engine = options().with_engine_version(Version::new(0, 3, 0));
    let project = Project::open(&fs, Utf8Path::new("p"), &newer_engine).unwrap();
    assert!(project.report().engine_older);
}

#[test]
fn a_newer_project_is_refused() {
    let fs = project_for_engine("0.2.0");
    match Project::open(&fs, Utf8Path::new("p"), &options()) {
        Err(ProjectError::ProjectNewerThanEngine { project, engine }) => {
            assert_eq!((project, engine), (Version::new(0, 2, 0), V010));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn another_major_version_is_refused_in_both_directions() {
    let fs = project_for_engine("2.0.0");
    assert!(matches!(
        Project::open(&fs, Utf8Path::new("p"), &options()),
        Err(ProjectError::EngineMajorMismatch { .. })
    ));
    let fs = project_for_engine("0.1.0");
    let engine_two = options().with_engine_version(Version::new(2, 0, 0));
    assert!(matches!(
        Project::open(&fs, Utf8Path::new("p"), &engine_two),
        Err(ProjectError::EngineMajorMismatch { .. })
    ));
}

#[test]
fn the_engine_check_can_be_turned_off() {
    let fs = project_for_engine("9.0.0");
    let unchecked = options().with_check_engine_version(false);
    let project = Project::open(&fs, Utf8Path::new("p"), &unchecked).unwrap();
    assert!(!project.report().engine_older);
    assert_eq!(project.manifest().engine_version(), Version::new(9, 0, 0));
}

// -- the layout -------------------------------------------------------------------------------------------

fn state_of(project: &Project, root: Root) -> RootState {
    project
        .report()
        .roots
        .iter()
        .find(|status| status.root == root)
        .unwrap()
        .state
}

#[test]
fn generated_folders_may_be_missing_without_a_warning() {
    // What a fresh clone looks like: only the folders in version control.
    let fs = MemoryFileSystem::new();
    let dir = full_project(&fs, "p", "Game");
    for gone in ["Build", "Cache", "Logs", "Temp"] {
        fs.remove_dir_all(&dir.join(gone)).unwrap();
    }
    let project = Project::open(&fs, &dir, &options()).unwrap();
    assert!(
        project.report().is_clean(),
        "{:?}",
        project.report().warnings
    );
    for root in [Root::Build, Root::Cache, Root::Logs, Root::Temp] {
        assert_eq!(state_of(&project, root), RootState::Missing);
    }
    assert_eq!(state_of(&project, Root::Assets), RootState::Present);
}

#[test]
fn a_missing_tracked_folder_is_a_warning() {
    let fs = MemoryFileSystem::new();
    let dir = full_project(&fs, "p", "Game");
    fs.remove_dir_all(&dir.join("Assets")).unwrap();
    let project = Project::open(&fs, &dir, &options()).unwrap();
    assert_eq!(
        project.report().warnings,
        [OpenWarning::MissingRoot {
            root: Root::Assets,
            path: dir.join("Assets"),
        }]
    );
    assert_eq!(state_of(&project, Root::Assets), RootState::Missing);
    assert!(
        !fs.exists(&dir.join("Assets")),
        "opening must not create folders by itself"
    );
}

#[test]
fn a_strict_layout_refuses_a_missing_tracked_folder() {
    let fs = MemoryFileSystem::new();
    let dir = full_project(&fs, "p", "Game");
    fs.remove_dir_all(&dir.join("Config")).unwrap();
    fs.remove_dir_all(&dir.join("Temp")).unwrap();
    match Project::open(&fs, &dir, &options().with_strict_layout(true)) {
        Err(ProjectError::MissingRoot { root, path }) => {
            assert_eq!(root, Root::Config);
            assert_eq!(path, dir.join("Config"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn missing_folders_can_be_created() {
    let fs = MemoryFileSystem::new();
    let manifest = ProjectManifest::new("Bare", V010).unwrap();
    write_manifest(&fs, Utf8Path::new("p/Bare.coreproject"), &manifest).unwrap();

    let project = Project::open(
        &fs,
        Utf8Path::new("p"),
        &options()
            .with_create_missing_roots(true)
            .with_strict_layout(true),
    )
    .unwrap();

    assert!(project.report().is_clean());
    for layout in &ROOT_LAYOUT {
        assert_eq!(state_of(&project, layout.root), RootState::Created);
        assert!(fs.exists(&project.root_path(layout.root)));
    }
    // A second open finds them all.
    let again = Project::open(&fs, Utf8Path::new("p"), &options()).unwrap();
    assert!(
        again
            .report()
            .roots
            .iter()
            .all(|s| s.state == RootState::Present)
    );
}

#[test]
fn a_file_where_a_folder_belongs_is_an_error() {
    let fs = MemoryFileSystem::new();
    let dir = full_project(&fs, "p", "Game");
    fs.remove_dir_all(&dir.join("Source")).unwrap();
    fs.seed(dir.join("Source"), "i am a file");
    match Project::open(&fs, &dir, &options()) {
        Err(ProjectError::RootNotADirectory { root, .. }) => assert_eq!(root, Root::Source),
        other => panic!("{other:?}"),
    }
}

// -- the real disk ----------------------------------------------------------------------------------------
//
// These tests are ignored under Miri: its isolation does not allow the real file system (`tempfile` already fails
// in `GetTempPathW`). Everything else in this file runs on the in-memory file system and is checked by Miri.

#[test]
#[cfg_attr(miri, ignore = "uses the real disk, which Miri's isolation forbids")]
fn opens_and_saves_on_the_real_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let base = utf8(tmp.path());
    let fs = OsFileSystem;

    let dir = base.join("Real Game");
    let manifest = ProjectManifest::new("Real Game", V010)
        .unwrap()
        .with_author("Ada")
        .unwrap();
    write_manifest(&fs, &dir.join("Real Game.coreproject"), &manifest).unwrap();

    let mut project = Project::open(&fs, &dir, &options().with_create_missing_roots(true)).unwrap();
    assert_eq!(project.manifest().author(), Some("Ada"));
    for layout in &ROOT_LAYOUT {
        assert!(dir.join(layout.dir_name).is_dir(), "{}", layout.dir_name);
    }

    // Change the manifest and save it; the file is replaced and nothing else is left in the folder.
    let changed = project
        .manifest()
        .clone()
        .with_description("saved from a test")
        .unwrap();
    *project.manifest_mut() = changed;
    project.save_manifest(&fs).unwrap();

    let reopened = Project::open(&fs, &dir, &options()).unwrap();
    assert_eq!(reopened.manifest().description(), "saved from a test");
    assert_eq!(reopened.manifest().id(), manifest.id());
    assert!(reopened.report().is_clean());

    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".coreproject") || name.contains("tmp"))
        .collect();
    files.sort();
    assert_eq!(files, ["Real Game.coreproject"]);
}

#[test]
#[cfg_attr(miri, ignore = "uses the real disk, which Miri's isolation forbids")]
fn a_relative_path_is_kept_as_given() {
    let tmp = tempfile::tempdir().unwrap();
    let base = utf8(tmp.path());
    let fs = OsFileSystem;
    let manifest = ProjectManifest::new("Rel", V010).unwrap();
    write_manifest(&fs, &base.join("Rel/Rel.coreproject"), &manifest).unwrap();

    let dir = base.join("Rel");
    let with_dots = dir.join("..").join("Rel");
    let project = Project::open(&fs, &with_dots, &options()).unwrap();
    assert_eq!(project.root_dir(), with_dots);
}

#[test]
#[cfg_attr(miri, ignore = "uses the real disk, which Miri's isolation forbids")]
fn a_symlink_that_is_a_folder_still_opens() {
    // Where the platform allows symbolic links at all.
    let tmp = tempfile::tempdir().unwrap();
    let base = utf8(tmp.path());
    let fs = OsFileSystem;
    let manifest = ProjectManifest::new("Linked", V010).unwrap();
    write_manifest(&fs, &base.join("Real/Linked.coreproject"), &manifest).unwrap();

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(base.join("Real"), base.join("Link")).unwrap();
        let project = Project::open(&fs, &base.join("Link"), &options()).unwrap();
        assert_eq!(project.manifest().name(), "Linked");
    }
}
