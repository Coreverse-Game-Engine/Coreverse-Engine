//! `MemoryFileSystem::remove_dir_all` removes a folder and what is inside it, and nothing else.

use camino::{Utf8Path, Utf8PathBuf};
use fs::{FileSystem, MemoryFileSystem};

#[test]
fn removes_the_folder_and_everything_inside_it() {
    let fs = MemoryFileSystem::new();
    fs.seed("a/b/c.txt", "c");
    fs.seed("a/b/deeper/d.txt", "d");
    fs.create_dir_all(Utf8Path::new("a/b/empty")).unwrap();

    fs.remove_dir_all(Utf8Path::new("a/b")).unwrap();

    for gone in [
        "a/b",
        "a/b/c.txt",
        "a/b/deeper",
        "a/b/deeper/d.txt",
        "a/b/empty",
    ] {
        assert!(!fs.exists(Utf8Path::new(gone)), "{gone} is still there");
    }
    assert!(fs.exists(Utf8Path::new("a")), "the parent stays");
}

#[test]
fn leaves_siblings_that_only_share_a_text_prefix() {
    let fs = MemoryFileSystem::new();
    fs.seed("a/b/inside.txt", "x");
    fs.seed("a/bc/outside.txt", "y");
    fs.seed("a/b.txt", "z");

    fs.remove_dir_all(Utf8Path::new("a/b")).unwrap();

    assert!(fs.exists(Utf8Path::new("a/bc/outside.txt")));
    assert!(fs.exists(Utf8Path::new("a/b.txt")));
    assert!(!fs.exists(Utf8Path::new("a/b/inside.txt")));
}

#[test]
fn does_not_care_whether_a_path_was_built_with_join_or_typed() {
    // On Windows `join` writes a backslash and a typed path has a slash; both name the same folder.
    let fs = MemoryFileSystem::new();
    let built = Utf8PathBuf::from("games").join("Game");
    fs.seed(built.join("Assets").join("hello.txt"), "hi");
    fs.create_dir_all(&built.join("Logs")).unwrap();

    fs.remove_dir_all(Utf8Path::new("games/Game")).unwrap();

    assert!(!fs.exists(&built));
    assert!(!fs.exists(&built.join("Assets").join("hello.txt")));
    assert!(!fs.exists(&built.join("Logs")));
}

#[test]
fn removing_a_folder_that_is_not_there_is_fine() {
    let fs = MemoryFileSystem::new();
    fs.remove_dir_all(Utf8Path::new("nothing/here")).unwrap();
}
