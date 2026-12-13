//! The `project-generator` command.
use std::process::Command;

use camino::Utf8Path;
use fs::OsFileSystem;
use project_system::{OpenOptions, Platform, Project};

fn tool() -> Command {
    Command::new(env!("CARGO_BIN_EXE_project-generator"))
}

#[test]
fn new_creates_a_project() {
    let tmp = tempfile::tempdir().unwrap();
    let base = Utf8Path::from_path(tmp.path()).unwrap();
    let output = tool()
        .args([
            "new",
            "Cli Game",
            "--parent",
            base.as_str(),
            "--author",
            "Ada",
        ])
        .args([
            "--description",
            "From the command line",
            "--platform",
            "linux",
            "--platform",
            "macOS",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.starts_with("created ") && stdout.contains("Cli Game"),
        "{stdout}"
    );

    let project = Project::open(
        &OsFileSystem,
        &base.join("Cli Game"),
        &OpenOptions::default(),
    )
    .unwrap();
    assert_eq!(project.manifest().author(), Some("Ada"));
    assert_eq!(project.manifest().description(), "From the command line");
    assert_eq!(
        project.build_platforms(&OsFileSystem),
        [Platform::Linux, Platform::MacOS]
    );
}

#[test]
fn errors_are_printed_and_fail() {
    let tmp = tempfile::tempdir().unwrap();
    let base = Utf8Path::from_path(tmp.path()).unwrap();
    let output = tool()
        .args(["new", "bad/name", "--parent", base.as_str()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("bad/name") && stderr.contains("name"),
        "{stderr}"
    );

    let output = tool()
        .args(["new", "X", "--parent", base.as_str(), "--platform", "beos"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("beos"));
}
