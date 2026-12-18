# Project system

`engine/rust/crates/project-system` says what a Coreverse project is and opens one. It is built in milestones
(**P1 to P8**); this page describes all eight: the manifest model (**P1**), the `.coreproject` file with
versions and migrations (**P2**), opening a project folder (**P3**), creating a project (**P4**), the project
settings and per-platform build configurations (**P5**), starting the virtual file system for a project (**P6**, feature
`vfs`) and per-user settings, the list of recent projects and the project manager with its events (**P7**). The FFI
stable error codes with diagnostics, the FFI surface and the hardening tests (**P8**).

The crate uses `fs` (all file access goes through `fs::FileSystem`, so tests run in memory), `serialization` and
`reflection` (the file formats), `ccore` (`Version`), `root` (the `Root` enum), `camino`, `uuid`, `thiserror`, and for
P4/P5 `serde` and `toml` (the `Build.toml` files) and `time` (the creation time), and contains no `unsafe` code. The
`vfs`, `event` and `platform` crates are optional dependencies behind the features `vfs` (P6), `events` and `user-dirs` (P7); without a
feature nothing of its crate is linked.

## What a project is

A project is a folder with a manifest and nine sub-folders, one per `root::Root`:

```text
MyGame/
├── MyGame.coreproject     the manifest (JSON)
├── Assets/  Config/  Mods/  Packages/  Source/     kept in version control
└── Build/   Cache/   Logs/  Temp/                  generated, ignored by git
```

The folder names are the ones `project-generator` creates and `vfs` registers (`RootDescriptor::dev_path`).
`ROOT_LAYOUT` holds them with a flag `tracked`; `tests/layout_matches_vfs.rs` fails if the table and the registry of
`vfs` differ.

## P1: the manifest model

`ProjectManifest` is the *validated* identity of a project. Its fields are private, so a value of the type is always
valid; the `with_*` methods check what they are given.

| Field | Rules |
|:------|:------|
| `id` (`ProjectId`) | A UUID, written as lowercase hyphenated text. It stays the same when the project is renamed or moved. The nil UUID is refused. |
| `name` | Also the folder name and the stem of the manifest file, so it has to be a legal file name everywhere: not empty, at most 128 characters, no leading or trailing whitespace, no control characters, none of `/ \ : * ? " < > \|`, no leading or trailing dot, not a Windows device name (`CON`, `NUL`, `COM1`, ... with or without an extension). |
| `description` | At most 4096 characters, no control characters except line breaks and tabs. Empty by default. |
| `engine_version` | `ccore::Version`: `major.minor.patch`, numbers only (no pre-release suffix). |
| `author` | Optional, trimmed, at most 256 characters, no control characters. Only whitespace means no author. |
| `created_at` | Optional RFC 3339 timestamp (`2026-12-12T09:30:00Z`, fraction and offset allowed). |

## P2: the `.coreproject` file

```json
{
  "format_version": 1,
  "id": "67e55044-10b1-426f-9247-bb680e5fe0c8",
  "name": "My Game",
  "description": "",
  "engine_version": "0.1.0",
  "author": "Ada",
  "created_at": "2026-12-12T09:30:00Z"
}
```

Plain, pretty JSON, so it stays readable and diff-friendly and other tools (the launcher) can read it without the
engine. The files `project-generator` writes today are valid format version 1 (they have no `description`, which then
is empty).

* **Not an envelope.** The file is *not* wrapped in the versioned envelope of `serialization`. Its own
  `format_version` is the version, and the reader puts the envelope around the data in memory, so the migrations of
  `serialization` (functions from version *n* to *n + 1* on the `Value`) work for it. Today there are none, so the
  current version is 1; the crate has a test that migrates a made-up older shape to show how a step is added.
* **Newer files are refused** (`ProjectError::UnsupportedFormatVersion`), older ones migrated
  (`ManifestRead::was_migrated`), fields this program does not know are ignored and reported
  (`ManifestWarning::UnknownField`). A missing or malformed `format_version` is its own error.
