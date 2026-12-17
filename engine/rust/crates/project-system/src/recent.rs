//! The list of recently opened projects (P7).
//!
//! ```json
//! {
//!   "format_version": 1,
//!   "projects": [
//!     {
//!       "id": "67e55044-10b1-426f-9247-bb680e5fe0c8",
//!       "name": "My Game",
//!       "path": "/home/ada/games/My Game",
//!       "last_opened": "2026-12-12T09:30:00Z"
//!     }
//!   ]
//! }
//! ```
//!
//! The newest entry is first. The file is plain versioned JSON, written the way the manifest is, so another program
//! (the launcher) can read and write the same file: **the format above is the contract**, and
//! [`RECENT_PROJECTS_FILE_NAME`] is its name. With the feature `user-dirs`,
//! `default_recent_projects_path` says where it lives for the current user.
//!
//! The list is user data that people edit and that outlives engine versions, so reading is forgiving: an entry
//! that is not valid is *skipped and reported* ([`RecentRead::warnings`]) instead of failing the whole file; only
//! an unreadable file, a newer format version or a missing `format_version` is an error. Entries are matched by
//! project id **or** folder: opening a project again moves its entry to the front instead of adding another.

use camino::{Utf8Path, Utf8PathBuf};
use fs::FileSystem;
use reflection::{Reflect, TypeRegistry};
use serialization::migrate::Migrations;

use crate::clock::now_rfc3339;
use crate::document::{self, FileWarning};
use crate::error::{ProjectError, ProjectResult};
use crate::manifest::{ProjectId, normalize_created_at, validate_name};
use crate::project::Project;
use crate::textio::{read_small_text, write_text};

/// The name of the file.
pub const RECENT_PROJECTS_FILE_NAME: &str = "recent-projects.json";

/// The newest format version of the file this program reads and the one it writes.
pub const CURRENT_RECENT_VERSION: u32 = 1;

/// The number of entries a new list keeps.
pub const DEFAULT_MAX_RECENT: usize = 20;

/// The most entries a list can be told to keep (and the most a file may hold).
pub const MAX_RECENT_LIMIT: usize = 200;

/// The longest folder path of an entry, in characters.
const MAX_PATH_LEN: usize = 4096;

const TYPE_PATH: &str = "project_system::RecentFile";

#[derive(Reflect, Debug, Clone, PartialEq)]
#[reflect(name = "project_system::RecentEntryFile")]
struct RecentEntryFile {
    id: String,
    name: String,
    path: String,
    #[reflect(default)]
    last_opened: String,
}

#[derive(Reflect, Debug, Clone, PartialEq)]
#[reflect(name = "project_system::RecentFile")]
struct RecentFile {
    format_version: u32,
    #[reflect(default)]
    projects: Vec<RecentEntryFile>,
}

fn migrations() -> Migrations {
    Migrations::new()
}

fn registry() -> TypeRegistry {
    let mut registry = TypeRegistry::new();
    registry
        .register::<RecentEntryFile>()
        .and_then(|()| registry.register::<RecentFile>())
        .expect("the recent projects types are plain structs and always register");
    registry
}

/// One entry of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RecentProject {
    /// The id of the project.
    pub id: ProjectId,
    /// Its name when it was last opened.
    pub name: String,
    /// Its folder, as it was opened. Open projects by an absolute path if the list is to be read from another
    /// working directory (the launcher).
    pub path: Utf8PathBuf,
    /// When it was last opened (RFC 3339), if known.
    pub last_opened: Option<String>,
}

impl RecentProject {
    fn from_file(entry: RecentEntryFile) -> ProjectResult<Self> {
        let id = ProjectId::parse(&entry.id)?;
        validate_name(&entry.name)?;
        let path = entry.path.trim();
        if path.is_empty()
            || path.chars().count() > MAX_PATH_LEN
            || path.chars().any(char::is_control)
        {
            return Err(ProjectError::field(
                "path",
                "the folder is empty, too long or has a control character",
            ));
        }
        Ok(Self {
            id,
            name: entry.name,
            path: Utf8PathBuf::from(path),
            last_opened: normalize_created_at(&entry.last_opened)
                .map_err(|_| ProjectError::field("last_opened", "not an RFC 3339 timestamp"))?,
        })
    }

