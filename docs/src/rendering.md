# Rendering

The renderer (`engine/cpp/renderer`) is a C++23 library behind a backend-neutral `RenderDevice` interface. Today the
only backend is Vulkan (1.3 where available, with fallbacks); it knows nothing about Rust or Qt. Two small libraries
connect it to the rest of the engine: `cv-math` (matrices) and `renderer-vfs` (reading shader and texture files
through the VFS).

This page describes how a frame gets from a shader file to pixels: the Slang shader flow, the descriptor ("binding")
model, the two ways a texture reaches a shader (bound and bindless), loading from the VFS, and how the editor and the
runtime put it together. Class-level details are in the headers under `engine/cpp/renderer/include/renderer/`; every
public type is documented there.

## The big picture

```text
 shaders/*.slang ──slangc──► SPIR-V + reflection JSON ──► built into the library (BuiltinShaders)
                                   │                         and, optionally, files in the project
                                   ▼
 ShaderLoader ──► ShaderModule ─┐          project VFS (Root::Assets)        built-in fallback
 TextureLoader ──► Image ───────┤◄── shaders/<name>.spv  textures/<name>.cvtex ◄─┘
 reflection ──► ParameterLayout ┘
        │
        ▼
 GraphicsPipeline ── ParameterBlock (frame, material, [bindless table]) ── CommandBuffer ── GPU
                                  ▲
                         TexturedMeshPass  (what the editor viewport and the runtime draw with)
```

| Layer | Types | Milestone |
|:------|:------|:----------|
| Device, buffers, surface, swapchain, frame sync | `RenderDevice`, `Buffer`, `Surface`, `Swapchain`, `FrameSync`, `CommandBuffer` | Phase 5 |
| Shaders | `ShaderModule`, `ShaderLoader`, `ShaderReflection` | M1, M2 |
| Barriers and uploads | `synchronization2`, the staging ring, `UploadBuffer`/`CopyBuffer` | M3 |
| Images | `Image`, `Sampler`, `UploadImage`, `GenerateMips` | M4 |
| Descriptors | `ParameterLayout`, `ParameterBlock`, `UniformRing` | M5 |
| Bindless | `BindlessCapabilities`, `BindlessTable` | M6 |
| Integration | `TextureFile`, `TextureLoader`, `TexturedMeshPass`, `renderer_vfs`, editor and runtime | M7 |

All fallible calls return `std::expected<T, RenderError>`; there are no exceptions across the renderer API.
`RenderErrorCode::DeviceLost` and `Unsupported` have a fixed meaning the hosts act on (see *Device loss*).

## Shaders: Slang

