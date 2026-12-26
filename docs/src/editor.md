# Editor

The editor (`engine/cpp/editor`) is a Qt 6 widgets application. Its central widget is a viewport backed by a native
window that the renderer presents into (`NativeWindowBridge`: X11/xcb, Win32, or a `CAMetalLayer` on macOS).

`ViewportRenderer` owns the device, surface, swapchain, frame sync, and the scene (a `renderer::TexturedMeshPass`: a
textured cube with its shader, texture, buffers and descriptors). Every ~16 ms it renders one frame: the cube spins
(matrices from `cv-math`) over an animated background. It handles resizes (swapchain and depth buffer are rebuilt),
minimising, and device loss, which rebuilds the whole scene - shader, texture, descriptors and bindless table - on a
new device (see [Rendering](rendering.md)). On a device without dynamic rendering it falls back to the animated clear
colour. The status bar says what draws: the descriptor path (bound or bindless) and where the shader and the texture
came from (project file or built-in).

## Opening a project

```bash
editor --project <dir>     # open the project in <dir> (or its .coreproject file); load the scene's shader and texture from <dir>/Assets
```

`--project` goes through the project system (`cv_ffi::project`, see [Rust and C++ FFI](ffi.md#project-functions)) before the
first window exists, in this order:

1. `Init`: the project manager is created. The list of recent projects is the user's standard one (shared with the
   launcher), unless `--recents-file <file>` names another file or `--no-recents` keeps it in memory only (what the tests
   use). If the standard list cannot be read, the editor says so and goes on without keeping it.
2. `Open`: the manifest is read and checked, the engine version compared and the folder layout inspected, and the project is
   added to the recent projects. Warnings (a missing folder, a project made for an older engine, a recent list that could not
   be saved) are logged and do not stop the editor.
3. `StartVfs` (development mode): the VFS is started *for that project*, so the process remembers which one it serves.

The scene then reads `Assets/shaders/textured_mesh*.spv` + `.reflection.json` and `Assets/textures/checker.cvtex` through
the VFS; a file that is missing or unusable falls back to the built-in one and the reason is logged. The window title starts
with the project's name, and the editor's logger gets a file sink under `<project>/Logs`.

A project that cannot be opened ends the process before any window opens, with the stable `CV-PROJ-*` code in the message:

| Exit code | When |
|:----------|:-----|
| 64 | bad command line (also `--recents-file` / `--no-recents` when there is no project to open and no welcome screen, or both together) |
| 65 | the project's files are wrong or too new: a broken manifest (`CV-PROJ-FORMAT-*`), an engine mismatch, a wrong layout, an invalid value |
| 66 | no such path, not a project (`CV-PROJ-LOCATE-0001`), the files cannot be read, or the VFS cannot start |
| 70 | the project system itself failed |

### The project service

The editor does not call `cv_ffi::project` from its widgets: `editor::ProjectService` (`engine/cpp/editor/src/project/`, the
static library `editor_project`, which needs QtCore and `cv-ffi` only) is its one door to the project system.

* **It owns the project manager.** `initialize(RecentsSetup)` creates it (standard list shared with the launcher, memory only, or
  a file; an unreadable *standard* list is not an error: the service goes on with a list in memory and `recentsWarning()` says
  why), `shutdown()` or the destructor closes the open project and drops it. There is one `ProjectService` per process, like the
  manager and the VFS.
* **Project events become Qt signals.** `projectCreated`, `projectOpened`, `projectClosed`, `manifestSaved`, `settingsSaved`,
  `userSettingsSaved`, `buildConfigSaved(id, platform)` and `recentProjectsChanged` are emitted for the events the project
  system publishes, in its order (a create over an open project signals `projectClosed`, `projectCreated`, `projectOpened`,
  `recentProjectsChanged`). A call that fails publishes nothing, so it signals nothing. The operations (`open`, `create`, `close`,
  `saveManifest`, `saveSettings`, `saveBuildConfig`, `forgetRecent`, ...) return the wrapper's `Result` (use
  `editor::ErrorText()` for "CV-PROJ-...: message"); they do not signal their own success, the event does.
* **State is current when a signal fires.** `info()`, `isOpen()` and `warnings()` follow the events and are updated *before*
  the signal is emitted: a `projectOpened` slot sees the new `info()`, a `projectClosed` slot sees none, a `manifestSaved` slot
  sees the new description.