    fn to_file(&self) -> RecentEntryFile {
        RecentEntryFile {
            id: self.id.to_string(),
            name: self.name.clone(),
            path: self.path.to_string(),
            last_opened: self.last_opened.clone().unwrap_or_default(),
        }
    }
}

/// The list of recent projects, newest first.
///
/// ```
/// use project_system::RecentProjects;
///
/// let recents = RecentProjects::new();
/// assert!(recents.is_empty());
/// assert_eq!(recents.max(), 20);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentProjects {
    entries: Vec<RecentProject>,
    max: usize,
}

impl Default for RecentProjects {
    fn default() -> Self {
        Self::new()
    }
}

impl RecentProjects {
    /// An empty list that keeps [`DEFAULT_MAX_RECENT`] entries.
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            max: DEFAULT_MAX_RECENT,
        }
    }

    /// The same list keeping at most `max` entries (at least 1, at most [`MAX_RECENT_LIMIT`]); too many entries are
    /// dropped from the end.
    #[must_use]
    pub fn with_max(mut self, max: usize) -> Self {
        self.max = max.clamp(1, MAX_RECENT_LIMIT);
        self.entries.truncate(self.max);
        self
    }

    /// How many entries the list keeps.
    pub const fn max(&self) -> usize {
        self.max
    }

    /// The entries, newest first.
    pub fn entries(&self) -> &[RecentProject] {
        &self.entries
    }

    /// How many entries there are.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the list is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entry of a project, if it is in the list.
    pub fn get(&self, id: ProjectId) -> Option<&RecentProject> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// Puts a project at the front of the list: an older entry of the same project (same id **or** same folder) is
    /// replaced, and the list is cut to [`max`](RecentProjects::max). `when` is the time it was opened as an RFC 3339
    /// timestamp; `None` is now.
    pub fn record(&mut self, project: &Project, when: Option<&str>) {
        let entry = RecentProject {
            id: project.manifest().id(),
            name: project.manifest().name().to_owned(),
            path: project.root_dir().to_path_buf(),
            last_opened: match when {
                Some(text) => normalize_created_at(text).ok().flatten(),
                None => normalize_created_at(&now_rfc3339()).ok().flatten(),
            },
        };
        self.entries
            .retain(|old| old.id != entry.id && old.path != entry.path);
        self.entries.insert(0, entry);
        self.entries.truncate(self.max);
    }

    /// Takes a project out of the list. Returns whether it was there.
    pub fn remove(&mut self, id: ProjectId) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.id != id);
        self.entries.len() != before
    }

    /// Empties the list.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Takes out the entries whose folder is no longer a folder on `fs` and returns them.
    pub fn prune_missing(&mut self, fs: &dyn FileSystem) -> Vec<RecentProject> {
        let (kept, removed): (Vec<_>, Vec<_>) = std::mem::take(&mut self.entries)
            .into_iter()
            .partition(|entry| fs.metadata(&entry.path).is_ok_and(|meta| meta.is_dir));
        self.entries = kept;
        removed
    }
}

/// A list that was read, with what the reader had to do for it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RecentRead {
    /// The list.
    pub recents: RecentProjects,
    /// Whether the file exists. If not, the list is empty.
    pub exists: bool,
    /// The format version the file was written at.
    pub stored_version: u32,
    /// The format version this program reads and writes ([`CURRENT_RECENT_VERSION`]).
    pub current_version: u32,
    /// What the reader worked around, including every entry that was skipped and why.
    pub warnings: Vec<FileWarning>,
}

/// Writes a list as the text of a recent projects file (pretty JSON, a line break at the end).
///
/// # Errors
///
/// [`ProjectError::Write`] if the writer refuses the data (it cannot happen for a valid list).
pub fn recents_to_string(recents: &RecentProjects) -> ProjectResult<String> {
    let file = RecentFile {
        format_version: CURRENT_RECENT_VERSION,
        projects: recents.entries.iter().map(RecentProject::to_file).collect(),
    };
    document::write_versioned(&file, &registry(), None)
}