* **Hostile files.** A file over 1 MiB (`MAX_MANIFEST_BYTES`) is not read; the JSON reader refuses duplicate keys and
  checks depth, lengths and the number of values (`Limits`, tightened for a manifest) before it builds anything.
  A UTF-8 byte order mark is accepted.
* **Wire type and domain type are separate.** A private struct (`ManifestFile`, `#[derive(Reflect)]`) is the shape
  of the file; `ProjectManifest::from_raw` turns it into the validated model. A file that is well formed but not a
  valid project fails with `ProjectError::InvalidField { field, reason }`.
* **Writing** is deterministic (fields in a fixed order, a line break at the end) and goes through
  `FileSystem::write_bytes`, which on the real disk is a temporary file renamed over the old one: a crash leaves the old
  manifest or the new one.

Functions: `manifest_to_string` / `manifest_from_str` (text), `read_manifest` / `write_manifest` (a `FileSystem`).

## P3: opening a project

```rust
let project = Project::open(&OsFileSystem, Utf8Path::new("games/MyGame"), &OpenOptions::default())?;
```

`Project::open` takes the project folder **or** its `.coreproject` file (what an "open project" dialog returns).

1. **Find the manifest** (`find_manifest`): the one `*.coreproject` file in the folder. None, or more than one, is an
   error. Names that start with a dot (macOS `._Game.coreproject`) and folders called `x.coreproject` do not count;
   the extension is compared without regard to case.
2. **Read it** (P2).
3. **Check the engine version.** A project made for an *older* engine of the same major version opens and
   `OpenReport::engine_older` says so (an upgrade is possible). A *newer* project (`ProjectNewerThanEngine`) or one of
   another *major* version (`EngineMajorMismatch`) is refused. `OpenOptions::check_engine_version = false` turns
   the refusals off; `OpenOptions::engine_version` sets the running engine (the version of the crate by default).
4. **Look at the nine folders** (`OpenReport::roots`: `Present`, `Missing` or `Created`). A folder that is a file is an
   error. A missing *tracked* folder is a warning (`OpenWarning::MissingRoot`), or an error with `strict_layout`. A
   missing generated folder (`Build`, `Cache`, `Logs`, `Temp`) is normal in a fresh clone and says nothing.
   `create_missing_roots` creates every missing folder.
5. **Collect warnings** (`OpenReport::warnings`): what the manifest reader worked around, and a manifest file whose
   name differs from the name in the manifest (`NameDiffersFromFile`; the name in the manifest wins).

The path is used **as given**: it is not made absolute and no symbolic link is resolved, so what a caller later gives
to the VFS is the same folder. `Project` is plain data (no file system inside). `manifest_mut` and `save_manifest`
change and write the manifest back.

Opening does not start the VFS. The manifest lives in the project folder, outside every root, and the VFS only
knows root-relative paths; and `VfsContext` can be initialised once per process, so starting it is a decision
for the milestone that connects the two (P6).

## P4: creating a project

```rust
let options = CreateOptions::new("My Game").with_author("Ada").with_platforms(vec![Platform::Linux]);
let project = Project::create(&OsFileSystem, Utf8Path::new("games"), &options)?;   // games/My Game/
```

`Project::create` is what `tools/project-generator` used to do by itself, now on any `FileSystem` and with every
step checked.

* **Everything is checked before anything is written.** The manifest (name, description, author, timestamp), the
  settings and every `Build.toml` are built and validated first; the place is inspected (`DirectoryNotEmpty` for a
  folder that exists, is not empty and `overwrite` is off; `NotADirectory` for a file in the way). A refusal leaves
  the file system untouched.
* **The order of writing** is: the nine folders, `Build/<Platform>/dist/` and `Build.toml` per platform, `.gitkeep`
  in the tracked folders, `.gitignore`, `README.md`, `Config/Project.json`, and **the manifest last**. The manifest
  is what makes a folder a project, so a creation that fails half way leaves a folder that is not a project, never
  a broken one (a test makes the manifest write fail and checks exactly that).
* **`overwrite`** allows a non-empty folder. Nothing is deleted; the files the scaffold writes are replaced (as the
  generator always did).