* **Threads.** Use the service on its own (the GUI) thread. An event caused by a call on another thread is queued to the
  service's thread, so signals are always emitted there.
* **`recentProjects()`** is a `RecentProjectsModel` (a `QAbstractListModel`, newest first) that follows
  `recentProjectsChanged`: `Qt::DisplayRole` is the name, `ToolTipRole` the folder, and `IdRole`, `NameRole`, `PathRole`,
  `LastOpenedRole` (a `QDateTime`) and `ExistsRole` (is the folder still there) give the rest, with role names for views. A refresh
  that changes nothing does not reset the model. A folder can vanish without an event, so call `refreshRecents()` before the list
  is shown.

`main()` now opens the `--project` through the service, so what the editor does at start-up is the same code the menus and
dialogs will use.

Test: `editor_project_service_test` (label `editor`, QtCore only: no display, no GPU) uses the real project system: the model on
its own (roles, reset only on a change, rows past the end), `initialize` (an unreadable list file is an error, a second call fails),
the lifecycle (create, a failed open and create signal nothing, close, open, manifest, project and user settings, effective
settings refused, build configurations with their platform), an event from another thread (queued, then delivered on the service's
thread), the recent list (a deleted folder noticed by `refreshRecents`, prune, forget, `shutdown`), and a list kept in a file that
a new service loads.

### The welcome screen

Started without `--project` (and not as a smoke test), the editor shows the welcome screen before anything else
(`ui/WelcomeDialog`, in the static library `editor_ui`, QtWidgets only):