Shaders are written in [Slang](https://shader-slang.org/) (`engine/cpp/renderer/shaders/`) and compiled to SPIR-V by
`slangc`, whose version is pinned in `slang-version.json` and installed by the devkit (`check-slang.sh/.ps1`).

| File | What it is |
|:-----|:-----------|
| `colored_mesh.slang` | vertex + fragment in one file: the colored cube of the first graphics pass |
| `textured_core.slang` | the textured mesh: frame block, push constants, entry points, `extern struct Material` |
| `material_interface.slang`, `material_bound.slang`, `material_bindless.slang` | one material interface, two implementations chosen by link-time specialization |

`generate_builtin_shaders.sh` (Linux/macOS) and `.ps1` (Windows) run `generate_builtin_shaders.py`, which compiles every
module with `slangc` (column-major matrices, reflection JSON) and writes `src/BuiltinShaders.cpp`, a *generated and
committed* file holding each shader's SPIR-V words and its reflection. A CI job regenerates it and fails when the
committed copy is stale. `--spv-dir DIR` also writes `DIR/<name>.spv` and `DIR/<name>.reflection.json` - the files a
project keeps under `Assets/shaders/`.

The shading code exists once. `textured_mesh` and `textured_mesh_bindless` differ only in how the material reaches the
texture, so the two paths cannot drift apart; the tests require them to draw byte-identical images.

## The binding model

Bindings are never hard-coded in C++. The reflection JSON that `slangc` writes next to every shader is the source of
truth for set numbers, binding numbers, types and the layout of uniform structs.

* **Sets are `ParameterBlock`s in Slang.** Set 0 is the *frame* block (`viewProjection`, `tint`), set 1 the *material*
  block, set 2 (bindless only) the global texture/sampler table. Push constants (64 bytes) carry the model matrix.
* `ParseShaderReflection()` turns the JSON into `ShaderReflection`; each block has a `ParameterLayoutDesc` and, when it
  holds uniform data, the struct layout with field offsets.
* `RenderDevice::CreateParameterLayout()` makes a `ParameterLayout` (a descriptor set layout, RAII). A
  `GraphicsPipelineDesc` takes the layouts of all its sets (`parameterLayouts`), not raw descriptor information.
* A `ParameterBlock` is one descriptor set with `SetBuffer`/`SetTexture`/`SetSampler`; `CommandBuffer::BindParameterBlock(
  pipeline, set, block)` binds it. Every binding must be written before the block is bound; the renderer says which one
  is missing.
* **Per-frame data** lives in `UniformRing`: one region per frame in flight, offsets aligned to the device's
  `minUniformBufferOffsetAlignment`. The frame block of each frame is allocated from `FrameSync`'s per-frame
  descriptor pools, which are reset when that frame's fence is waited on, so nothing is freed while the GPU can still
  read it.
* **Layout tests.** The C++ structs that mirror shader structs (`TexturedMeshFrameParams`,
  `TexturedMeshBindlessMaterial`, ...) are compared with the reflection's offsets by `parameter_layout_test`, the same
  pattern `math_layout_test` uses for `cv-math`.

### Bound and bindless

A material reaches its texture in one of two ways, chosen once per device:

| | Bound (the M5 path) | Bindless (M6) |
|:--|:--|:--|
| Shader | `textured_mesh` | `textured_mesh_bindless` |
| Material block | the texture and the sampler | two `uint` indices |
| Where the textures are | in the material block | one global table (set 2), bound once per frame |
| Needs | nothing | descriptor indexing (Vulkan 1.2 features, update-after-bind limits) |

`RenderDevice::GetBindlessCapabilities().supported` is the switch; `TexturedMeshShaderName(bindless)` names the shader.
`BindlessTable` registers textures and samplers and returns `index + generation` handles; an unregistered slot is held
back for `framesInFlight` frames so the GPU never sees a descriptor change under a running frame, then reused with the
next generation, so a stale handle is recognized. Devices without the features (macOS through MoltenVK, for example, or a software
rasterizer on CI) simply take the bound path with the same shading code. Two environment variables force paths on any device, for tests:
`CV_RENDERER_NO_BINDLESS=1` (no bindless support) and `CV_RENDERER_LEGACY_BARRIERS=1` (no `synchronization2`).

## Loading shaders and textures

`ShaderLoader` and `TextureLoader` follow the same rule: **a file from the project's VFS if it can be used, else the
built-in one, with a reason.** The renderer itself does not link `ffi`; the host passes a reader function, and
`renderer_vfs::MakeVfsShaderReader()` / `MakeVfsTextureReader()` provide one over `cv_ffi::vfs` (default root:
`Root::Assets`, i.e. `<project>/Assets/` in development, the archive in release).

| Asset | Path under `Assets/` | Built-in fallback |
|:------|:--------------------|:------------------|
| Shader code | `shaders/<name>.spv` | the SPIR-V compiled into the library |
| Shader reflection | `shaders/<name>.reflection.json` | the reflection compiled into the library |
| Texture | `textures/<name>.cvtex` | the `checker` texture (generated), for that name only |

Names are validated (`a/b` is allowed, empty names, `..`, absolute paths, `\` and `:` are not), so a name can never
escape its directory whatever the reader does. A missing or damaged file is *not* an error: the loader falls back and
reports why (`fallbackReason`), which the hosts log. A lost or out-of-memory device is an error, never a fallback.

**The `.cvtex` format.** The runtime texture format is deliberately tiny: a 32-byte header (`"CVTX"`, version, width,
height, pixel format, mip level count, two reserved words) followed by the raw pixels of every stored level. The reader
compares the size the header promises with the real file size *before* allocating anything. It is not an authoring
format - the asset pipeline (`asset`) will turn PNG/JPEG into it; until then tests and tools write it with
`SerializeTextureFile()`. A file with one level can be given a full mip chain on the GPU (`TextureLoadOptions::
generateMips`, blit-based; a device that cannot blit the format gets one level, never undefined ones).

**A shader file is checked against what the pass binds.** `ShaderLoader` accepts any valid SPIR-V, but
`TexturedMeshPass` additionally requires the reflection to have exactly the frame and material blocks (and the table at
set 2 for the bindless variant), uniform structs laid out like `TexturedMeshFrameParams` / `TexturedMeshBindlessMaterial`,
and 64 bytes of push constants. A `.spv` without its reflection (or the other way round), or a reflection of another
shader, would create descriptor layouts the pass fills wrongly - so it is rejected and the built-in pair is used, with the
reason. A broken project asset costs the project's look, never a crash or a validation error.

## `TexturedMeshPass`: the integration

`TexturedMeshPass` is the one piece the editor viewport and the runtime draw with: a textured cube through everything
above. `Create(device, swapchain, desc)` loads the shader pair and the texture, builds the layouts, pipeline, GpuOnly
vertex/index buffers (staged), sampler, uniform ring and material, and - on a bindless device - the table, falling back
to the bound path inside `Create()` if the device refuses the table. `Record(frameSync, frame, draw)` is called once
per frame between `BeginRendering()` and `EndRendering()`; the host owns the rendering scope and the clear colors.

```cpp
renderer::TexturedMeshPassDesc desc;
desc.shaderReader  = renderer_vfs::MakeVfsShaderReader();   // or {} for the built-ins only
desc.textureReader = renderer_vfs::MakeVfsTextureReader();
desc.framesInFlight = frameSync.GetFramesInFlight();
auto pass = renderer::TexturedMeshPass::Create(device, swapchain, desc);   // Unsupported: no dynamic rendering

// every frame, after FrameSync::BeginFrame():
cb.BeginRendering(swapchain, frame.imageIndex, rendering);
pass->Record(frameSync, frame, draw);          // draw.model / viewProjection are column-major float[16]
cb.EndRendering(swapchain, frame.imageIndex);
```

`GetShaderOrigin()`, `GetTextureOrigin()`, `IsBindless()` and `GetFallbackReasons()` tell what actually draws.

### Editor and runtime

* **Editor.** `editor --project <dir>` opens the project (`cv_ffi::vfs::Init`, development mode) before the first window
  exists; `ViewportRenderer` then builds its pass with the VFS readers. Without `--project` the built-in shader and
  texture are used. The status bar shows what draws ("textured cube - bindless, shader file, texture file 64x64 (7
  levels)"). A device without dynamic rendering draws the animated clear color only.
* **Runtime.** `coreverse-runtime --project <dir>` does the same through `RendererBridge`. The pass belongs to the
  surface (its pipeline is built for the swapchain's formats), so it is destroyed on `SurfaceLost` and rebuilt on the
  next `SurfaceCreated`.

## Device loss

A lost device (driver reset, GPU hang, unplugged GPU) turns every call on it into `DeviceLost`. Both hosts recover the
same way: stop using the device, destroy everything that belongs to it in order (the pass, frame sync, swapchain,
surface, then the device), create a new device and build it all again. Nothing is migrated; **everything is
reloaded from the same readers**, so the new device gets the project's shader and texture again and re-chooses the
bound or bindless path for the capabilities of the new device. The editor retries a limited number of times and stops rendering
only if the rebuilt device keeps being lost right after each rebuild. `RenderDevice::SimulateDeviceLossForTesting()` makes this testable.

## Tests

All C++ renderer tests live in `tests/cpp` and run with `ctest`. Tests that need a GPU carry the label `gpu`; with the
validation layer present (`CV_REQUIRE_VALIDATION=1` makes a missing layer fail the test) any validation error fails
them.

| Test | Proves |
|:-----|:-------|
| `texture_file_test` (unit) | `.cvtex` round trips, every damage, a header that lies about a 2 GiB texture, the built-in checker |
| `texture_loader_test` | `TextureLoader` on a device: files in every format and with a stored mip chain read back byte for byte, fallbacks with reasons, `DeviceLost` is an error |
| `textured_mesh_pass_test` (+ `_no_bindless`, `_legacy_barriers`) | the pass on the bound and the picked path, pixel-verified and byte-identical; shader files that fit are used, ones that do not fall back; a lost device and the rebuild |
| `textured_mesh_vfs_test` | the same with the real Rust VFS and a temporary project: no VFS, empty project, project files used and verified, damaged files, rebuild after a loss |
| `editor_project_smoke`, `editor_project_device_loss_smoke` | the editor opens a project (`m7_project_tool` writes it as a fixture) and must draw with *its* shader and texture, also after a lost device |

Earlier milestones keep their own tests (`shader_loader_test`, `buffer_upload_test`, `image_test`,
`parameter_layout_test`, `parameter_block_test`, `descriptor_cube_test`, `bindless_table_test`, `bindless_cube_test`, ...).

## Not there yet

* Only the Vulkan backend exists; the abstraction leaves room for Metal and DirectX 12 (HLSL/MSL output of the same
  Slang code) and OpenGL (GLSL).
* Dynamic rendering (Vulkan 1.3) is required for the graphics pass; there is no render-pass fallback.
* One mesh (the cube): there is no mesh/material asset type, no scene, no GPU-driven rendering.
* No PNG/JPEG importer: textures reach the renderer as `.cvtex` (see above).
* The bindless table has a fixed capacity and does not grow; there is no GPU-side validity check of a recycled index.
* A separate transfer queue: uploads run on the graphics queue, synchronously.
