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
| 64 | bad command line (also `--recents-file` / `--no-recents` without `--project`, or both together) |
| 65 | the project's files are wrong or too new: a broken manifest (`CV-PROJ-FORMAT-*`), an engine mismatch, a wrong layout, an invalid value |
| 66 | no such path, not a project (`CV-PROJ-LOCATE-0001`), the files cannot be read, or the VFS cannot start |
| 70 | the project system itself failed |

There is no project browser or "open" dialog yet: the project is chosen on the command line and stays open until the editor
exits (the project manager and the VFS are process-wide; to work on another project, start the editor again).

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

On Windows (shared Qt) the build copies Qt's platform plugin to `bin/platforms` next to
`editor.exe`, which is where Qt looks for it; no `QT_*PLUGIN_PATH` variables are needed.

## Not there yet

A project browser and the "new / open / recent projects" dialogs (the project is chosen on the command line), switching
projects without restarting, project settings, scene and asset browsing, native Wayland viewport (the editor runs through
XWayland/xcb on Linux).