* **The result is opened** with `Project::open` (strict layout, no engine check, so a project may be made for any
  engine version), so a created project goes through the same code as every other.
* **The `description` of the options is now saved** in the manifest (the old generator only put it in the README),
  and the README is filled in one pass, so a description that contains `{{project_name}}` stays as written.
* The templates (`.gitignore`, `README.md`) moved to `project-system/src/templates/`.

### `tools/project-generator`

A thin crate now. It keeps `ProjectOptions` and `generate` (the engine version is still a string there) and adds the
command `project-generator new <NAME> [--parent DIR] [--description T] [--author A] [--engine-version V]
[--platform P]... [--overwrite]` (`clap`, `anyhow`). **Removed:** `CProjectManifest` (use `ProjectManifest`),
`BuildConfig::write` / `read` taking a path (they take a `FileSystem` now), and the `Json`, `Toml`, `TomlDe`,
`ManifestNotFound`, `DirectoryNotEmpty`, `InvalidName` and `Io` variants of `ProjectGeneratorError` (it is
`InvalidEngineVersion` and `Project(ProjectError)` now). Nothing else in the repository used them.

## P5: build configurations and settings

### `Build/<Platform>/Build.toml`

```toml
platform = "Windows"
target_triple = "x86_64-pc-windows-msvc"
optimization = "debug"        # debug | release | dist
output_dir = "dist"
# output_name = "MyGame"
```

* The shape is the one the generator always wrote; existing files read unchanged. TOML, because people edit these by
  hand. `Platform` is written as `Windows`, `Linux`, `MacOS`, `Android`, `IOS`; `macOS` and `iOS` are accepted too.
* **Validated when read and when written** (`BuildConfig::validate`): the target triple is 1 to 64 letters, digits,
  `_`, `-` or `.`; `output_dir` is relative, written with `/`, without empty parts, `.` or `..` (it cannot leave the
  `Build/<Platform>/` folder); `output_name` is a legal file name. The triple is **not** compared with the
  platform (a cross-compile is legitimate).
* Unknown fields are ignored and there is no `format_version` (the file did not have one). If the file ever changes
  shape, a version field is added the way the other files have it.
* `Project::build_platforms` lists the platforms that have a file, `load_build_config` reads one (and refuses a file
  that says another platform than its folder), `save_build_config` writes one and creates the folder.

### `Config/Project.json`

```json
{
  "format_version": 1,
  "startup_scene": "Scenes/Main.scene",
  "default_platform": "Linux",
  "packages": ["core-ui"]
}
```

Plain versioned JSON, read exactly like the manifest (the code is shared: version first, migrations, newer
versions refused, unknown fields reported, 1 MiB limit). A project without the file has the defaults
(`SettingsRead::exists` tells which); a new project gets the file with the defaults.

