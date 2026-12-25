//! The generator's library interface: it makes projects that the project system opens.
use camino::Utf8Path;
use fs::OsFileSystem;
use project_generator as generator;
use project_system::{OpenOptions, Project};

/// The original test of the tool: a project is generated.
#[test]
fn test_project() {
    let temp_dir = tempfile::tempdir().unwrap();
    let temp_path = Utf8Path::from_path(temp_dir.path()).unwrap();

    let options = generator::ProjectOptions::new("MyProject")
        .with_description("A space adventure game")
        .with_author("Alex");

    generator::generate(temp_path, &options).unwrap();
}

#[test]
fn the_project_can_be_opened_and_says_what_was_asked() {
    let temp_dir = tempfile::tempdir().unwrap();
    let base = Utf8Path::from_path(temp_dir.path()).unwrap();
    let options = generator::ProjectOptions::new("Opened")
        .with_description("About it")
        .with_author("Alex")
        .with_platforms(vec![generator::Platform::Linux]);

    let root = generator::generate(base, &options).unwrap();
    assert_eq!(root, base.join("Opened"));

    let project = Project::open(
        &OsFileSystem,
        &root,
        &OpenOptions::default().with_strict_layout(true),
    )
    .unwrap();
    assert!(project.report().is_clean(), "{:?}", project.report());
    assert_eq!(project.manifest().description(), "About it");
    assert_eq!(project.manifest().author(), Some("Alex"));
    assert_eq!(
        project.build_platforms(&OsFileSystem),
        [generator::Platform::Linux]
    );
}

#[test]
fn an_engine_version_that_is_not_three_numbers_is_refused() {
    let temp_dir = tempfile::tempdir().unwrap();
    let base = Utf8Path::from_path(temp_dir.path()).unwrap();
    for bad in ["", "1", "1.2", "1.2.3.4", "a.b.c", "1.2.3-beta"] {
        let options = generator::ProjectOptions::new("V").with_engine_version(bad);
        assert!(
            matches!(
                generator::generate(base, &options),
                Err(generator::ProjectGeneratorError::InvalidEngineVersion(_))
            ),
            "{bad:?}"
        );
    }
    assert!(!base.join("V").exists());
}

#[test]
fn project_errors_come_through() {
    let temp_dir = tempfile::tempdir().unwrap();
    let base = Utf8Path::from_path(temp_dir.path()).unwrap();
    assert!(matches!(
        generator::generate(base, &generator::ProjectOptions::new("a/b")),
        Err(generator::ProjectGeneratorError::Project(_))
    ));
    generator::generate(base, &generator::ProjectOptions::new("Twice")).unwrap();
    assert!(matches!(
        generator::generate(base, &generator::ProjectOptions::new("Twice")),
        Err(generator::ProjectGeneratorError::Project(
            project_system::ProjectError::DirectoryNotEmpty(_)
        ))
    ));
    assert!(
        generator::generate(
            base,
            &generator::ProjectOptions::new("Twice").overwrite(true)
        )
        .is_ok()
    );
}
