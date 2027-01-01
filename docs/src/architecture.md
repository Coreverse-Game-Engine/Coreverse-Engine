# Architecture

```text
engine/
├── rust/            Rust 2024 workspace
│   ├── common/      small structures shared by several crates (today: `root`, the file system root enum)
│   ├── crates/      ccore, fs, log-core, log-sinks, vfs, ffi, math, platform, memory, threading, event, reflection, serialization, project-system, object-system, oop, ecs, and placeholder crates for future systems
│   └── macros/      proc macros (vfs-macros, math-macros, reflection-macros)
└── cpp/             C++23
    ├── math/        cv-math: header-only mirror of the Rust math crate
    ├── renderer/    Vulkan renderer library
    ├── ffi-cpp/     cv-ffi: RAII wrappers over the Rust C ABI
    └── editor/      Qt 6 editor
```

## Layers

* **`common`** holds only small, simple structures that several crates have to share and that do not belong to
  any one of them; each is a tiny crate that is almost only a `lib.rs`. Today there is one, `root`: the `Root` enum that
  names the roots of a project's file tree (assets, build, cache, config, logs, mods, packages, source, temp) together
  with its stable numeric ids. It is used by `vfs` and by its proc-macro crate `vfs-macros`, which could not share it
  through `vfs` itself. Anything with real behaviour belongs in `crates/` instead.
* **Rust core** owns things that benefit from memory safety and testing: the virtual file system, logging,
  filesystem helpers, math, and the operating-system abstraction (`platform`: system info, clocks and timers,
  standard directories, process and thread helpers; see [Platform layer](platform.md)).
* **Rust engine systems** build on the core: `memory` (aligned layouts, arenas, pools and tagged memory tracking, with a C++
  interface; see [Memory](memory.md)), `threading` (the job system: a thread pool with work stealing and
  priorities, scoped jobs and parallel loops, continuations and task graphs, dedicated threads with roles, an IO pool
  preset, observer hooks and per-worker scratch arenas taken from `memory`; see [Threading](threading.md)) and `event`
  (a typed publish/subscribe bus whose handlers can be delivered as jobs on the `threading` pool); the last two have no FFI
  surface yet. A pool is an explicit object owned by the runtime; there is no global pool.
* **Data systems** describe and save the engine's data: `reflection` (runtime type information, the `Reflect` traits,
  the type registry; see [Reflection](reflection.md)) and `serialization` (reflected values to a format-neutral `Value`
  and from there to JSON text or a compact checksummed binary format, with versions and migrations, files through the
  `vfs` and diagnostics; see [Serialization](serialization.md)). Reflection knows no format and the formats know no
  reflection; `Value` is the hub between them. Neither has an FFI surface yet.
* **`project-system`** is what a project is: the validated manifest (`ProjectManifest`), the `.coreproject` file
  (plain JSON with a `format_version`, read with the migrations of `serialization`), `Project::open` and
  `Project::create` (the nine folders of the layout, checked against the running engine), the project settings, per-user
  settings, the per-platform `Build.toml` files, the recent projects list and a `ProjectManager` that announces its
  changes as events. It works on any `fs::FileSystem` and does not start the VFS; see [Project system](project-system.md).
* **`object-system`** is the minimal surface that the two object models, ECS and classic OOP (chosen per project),
  have in common: `ObjectId` / `ObjectUuid`, the object-safe `Scene` trait, the `Transform` component, scene
  events, and the model-neutral `SceneData` (`capture` / `apply`), plus a conformance suite and a reference scene
  behind the `testing` feature. `ecs` (and later `oop`) implement it and never depend on each other; see
  [Object system](object-system.md).
* **`oop`** is the classic object model: a tree of objects with components, where a component that implements
  `Behaviour` is updated every frame. At milestone O9 it implements `object-system`'s `Scene` and
  has fixed update rules, lifecycle callbacks, deferred commands, update phases, priorities, resources, events and world transforms; see [Classic object model](oop.md).
* **`ecs`** is the entity-component-system world: entities, components stored in archetypes (one column per type),
  and the component registry. At milestones E1-E9 it has the storage core, queries (`&T`, `&mut T`, `Entity`,
  `Option`, tuples, `With`/`Without` filters, and the access sets a scheduler will compare) and deferred commands
  (`Commands`: spawn, despawn, insert, remove recorded during a query and applied in order, with a report of what
  failed), and systems: functions of typed parameters (`Query`, `SystemCommands`, `Frame`, `Res`, `ResMut`, `EventReader`, `EventWriter`, `Hierarchy`), exclusive systems, a read-only hierarchy view, `GlobalTransform` propagation, atomic scene save and load (`save_scene`, `load_scene`), and change detection (`Added`/`Changed` filters, `Mut`/`Ref`, incremental transform propagation) in a `Schedule` of stages,
  where systems that cannot interfere run at the same time on a `threading` pool, in safe code, by taking the world's
  columns apart for each wave. `World` implements `object-system`'s `Scene` (its `update` runs the schedule) and passes
  its conformance suite and differential tests against the reference scene. See [ECS world](ecs.md).
* **`ffi`** is a C ABI over the Rust core (`cbindgen` generates `ffi.h`; Corrosion builds and links the static
  library from CMake). It exposes logging, the VFS, build info, and platform information and directories; the other
  Rust crates are not exposed to C++.
* **`cv-ffi`** wraps that ABI in C++ RAII types (`Logger`, `DiagnosticBuilder`, `vfs::*`, `platform::*`, `scene::Scene` for the worlds of both object models).
* **`renderer`** is deliberately independent of Rust and of Qt. It talks to the GPU through the backend-neutral
  `RenderDevice` interface; only a Vulkan backend exists.
* **`cv-math`** is header-only and dependency-free, so the renderer, the editor and tests can all use it.
* **`editor`** is the only Qt code. It routes renderer log messages into the Rust logger through `cv-ffi`.

## Conventions

* Rust: edition 2024, workspace lints (`missing_docs` and `unsafe_code` are denied; the `ffi`/`fs` crates opt in to
  `unsafe` where they must).
* C++: C++23, `std::expected` for errors (no exceptions across the renderer API), clang-format and clang-tidy
  configuration in the repository root.
* One implementation per concept: the C++ math types are checked against the Rust ones by a shared golden file
  (see [Math](math.md)).
