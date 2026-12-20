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
project means starting the editor again (the project manager and the VFS are process-wide).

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

On Windows (shared Qt) the build copies Qt's platform plugin to `bin/platforms` next to
`editor.exe`, which is where Qt looks for it; no `QT_*PLUGIN_PATH` variables are needed.

## Not there yet

Switching projects without restarting, project settings, scene and asset browsing, native Wayland viewport (the editor runs through
XWayland/xcb on Linux).