| Field | Rules |
|:------|:------|
| `startup_scene` | A path inside `Assets/` written with `/`: no empty parts, `.`, `..`, `\` or `:`, at most 512 characters. The project system does not check that the scene exists (the assets are not its business). |
| `default_platform` | The platform the editor builds and runs for when none is asked for. Written as the folder name, read without regard to case. |
| `packages` | Names of packages in `Packages/`; each a legal file name, none twice, at most 256. |

These are the settings that belong to **the project** and are the same for everyone who works on it. Settings of a
system (graphics, key bindings) and per-user settings are not in this file.

## P6: starting the virtual file system (feature `vfs`)

```rust
let project = Project::open(&OsFileSystem, Utf8Path::new("games/MyGame"), &OpenOptions::default())?;
project.start_vfs(Arc::new(OsFileSystem), &StartVfsOptions::development())?;
// now vfs::file_manager::read_to_string(&VfsPath::new(Root::Assets, "hello.txt")?) reads games/MyGame/Assets/hello.txt
```

`cargo test -p project-system --features vfs` (and `--all-features`) runs the tests of this part; without the feature
`vfs` is not linked at all and the code is not compiled.

`Project::start_vfs(fs, &StartVfsOptions)` calls `vfs::VfsContext::init_with_fs` with the folder of the project, so
every root of the VFS is `<project folder>/<folder of the root>` (the folders are the ones both crates agree on,
checked by `tests/layout_matches_vfs.rs`).

* **Modes.** `StartVfsOptions::development()`: every root is the loose folder of the project.
  `StartVfsOptions::release(archive)`: the packed roots (`Assets`, `Packages`, `Source`) come from the archive with the
  loose folder as an overlay; the other roots (`Config`, `Mods`, `Build`, `Cache`, `Logs`, `Temp`) stay loose, so the
  settings file `Config/Project.json` is read from the project folder even in a release.
* **Once per process.** `VfsContext` can be initialised once per process, so a project is served by the VFS for the life
  of the process (D8). The crate records what it started (`started_project()` returns a `VfsStart` with the project id,
  folder, mode and archive), and:
  * the same project started again in the same way **succeeds and does nothing** (an editor may call it twice);
  * another project, or the same one in another mode or with another archive, fails with
    `ProjectError::VfsAlreadyStarted { project, root_dir }` (who is running), not with the bare `AlreadyInitialized`
    of the VFS;
  * a VFS started by something else (not through this function) is `ProjectError::VfsAlreadyInitialized`.
  A start that fails (release mode without an archive, an archive that is missing or broken) records nothing and may be
  retried. Two threads starting at the same time are serialised by a lock.
* **What is checked first.** The project folder must still be a folder on the file system that is given
  (`Io` / `NotADirectory`). `create_missing_roots` creates the missing folders of the layout before the VFS starts;
  by default nothing is written.
* **What it does not do.** It does not export an archive (the build tools do), does not pick the archive path (the caller
  does; the archive and the manifest both being called `.coreproject` in the documentation of `vfs` is still the open
  question of D3), and does not make the VFS restartable.

## P7: user settings, recent projects, the project manager and events

### Per-user settings: `Config/User.json`

```json
{
  "format_version": 1,
  "startup_scene": "Scenes/Sandbox.scene",
  "default_platform": "macOS"
}
```

One person's settings on one project, **not in version control**: the `.gitignore` of a new project has the line
`/Config/User.json` (a project made before P7 needs it added by hand). Same file rules as `Project.json` (plain versioned
JSON, migrations, unknown fields reported, 1 MiB limit; no file means nothing set). Today it can hold the two values
a person may reasonably want different from the team: the startup scene and the default platform.
`ProjectSettings::with_user(&UserSettings)` puts them together (a value the user set wins; `packages` stay the
project's), and `Project::load_effective_settings` does it from the two files.

### The list of recent projects

```json
{
  "format_version": 1,
  "projects": [
    { "id": "67e55044-...", "name": "My Game", "path": "/home/ada/games/My Game", "last_opened": "2026-12-12T09:30:00Z" }
  ]
}
```

* `RecentProjects` keeps the entries newest first, at most `max` (20 by default, 1 to 200). Recording a project
  that is already there (same id **or** same folder) moves it to the front and refreshes the name and the time.
  `remove`, `clear` and `prune_missing(fs)` (drops the entries whose folder is gone) change it.
* The file is the **contract with other programs**: the launcher can read and write the same JSON. Reading is
  forgiving: an entry that is not valid (bad id, an illegal name, an empty path, a bad time) is **skipped and
  reported** in `RecentRead::warnings`; only an unreadable file, broken JSON, a missing `format_version` or a newer one
  is an error. A missing file is an empty list.
* The path is stored as the project was opened. Open projects by an **absolute path** if another program with another
  working directory is to read the list.
* With the feature `user-dirs`, `default_recent_projects_path()` is `<user config folder of Coreverse>/projects/recent-projects.json`
  (through `platform::paths::AppDirs`; nothing is created). The app name `projects` is shared on purpose: the
  editor, the launcher and the tools of one user then use one file. It is a proposal; the launcher is not changed here.

### `ProjectManager`

The current project plus everything around it, for an editor or a launcher:

```rust
let mut manager = ProjectManager::new(Arc::new(OsFileSystem))
    .with_recents_file(default_recent_projects_path()?)?     // feature user-dirs
    .with_event_bus(bus);                                       // feature events
