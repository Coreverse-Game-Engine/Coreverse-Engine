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
editor --project <dir>     # load the scene's shader and texture from <dir>/Assets
```

`--project` initializes the VFS (development mode) before the first window exists. The scene then reads
`Assets/shaders/textured_mesh*.spv` + `.reflection.json` and `Assets/textures/checker.cvtex` through it; a file that is
missing or unusable falls back to the built-in one and the reason is logged. There is no project browser or "open"
dialog yet: the project is chosen on the command line and stays open until the editor exits.

The editor routes renderer log messages (including Vulkan validation output) into the Rust logger through `cv-ffi`.

## Smoke tests

```bash
editor --smoke-frames 120                        # render 120 frames, resize half-way, exit 0 on success
editor --smoke-frames 120 --simulate-device-loss # also lose the device at frame 30 and require recovery
editor --project <dir> --smoke-frames 120 --expect-project-assets   # also require the project's own shader and texture
```

All of them are ctest tests (`editor_render_smoke`, `editor_device_loss_smoke`, `editor_project_smoke`,
`editor_project_device_loss_smoke`, labels `gpu;editor`); they also fail on any Vulkan validation error. The two
`editor_project_*` tests open a project that `m7_project_tool` writes as a ctest fixture (so no binary asset is kept in
the repository) and exit with code 7 if the scene fell back to a built-in shader or texture - after a lost device too.
On a device without dynamic rendering there is no scene to check and they pass without exercising the files. On Windows (shared Qt) the build copies Qt's platform plugin to `bin/platforms` next to
`editor.exe`, which is where Qt looks for it; no `QT_*PLUGIN_PATH` variables are needed.

## Not there yet

Project open/create, scene and asset browsing, a file log sink (needs a project root), native Wayland viewport
(the editor runs through XWayland/xcb on Linux).