/// Reads the text of a recent projects file; `origin` is the path of the file, used in errors only.
///
/// # Errors
///
/// [`ProjectError::Read`], [`ProjectError::MissingFormatVersion`] and [`ProjectError::UnsupportedFormatVersion`], as
/// for the manifest. Invalid *entries* are not errors; they are skipped and reported.
pub fn recents_from_str(text: &str, origin: &Utf8Path) -> ProjectResult<RecentRead> {
    let read = document::read_versioned::<RecentFile>(
        text,
        origin,
        TYPE_PATH,
        &migrations(),
        &registry(),
    )?;
    let mut warnings = read.warnings;
    let mut entries: Vec<RecentProject> = Vec::new();
    for (index, entry) in read.value.projects.into_iter().enumerate() {
        match RecentProject::from_file(entry) {
            Ok(entry) => {
                if !entries
                    .iter()
                    .any(|e| e.id == entry.id || e.path == entry.path)
                {
                    entries.push(entry);
                }
            }
            Err(err) => warnings.push(FileWarning::Other(format!(
                "recent project {} was skipped: {err}",
                index + 1
            ))),
        }
    }
    if entries.len() > MAX_RECENT_LIMIT {
        warnings.push(FileWarning::Other(format!(
            "only the first {MAX_RECENT_LIMIT} recent projects were kept"
        )));
        entries.truncate(MAX_RECENT_LIMIT);
    }
    let mut recents = RecentProjects::new();
    recents.entries = entries;
    Ok(RecentRead {
        recents,
        exists: true,
        stored_version: read.stored_version,
        current_version: read.current_version,
        warnings,
    })
}

/// Reads the recent projects file at `path`. A file that does not exist gives an empty list.
///
/// # Errors
///
/// [`ProjectError::Io`], [`ProjectError::FileTooLarge`], [`ProjectError::FileNotUtf8`] and the errors of
/// [`recents_from_str`].
pub fn read_recents(fs: &dyn FileSystem, path: &Utf8Path) -> ProjectResult<RecentRead> {
    if !fs.exists(path) {
        return Ok(RecentRead {
            recents: RecentProjects::new(),
            exists: false,
            stored_version: CURRENT_RECENT_VERSION,
            current_version: CURRENT_RECENT_VERSION,
            warnings: Vec::new(),
        });
    }
    recents_from_str(&read_small_text(fs, path)?, path)
}

/// Writes the list to `path`, replacing the file that is there and creating the folders on the way.
///
/// # Errors
///
/// [`ProjectError::Write`] and [`ProjectError::Io`].
pub fn write_recents(
    fs: &dyn FileSystem,
    path: &Utf8Path,
    recents: &RecentProjects,
) -> ProjectResult<()> {
    write_text(fs, path, &recents_to_string(recents)?)
}

/// The name of the application whose folder holds the list, so that the editor, the launcher and the tools of one
/// user share one file.
#[cfg(feature = "user-dirs")]
pub const RECENT_PROJECTS_APP: &str = "projects";