* **Recent projects** (the service's `RecentProjectsModel`, newest first): each row shows the name, the folder and when the
  project was last opened; a project whose folder is gone says "Folder not found". Open (or double-click) opens it; Forget
  (or the Delete key) takes it off the list - the project itself is never touched; Remove missing takes off every project whose
  folder is gone; Clear all asks first. The list is looked at again whenever the screen is shown, because a folder can vanish
  without the project system hearing of it.
* **New Project…** (`ui/NewProjectDialog`): name, the folder to create it in (default: `Documents/Coreverse Projects`),
  description, author, the engine version (empty = this engine's) and the platforms to prepare build files for. The input is
  checked while it is typed: the name must be a legal folder name, the version `major.minor.patch`, and the target folder must
  be free; "Create" is off until it is. Create goes through the `ProjectService` (so the project is also opened); if the project
  system refuses - the folder filled up in the meantime, say - the dialog stays and shows its `CV-PROJ-*` error.
* **Open Folder… / Open Project File…** ask for a folder or a `.coreproject` file with the system's dialog.
* **A project that cannot be opened** stays on the screen with the project system's message and code under the list.
* **A project that opens with warnings** (a tracked folder is missing, it was made for an older engine, the project file was
  converted from an older format, the recent list could not be saved) does not close the screen: it shows the warnings and
  asks to *Continue* or to go *Back*, which closes the project again.

When a project is picked the screen closes, and `main()` goes on exactly as for `--project`: the project's information and
warnings are logged and the VFS is started for it. Closing the screen without picking a project ends the editor (exit code 0).
`--no-welcome` starts the editor with no project (the built-in scene) instead; `--recents-file` and `--no-recents` apply to the
welcome screen too.

The VFS can be started once per process, so the first project is opened in the same process, but *switching* to another
project means starting the editor again (the project manager and the VFS are process-wide): see the next section.

### The project shell: menus, the Project dock, switching projects

`ui/ProjectShell` (in `editor_ui`) adds to the main window everything the editor shows about projects; `main()` creates it for
every editor window.

* **File menu:** New Project… (Ctrl+N), Open Folder… (Ctrl+O), Open Project File… (Ctrl+Shift+O), Open Recent ▸ (every recent
  project except this editor's own; one whose folder is gone is shown disabled, and the menu looks at the folders each time it
  opens), Project Settings… (see below), Close Project, Exit (Ctrl+Q). **View menu:** the toggle of the Project dock.
* **Project dock** (`ui/ProjectPanel`, on the left): the project's name, engine version (with a note if it is older than this
  engine), author, description, folder, id and how many warnings it opened with (the warnings are the tooltip), and its nine
  folders - Assets, Config, Mods, Packages, Source, Build, Cache, Logs, Temp - as a tree listed through the VFS
  (`cv_ffi::vfs::ListDir`), one level at a time when a folder is expanded (folders first, then files, each sorted); a folder the
  VFS cannot list (a generated one that is not there yet) shows greyed with the reason as its tooltip. *Refresh* starts the tree
  over.
* **Status bar:** "Project: <name>" (the folder is the tooltip), or "No project"; the renderer's messages keep the temporary
  message area.
* **Switching never happens in place.** The VFS serves one project for the life of the process, so New Project, Open ..., Open
  Recent and Close Project all end this editor and start another: the shell fills in a `RestartRequest` and quits; once the
  window, the renderer and the project are torn down (so the two editors never share the project's `Logs/` folder), `main()`
  starts the editor again with `--open <path>` - or with no project for Close Project, which shows the welcome screen - and the
  options that decide where the list of recent projects lives (`--recents-file` / `--no-recents`). Opening the project this editor
  is already on does nothing and says so in the status bar. Before any of this, unsaved changes are asked about (next section).
* **`--open <dir>`** is `--project` for people: a project that cannot be opened is *not* the end of the editor. The welcome
  screen opens with the reason (or the warnings page) and the list, so a failed switch never leaves nothing on the screen. If the
  project opens clean the screen is not shown at all. `--project` stays strict for scripts: it ends with an exit code. Together
  with `--smoke-frames` nobody can answer the screen, so there the project must open (warnings are only logged, as for
  `--project`) or the run ends with exit code 66 and the project system's message - which lets the path the editor takes after a
  switch be tested like any other (`--open <dir> --smoke-frames N --expect-project-assets`).
* **New Project from the menu** creates the project - which also opens it in the project manager, closing the manager's current
  project - and then restarts the editor for it. The panel and the status bar do not follow the manager to the new project (the
  tree would list the old project's files under the new name); they stay on this editor's project until it is gone.

Without a project service (`--no-welcome` and no project) New Project, Open Recent, Project Settings and Close Project are disabled;
Open Folder and Open Project File still work, by restarting with `--open`.

### Unsaved changes and the project's life

* **One question for everything that leaves.** `ui/UnsavedChangesGuard` (`ProjectShell::guard()`) keeps the *sources* of unsaved changes:
  things that can hold edits register a name, an `isDirty` and a `save`. Exit, the window's close button, and every way to another
  project (New Project, Open ..., Open Recent, Close Project) ask `confirmProceed()` first. With nothing unsaved it answers yes without
  asking. Otherwise one message box names every source with changes: **Save** saves them all - and if any cannot be saved the editor
  stays and the status bar names it, so nothing is lost silently -, **Discard** goes on, **Cancel** stays exactly as it was (nothing is
  set in motion: no restart request, no quit). The question is replaceable, which is how the tests answer it.
* **Project Settings is not modal any more.** It opens next to the editor (a second call brings it to the front) and registers as a
  source for as long as it exists, so leaving the editor with edits in it asks. Closing the dialog itself still asks on its own.
  A closed dialog is deleted and no longer guarded. The scene and other editors to come register the same way.
* **The window's close button** goes through the same question (a filter on the main window's close event: Cancel ignores the event
  and the window stays); the restart and Exit paths do not ask a second time.
* **Why a restart, not a restartable VFS.** The VFS starts once per process and then serves one project; the project manager, the
  log files under the project's `Logs/` and the renderer's loaded project assets all belong to that project as well. Making only
  the VFS restartable would leave all of those pointing at the old project, so the editor keeps the simple rule: *the process
  belongs to its project*, and every switch is a clean restart (`--open`, with the welcome screen as the way back if the project
  cannot be opened). If scene editing ever makes restarts too slow to be pleasant, the place to change is the shell's
  `restartWith`: everything that switches already goes through it.
* **The project's assets after a switch.** The new editor gets its project through `--open` and the welcome code, then runs
  exactly the steps `--project` runs (warnings, `StartVfs`, `useProjectAssets`), so the scene draws with the project's own shader and
  texture - also after a lost device. `editor_open_smoke` and `editor_open_device_loss_smoke` prove it (see below).

### Project Settings

File > Project Settings… (`ui/ProjectSettingsDialog`) edits everything about the open project that can be edited; each tab is one file
of the project, and everything goes through the `ProjectService`, so the project events follow and the rest of the editor refreshes
(the Project dock shows a saved description or author at once).

| Tab | File | What |
|:----|:-----|:-----|
| General | `<name>.coreproject` | description and author (the name is the project's folder name and cannot be changed here; an empty author removes it) |
| Project | `Config/Project.json` | startup scene (a path inside Assets, written with `/`), default platform, packages; shared by everyone on the project |
| My settings | `Config/User.json` | the same without packages; one person's overrides, kept out of version control; empty / "use the project's" means no override |
| Effective | - | read-only: the user's values on top of the project's, what the editor actually uses |
| Build | `Build/<Platform>/Build.toml` | per platform the project prepared: optimization, target triple, output folder, output name (empty = the project's name) |

* **Save** writes every tab that was changed, and leaves the dialog open. A tab with unsaved edits is marked `*`; Save and Revert are off
  while nothing is changed. **Revert** goes back to what is in the files. Closing with unsaved edits asks (Save / Discard / Cancel).
* **A value the project system refuses stays in the dialog.** The message under the tab carries the stable `CV-PROJ-*` code
  (`CV-PROJ-FIELD-0001: invalid project startup_scene: ...`), and, because the message names the field, that field is marked red with the
  reason as its tooltip; the dialog shows the tab that failed. Editing the tab clears its errors.
* **A tab that fails does not stop the others.** If the manifest saves and the user settings do not, the manifest stays saved, the status says
  "Saved: General. Not saved: My settings", and only the failed tab keeps its edits.
* **Build tab.** The edits of a platform are kept while another is shown; Save writes every platform that was changed (one
  `buildConfigSaved` event each). If one of them is refused, the dialog switches to that platform so the marked field is the wrong one.
* **Only this editor's project.** The settings of the project manager's *current* project are what is edited, so after the New Project
  dialog created another project (the editor is about to restart for it) Project Settings says so in the status bar and does not open.

The editor routes renderer log messages (including Vulkan validation output) into the Rust logger through `cv-ffi`.

## Smoke tests

```bash
editor --smoke-frames 120                        # render 120 frames, resize half-way, exit 0 on success
editor --smoke-frames 120 --simulate-device-loss # also lose the device at frame 30 and require recovery
editor --project <dir> --no-recents --smoke-frames 120 --expect-project-assets   # also require the project's own shader and texture
```

All of them are ctest tests (`editor_render_smoke`, `editor_device_loss_smoke`, `editor_project_smoke`,
`editor_project_device_loss_smoke`, labels `gpu;editor`); they also fail on any Vulkan validation error. The two
`editor_project_*` tests open a project that `m7_project_tool` writes as a ctest fixture (so no binary asset is kept in
the repository; since E2 the tool creates it with `cv_ffi::project::Create`, because the editor refuses a folder that is not a
project) and exit with code 7 if the scene fell back to a built-in shader or texture - after a lost device too.
On a device without dynamic rendering there is no scene to check and they pass without exercising the files. 
The start-up tests check how a project is opened or refused. They check the exit code **and** the message, which CTest's own
properties cannot do together, so they run the editor through `tests/cpp/ExpectRun.cmake`:
`editor_project_missing` (66, "does not exist"), `editor_project_not_a_project` (66, `CV-PROJ-LOCATE-0001`),
`editor_project_bad_manifest` (65, `CV-PROJ-FORMAT`), `editor_project_recents_options_conflict` and
`editor_recents_option_without_project` (64), all with label `editor` (no GPU needed: they end before a window opens), and
`editor_project_recents_and_logs` (label `gpu;editor`), which opens the fixture project with `--recents-file` and requires that
the list was written and that `<project>/Logs` exists afterwards. The tests that open the fixture project share its folder
and hold one `RESOURCE_LOCK`, so they never run at the same time.

`editor_welcome_smoke` (label `editor`) runs `editor --smoke-welcome`: the real `WelcomeDialog` and `NewProjectDialog` on a
`ProjectService` with the recent list in memory, in a throw-away folder, driven the way their buttons do (no GPU, no person): the
New Project input rules, a create that fails because the folder filled up (the dialog stays and shows the code), a real create
(with the platforms that were chosen), opening a folder that is missing, one that is not a project, one that opens clean (the
screen accepts) and one that opens with warnings (the warnings page, Back, then Continue), remove missing, forget and clear -
and both dialogs rendered once into an image so the drawing code runs. `--smoke-welcome` cannot be combined with other options
(`editor_welcome_smoke_options_conflict`).

`editor_shell_smoke` (label `editor`) runs `editor --smoke-shell`: a project created in a temporary folder with the VFS started for
it, a plain main window, and the real `ProjectShell` and `ProjectPanel` on it. It checks the File and View menus and their actions,
the status bar, the dock (the project's information; the nine folders in order; Assets listed only after it is expanded, folders
before files; a sub-folder listed when expanded; every root expanded, listable or not), the window rendered with the dock, that
opening the project the editor is on does nothing (by folder and by `.coreproject` file), the Open Recent menu (empty, then
following the list, then disabling an entry whose folder was deleted), and every way out: a created project, a recent project,
Close Project and Exit fill in the restart request with the right arguments (`--open <path>` plus the options of this editor, or
none) and quit exactly once - and, for the New Project case, that after the project manager moves on to the new project the dock
and the status bar still show this editor's. A shell without a project service is checked too. It starts the VFS, so it runs as a
process of its own. `editor_open_option_conflict` checks that `--open` is refused together with `--smoke-frames`.

`editor_settings_smoke` (label `editor`) runs `editor --smoke-settings`: the real `ProjectSettingsDialog` on a project in a temporary folder,
driven like its widgets (no GPU, no VFS, no person). It checks what the dialog shows when it opens, saving the manifest (and an empty author
removing it), the project settings, my settings and the effective settings that follow, the build configuration of two platforms (edits kept
while switching, one event per changed platform), the events, a refused value (a scene outside Assets, a package listed twice, a target
triple with a space, an output folder that leaves `Build/<Platform>`) staying in the dialog with the code in the message and the field marked,
the status after a partial save, that only the failed tab keeps its edits, Revert, "nothing to save", and every tab rendered once.
`editor_smoke_screens_conflict` checks that the `--smoke-*` screens cannot be run together;
`editor_open_smoke`, `editor_open_device_loss_smoke` (label `gpu;editor`) and `editor_open_smoke_failure` (exit 66, `CV-PROJ-LOCATE-0001`)
prove the `--open` path described above. `editor_shell_smoke` also checks the guard on its own (clean, dirty, Cancel, Discard, Save, a
source that cannot be saved, a removed source) and through the shell: the Project Settings dialog is not modal and a second call shows
the same one, leaving with nothing unsaved asks nothing, with edits it asks naming "Project Settings", Cancel keeps the editor for a
project request, Exit and Close Project, Discard goes on without writing, Save writes the edit and goes on, an edit that cannot be saved
keeps the editor open and is named in the status bar, the window's close event can be cancelled, and a closed dialog stops being
guarded; `editor_shell_smoke` also checks that Project
Settings is enabled and, once the project manager moved on, refuses to open.

On Windows (shared Qt) the build copies Qt's platform plugin to `bin/platforms` next to
`editor.exe`, which is where Qt looks for it; no `QT_*PLUGIN_PATH` variables are needed.

### Test labels and where the editor tests run

Every editor test carries `editor` and `qt` (it needs the Qt runtime); the ones that open a window also carry `gui`, the ones that render
`gpu` (`gpu;editor;qt;gui`). `tests/cpp/CMakeLists.txt` refuses, at configure time, a test whose labels would send it to the wrong job
(`editor` or `gui` without `qt`, `gui` without `editor`). Where each group runs:

| Job | What it runs |
|:----|:-------------|
| `cpp.yml`, Linux | everything, in two steps: `-LE editor` first, then `-L editor` under a virtual X server with software Vulkan (the `gpu;editor` tests with the validation layer on) |
| `cpp.yml`, Windows and macOS (`*-nogpu` presets) | the `ffi` tests only: the presets skip `gpu|qt`, because the editor is only proven on Linux so far |
| `validation.yml` (sanitizers and the debugger; Linux on every C++ change, all three nightly) | everything except `gpu` and `gui`: no display, no Vulkan device. The one editor test that needs only QtCore - `editor_project_service_test` - runs there, so the project service, its signals and the thread hand-over of its events are checked under ASan, UBSan and the debugger |

The windowed editor tests (`--smoke-welcome`, `--smoke-shell`, `--smoke-settings`) were run under ASan and UBSan during development with
Qt's offscreen platform; in CI they run on Linux under the virtual X server.

## Not there yet

Switching projects without restarting, editing a project's folder layout or
adding a platform's build configuration from the editor, scene and asset browsing, native Wayland viewport (the editor runs through
XWayland/xcb on Linux).