let opened = manager.open(Utf8Path::new("games/MyGame"), &OpenOptions::default())?;
if let Some(err) = &opened.recents_error { /* the list could not be written; the project is open anyway */ }
manager.save_user_settings(&UserSettings { default_platform: Some(Platform::Linux), ..Default::default() })?;
```

* `open` and `create` read the new project **first**; on an error the old one stays open, the list and the events are
  untouched. Then the old project is closed, the new one becomes current and goes to the front of the list.
* **Writing the list is best effort.** If it fails, the project is open and `Opened::recents_error` says why; the
  entry is in the list in memory. `with_recents_file` itself fails on a file that cannot be read (the caller decides:
  tell the user, move it away); a *missing* file is normal.
* `save_manifest`, `save_settings`, `save_user_settings` and `save_build_config` write into the current project
  (`NoProjectOpen` without one) and announce it. `forget_recent`, `clear_recents` and `prune_recents` change the list and
  the file. The files can still be written with the functions of the other modules; the manager is the way to
  *announce* a change.
* `with_clock(fn() -> String)` sets where the time of an entry comes from (the system clock by default); tests give a
  fixed one.
* The manager does not start the VFS; that stays `Project::start_vfs`, once per process, for whichever project is
  current at that moment.

### Events

Plain data types (always compiled), published on an `event::EventBus` when the manager has one (feature `events`;
each event is its own type, so a handler subscribes to the ones it cares about). Published **after** the change, on the
calling thread; a failed operation publishes nothing.

| Operation | Events, in order |
|:--|:--|
| `open` | `ProjectClosed` (the old one, if any), `ProjectOpened`, `RecentProjectsChanged` |
| `create` | `ProjectClosed` (if any), `ProjectCreated`, `ProjectOpened`, `RecentProjectsChanged` |
| `close` | `ProjectClosed` |
| a save | `ManifestSaved`, `SettingsSaved`, `UserSettingsSaved` or `BuildConfigSaved { platform }` |
| `forget_recent`, `clear_recents`, `prune_recents` | `RecentProjectsChanged` (only if something changed) |
| a list that could not be written | no `RecentProjectsChanged` |

## P8: error codes, diagnostics, the FFI surface and hardening

### Stable error codes (`CV-PROJ-*`)

Every `ProjectError` has a code, `error.code()`, written `CV-PROJ-<CATEGORY>-<number>` (for example
`CV-PROJ-LOCATE-0001` for "no `.coreproject` file in this folder"). The codes never change meaning; a new error gets a new number.
The table is in the documentation of the `error` module. Warnings have codes too (`CV-PROJ-FILE-0001`/`0002` for what a reader
worked around, `CV-PROJ-OPEN-0001` to `0003` for what opening noticed). With the feature `logging`, `error.to_diagnostic()` and
`warning.to_diagnostic()` build the diagnostics of the logging core (producer `CV-PROJ`, module `project-system`, the
values of the error as extra fields, a suggestion where there is a clear one).

### The FFI surface

`ffi::project` (`ffi_project_*`, documented in [Rust and C++ FFI](ffi.md)) is one process-wide `ProjectManager` behind C functions,
with the features `vfs`, `events`, `user-dirs` and `logging` of this crate turned on: open, create, close, info and warnings,
manifest, settings (project, user, effective), build configurations, recent projects, starting the VFS, and an event callback.
Errors use the thread-local last-error convention of the other FFI modules plus the `CV-PROJ-*` code. The C++ wrapper is
**not** part of P8 (nothing in `engine/cpp` changed).

### Hardening

* `tests/hardening.rs` runs a deterministic mutator (no external fuzzer) over valid manifests, settings, user settings,
  `Build.toml` files and recent project lists: flipped, inserted, removed and repeated bytes, truncation, a byte order mark,
  random bytes, several damages at once, 4000 rounds each (12 under Miri). A reader must return `Ok` or `Err`, never panic,
  and **whatever it accepts must be written and read back to the same value**. Deeply nested and very large inputs are
  refused before they are built. The data types are checked to be `Send + Sync`.
* The readers were already bounded (file size, `Limits`, no duplicate keys); this makes it a test.
* No `cargo-fuzz` targets were added (the `fuzz/` folder of the repository is empty); the mutator is the cheap version of it.

## Decisions

| | Decision |
|:--|:--|
| D1 | The manifest is read and written with the machinery of `serialization` (reflection, `Migrations`, the JSON reader and writer with limits) instead of a second JSON library, but stays plain JSON without an envelope. |
| D2 | Wire type and domain type are separate: the file is read tolerantly into plain text and numbers, then validated once. |
| D3 | The manifest keeps the extension `.coreproject`, as `project-generator` writes it. The packed archive of `vfs` uses the same extension in its documentation; **that clash is not resolved here** and is an open question (rename one of them). |
| D4 | `description` is new in the manifest, optional with an empty default, so format version 1 is unchanged and old files stay valid. `platforms` and the build settings are left to P5 (they live in `Build/<Platform>/Build.toml` today). |
| D5 | Engine compatibility: older opens and is reported, newer and another major are refused, with a switch. |
| D6 | The project system covers identity, layout, settings and life cycle only. Scenes, prefabs and asset records belong to `ecs` and `asset`. |
| D7 | All file access goes through `fs::FileSystem`, not through the VFS. |
| D8 | A project is open for the life of the process (the VFS cannot be re-initialised); the API does not forbid reopening a `Project` value, only the VFS step later does. |
| D9 | The generator logic moved into the crate (`Project::create`); `tools/project-generator` is a thin command over it. It stays a separate crate (its public interface is kept; the removed items are listed above). |
| D10 | Creation checks everything first and writes the manifest last (see P4). |
| D11 | `Build.toml` stays TOML with `serde` (people edit it by hand and `serialization` has no TOML format); the JSON files use `serialization`. Both are validated at the boundary of the file. |
| D12 | The settings are a small, fixed set of fields (startup scene, default platform, packages), not a generic key-value store; a field is added with a migration-free optional default, a change of meaning with a format version. The fields are a proposal and can change before anything depends on them. |
| D13 | Per-user settings (a gitignored file next to `Project.json`) are **not** implemented; they are an open question for P7. |
| D14 | `vfs` is an optional dependency behind the feature `vfs` (default off): the VFS does not depend on the project system, and a program that only reads manifests does not link it. Programs that serve a project (the FFI in P8, the runtime, the editor) turn it on. |
| D15 | `start_vfs` takes the `FileSystem` as an `Arc` (the VFS keeps it) and never opens the project itself: a `Project` is plain data, as before. |
| D16 | The VFS keeps its once-per-process rule; the project system makes it visible (`started_project`, `VfsAlreadyStarted`) and idempotent for the same start instead of changing it. Making the VFS restartable stays a decision for the `vfs` crate. |
| D17 | The list of recent projects lives **in the engine** (this crate) as a documented JSON file that the launcher may share; the launcher is a separate repository and is not changed. If the launcher wants to own it, the file format stays the contract and only `ProjectManager::with_recents_file` is dropped by the editor. |
| D18 | Per-user settings are a second file next to `Project.json` (`Config/User.json`, gitignored), with the same rules and an overlay (`with_user`) instead of a merged format; today only the startup scene and the default platform can be overridden. |
| D19 | Events are plain data types published on the engine's `event::EventBus` behind the feature `events`, one type per event, not one enum, so a handler subscribes to exactly what it needs; they are published after the change and never for a failed operation. |
| D20 | Opening is atomic from the outside (read the new project first), and writing the recent list is best effort and reported, not fatal. |
| D21 | `user-dirs` (feature) is the only place that asks the operating system for a folder; everything else takes a path, so the crate stays testable in memory. |
| D22 | The error codes are a property of the error (`code()`), always available; the diagnostics are a separate feature (`logging`) so the crate does not need the logging core unless asked. The FFI maps errors to a small set of *kinds* by the category of the code, so a new error variant needs no FFI change. |
| D23 | The FFI is one process-wide manager, not a handle: the VFS is process-wide too, and the editor has one project open. Events are delivered after the call and its lock, so a callback may call back. |
| D24 | Hardening is a deterministic in-repo mutator with round-trip checks, not a new fuzzing tool; real `cargo-fuzz` targets can be added on top of the same readers. |

## Tests

* Unit tests in the modules (84, 85 with `user-dirs`; 40 are the P1/P2 ones): names (accepted and refused), ids, timestamps, engine versions, the builder; the
  file: a file as `project-generator` writes it, the exact text written, round trips, defaults, unknown fields, bad
  versions, wrong types, invalid projects, duplicate keys, a deeply nested file, migrations (a step that renames a
  field, current data, a failing step), the file system (missing file, a file over the limit, a binary file).
* `tests/open.rs` (26): opening by folder and by file, a bare file name, a case-insensitive extension, no manifest,
  two manifests, hidden entries, a file that is not a manifest, a path that does not exist, a broken manifest,
  warnings, the engine version (older, newer, other major, check off), the layout (generated folders missing,
  tracked folder missing, strict, creating, a file where a folder belongs), and on the real disk: open, change, save,
  reopen, no temporary files left, a relative path kept as given, a symbolic link to a project folder.
* `tests/create.rs` (25): the whole layout, what the manifest carries, ids, the time, platforms (subset, twice,
  none), the exact `Build.toml`, the templates and `.gitkeep`, settings written at creation, a missing parent, bad
  input writes nothing, a non-empty folder is refused and left alone, `overwrite` deletes nothing, a file in the
  way, a failing manifest write leaves a folder that is not a project, build configs and settings through a
  `Project`, and a creation on the real disk. `tools/project-generator` has its own tests (`tests/tests.rs`,
  `tests/cli.rs`: the command is run for real).
* `tests/vfs_dev.rs` (1), `tests/vfs_release.rs` (1), `tests/vfs_errors.rs` (5), only with `--features vfs`: development
  mode (reading through the VFS, the settings file, a write, creating missing folders, the same start twice, another
  project and another mode refused), release mode (a packed root from the archive, a loose overlay, `Config` loose, a
  packed file read-only), and the refusals (no archive, a missing or broken archive, a project folder that is gone or
  became a file; nothing is recorded). The successful starts each have their **own test binary** because the VFS starts
  once per process.
* `tests/manager.rs` (14) and, with `--features events`, `tests/events.rs` (6): create/open/close/replace, a failed open or
  create changes nothing, the list written and read by the next manager, a broken file, skipped entries, forget/clear/prune
  through the file, a list that cannot be written, every save into the current project, the effective settings, the
  `.gitignore` line, and the events in order (none for a failed operation).
* `tests/hardening.rs` (7): the mutator over every reader, deep and huge inputs, `Send + Sync`.
* In the `ffi` crate (`ffi::project::tests`): the error kinds, masks, flags and enum bytes, string ownership, and one test that
  walks the whole `ffi_project_*` surface in order on the real disk (init, errors before init, create, info, manifest,
  settings, builds, VFS refusals, recents, events, shutdown).
* `tests/layout_matches_vfs.rs` (2): the folder names against the root registry of `vfs`.
* Doc tests (7 with all features).

Under Miri (`cargo +nightly miri test -p project-system`) the tests that use the real disk, the real clock or the user folders are ignored (also the big FFI test), because
Miri's isolation forbids the real file system; the rest, including everything on the in-memory file system, runs.

Commands: `cargo test -p project-system` (add `--all-features` for P6 to P8), `cargo test -p ffi --lib project::`, `cargo clippy -p project-system --all-targets -- -D warnings`,
`cargo doc -p project-system --no-deps`.

## What is not here yet

A C++ wrapper (`cv_ffi::project`) and the editor's "open/create project" dialog; `cargo-fuzz` targets; per-user settings beyond the startup
scene and the default platform; making the VFS restartable (a `vfs` decision); the `.coreproject` name clash between the manifest and the
packed archive.