/// Where the recent projects file of the current user lives: `<user config folder of Coreverse>/projects/`
/// plus [`RECENT_PROJECTS_FILE_NAME`] (computed, nothing is created). Feature `user-dirs`.
///
/// # Errors
///
/// [`ProjectError::UserDirs`] on platforms without standard folders (Android, iOS) or when the system cannot say.
#[cfg(feature = "user-dirs")]
pub fn default_recent_projects_path() -> ProjectResult<Utf8PathBuf> {
    let dirs =
        platform::paths::AppDirs::new(RECENT_PROJECTS_APP).map_err(ProjectError::UserDirs)?;
    Ok(dirs
        .config()
        .map_err(ProjectError::UserDirs)?
        .join(RECENT_PROJECTS_FILE_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::create::CreateOptions;
    use ccore::Version;
    use fs::MemoryFileSystem;

    const ID1: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";

    fn origin() -> Utf8PathBuf {
        "recent-projects.json".into()
    }

    fn project(fs: &MemoryFileSystem, parent: &str, name: &str) -> Project {
        Project::create(
            fs,
            Utf8Path::new(parent),
            &CreateOptions::new(name)
                .with_engine_version(Version::new(0, 1, 0))
                .with_created_at("2026-12-12T09:30:00Z"),
        )
        .unwrap()
    }

    #[test]
    fn the_registry_and_the_version_agree() {
        assert!(registry().get_by_path(TYPE_PATH).is_some());
        assert_eq!(
            migrations().current_version(TYPE_PATH),
            CURRENT_RECENT_VERSION
        );
    }

    #[test]
    fn the_newest_project_is_first_and_a_project_is_there_once() {
        let fs = MemoryFileSystem::new();
        let a = project(&fs, "g", "A");
        let b = project(&fs, "g", "B");
        let c = project(&fs, "g", "C");
        let mut recents = RecentProjects::new();
        recents.record(&a, Some("2026-01-01T00:00:00Z"));
        recents.record(&b, Some("2026-01-02T00:00:00Z"));
        recents.record(&c, Some("2026-01-03T00:00:00Z"));
        let names: Vec<_> = recents.entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["C", "B", "A"]);

        // Opening A again moves it to the front and updates the time.
        recents.record(&a, Some("2026-01-04T00:00:00Z"));
        let names: Vec<_> = recents.entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["A", "C", "B"]);
        assert_eq!(recents.len(), 3);
        assert_eq!(
            recents
                .get(a.manifest().id())
                .unwrap()
                .last_opened
                .as_deref(),
            Some("2026-01-04T00:00:00Z")
        );
    }

    #[test]
    fn a_copied_folder_with_the_same_id_or_a_new_project_in_the_same_folder_replaces_the_entry() {
        let fs = MemoryFileSystem::new();
        let a = project(&fs, "g", "A");
        let mut recents = RecentProjects::new();
        recents.record(&a, Some("2026-01-01T00:00:00Z"));
        // The same folder with another identity (the folder was re-created).
        fs.remove_dir_all(Utf8Path::new("g/A")).unwrap();
        let again = project(&fs, "g", "A");
        assert_ne!(again.manifest().id(), a.manifest().id());
        recents.record(&again, Some("2026-01-02T00:00:00Z"));
        assert_eq!(recents.len(), 1);
        assert_eq!(recents.entries()[0].id, again.manifest().id());
    }

    #[test]
    fn the_list_is_cut_to_its_maximum() {
        let fs = MemoryFileSystem::new();
        let mut recents = RecentProjects::new().with_max(2);
        for name in ["A", "B", "C"] {
            recents.record(&project(&fs, "g", name), Some("2026-01-01T00:00:00Z"));
        }
        let names: Vec<_> = recents.entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["C", "B"]);
        assert_eq!(RecentProjects::new().with_max(0).max(), 1);
        assert_eq!(
            RecentProjects::new().with_max(10_000).max(),
            MAX_RECENT_LIMIT
        );
        assert_eq!(recents.clone().with_max(1).len(), 1);
    }

    #[test]
    fn remove_clear_and_prune() {
        let fs = MemoryFileSystem::new();
        let a = project(&fs, "g", "A");
        let b = project(&fs, "g", "B");
        let c = project(&fs, "g", "C");
        let mut recents = RecentProjects::new();
        for p in [&a, &b, &c] {
            recents.record(p, Some("2026-01-01T00:00:00Z"));
        }
        assert!(recents.remove(b.manifest().id()));
        assert!(!recents.remove(b.manifest().id()));
        assert_eq!(recents.len(), 2);

        // A folder that is gone, and one that became a file, are pruned.
        fs.remove_dir_all(Utf8Path::new("g/A")).unwrap();
        let removed = recents.prune_missing(&fs);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].name, "A");
        assert_eq!(recents.entries()[0].name, "C");

        recents.clear();
        assert!(recents.is_empty());
    }

    #[test]
    fn a_bad_time_is_not_recorded() {
        let fs = MemoryFileSystem::new();
        let mut recents = RecentProjects::new();
        recents.record(&project(&fs, "g", "A"), Some("yesterday"));
        assert_eq!(recents.entries()[0].last_opened, None);
    }

    #[test]
    fn writes_the_documented_shape_and_reads_it_back() {
        let fs = MemoryFileSystem::new();
        let a = project(&fs, "", "My Game");
        let mut recents = RecentProjects::new();
        recents.record(&a, Some("2026-12-12T09:30:00Z"));
        let text = recents_to_string(&recents).unwrap();
        let expected = format!(
            "{{\n  \"format_version\": 1,\n  \"projects\": [\n    {{\n      \"id\": \"{}\",\n      \"name\": \"My Game\",\n      \"path\": \"My Game\",\n      \"last_opened\": \"2026-12-12T09:30:00Z\"\n    }}\n  ]\n}}\n",
            a.manifest().id()
        );
        assert_eq!(text, expected);
        let read = recents_from_str(&text, &origin()).unwrap();
        assert!(read.warnings.is_empty());
        assert_eq!(read.recents, recents);
    }

    #[test]
    fn an_empty_list_round_trips() {
        let text = recents_to_string(&RecentProjects::new()).unwrap();
        let read = recents_from_str(&text, &origin()).unwrap();
        assert!(read.recents.is_empty());
    }

    #[test]
    fn invalid_entries_are_skipped_and_reported() {
        let text = format!(
            r#"{{"format_version": 1, "projects": [
                {{"id": "{ID1}", "name": "Good", "path": "/g/Good", "last_opened": "2026-12-12T09:30:00Z"}},
                {{"id": "nope", "name": "BadId", "path": "/g/x"}},
                {{"id": "{ID1}", "name": "SameId", "path": "/g/other"}},
                {{"id": "11111111-1111-4111-8111-111111111111", "name": "a/b", "path": "/g/y"}},
                {{"id": "22222222-2222-4222-8222-222222222222", "name": "NoPath", "path": ""}},
                {{"id": "33333333-3333-4333-8333-333333333333", "name": "BadTime", "path": "/g/z", "last_opened": "never"}},
                {{"id": "44444444-4444-4444-8444-444444444444", "name": "Second", "path": "/g/Second"}}
            ]}}"#
        );
        let read = recents_from_str(&text, &origin()).unwrap();
        let names: Vec<_> = read
            .recents
            .entries()
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(names, ["Good", "Second"]);
        // Four invalid entries (the duplicate id is dropped quietly, it is not invalid).
        assert_eq!(read.warnings.len(), 4, "{:?}", read.warnings);
        assert!(read.warnings[0].to_string().contains("recent project 2"));
    }

    #[test]
    fn the_file_itself_must_be_valid() {
        assert!(matches!(
            recents_from_str("{\"format_version\": 2}", &origin()),
            Err(ProjectError::UnsupportedFormatVersion { .. })
        ));
        assert!(matches!(
            recents_from_str("{}", &origin()),
            Err(ProjectError::MissingFormatVersion(_))
        ));
        assert!(recents_from_str("[1,2", &origin()).is_err());
        // `projects` is optional.
        assert!(
            recents_from_str("{\"format_version\": 1}", &origin())
                .unwrap()
                .recents
                .is_empty()
        );
    }

    #[test]
    fn file_system_round_trip_and_an_empty_list_for_a_missing_file() {
        let fs = MemoryFileSystem::new();
        let path = Utf8PathBuf::from("cfg/projects/recent-projects.json");
        let missing = read_recents(&fs, &path).unwrap();
        assert!(!missing.exists && missing.recents.is_empty());

        let mut recents = RecentProjects::new();
        recents.record(&project(&fs, "g", "A"), Some("2026-01-01T00:00:00Z"));
        write_recents(&fs, &path, &recents).unwrap();
        let read = read_recents(&fs, &path).unwrap();
        assert!(read.exists);
        assert_eq!(read.recents, recents);
    }

    #[cfg(feature = "user-dirs")]
    #[test]
    #[cfg_attr(miri, ignore = "asks the operating system for the user folders")]
    fn the_default_path_is_in_the_users_config_folder() {
        if let Ok(path) = default_recent_projects_path() {
            assert!(path.is_absolute(), "{path}");
            assert_eq!(path.file_name(), Some(RECENT_PROJECTS_FILE_NAME));
            assert!(path.as_str().to_lowercase().contains("coreverse"), "{path}");
        }
    }
}
