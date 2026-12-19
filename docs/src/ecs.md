# ECS world (`ecs`)

`engine/rust/crates/ecs` is the entity-component-system model of the engine, the one a project chooses with
`object_model = "ecs"` (see [Object system](object-system.md)). It is built in milestones; this page describes **E1**,
the storage core, **E2**, queries, **E3**, deferred commands, and **E4**, systems and the schedule. The crate depends on `object-system` (and `ccore`, `event`, `reflection`), never on `oop`, and has no
`unsafe` code.

## What E1 contains

A `World` holds **entities** with **components** (values of reflected types). Entities with exactly the same set of
component types are stored together in an **archetype**, one column per type, so adding or removing a component moves
the entity to another archetype.

| Item | Purpose |
|:-----|:--------|
| `Entity` | A slot index and a generation (a wrapper of `ccore::GenerationId`). Valid until the entity is despawned; stale afterwards even if the slot is reused. Converts to and from `object_system::ObjectId` without loss. |
| `ComponentId` | A component type of one world: a small number in the order of registration; archetypes sort their components by it. |
| `World` | Entities, the component registry and the archetypes. `spawn`, `spawn_desc`, `despawn`, `insert`, `get`, `get_mut`, `remove`, `has`, `register`, `component_id`, `entities`, `len`, `archetype_count`, `component_type_count`, `check_integrity`, the queries below, and `apply_commands`. |
| `impl Scene for World` | The `object-system` contract: the editor and the scene files use a world through `dyn Scene`. Reports `ObjectModel::Ecs`. |
| `impl ComponentRegistrar for World` | `register_component::<T>()` (idempotent). |

### Storage

* A **column** is a `Vec<T>` behind an object-safe trait (`Column`); an archetype is a sorted list of component ids,
  one column per id and a `Vec<Entity>` that says which entity is in each row. Typed work happens in the monomorphised
  implementation (found again with `Any` downcasts), so all of it is safe code; the price is one dynamic call per
  column per move.
* Adding or removing a component **moves the entity**: one `swap_remove` per column of the old archetype, carrying
  the components both archetypes have and dropping the rest. The last entity of the old archetype fills the hole, so
  its row changes; the world updates its record. The archetype for a new set is made the first time it is needed (no
  edge cache yet).
* Rows of one archetype are in no particular order, but the same sequence of operations always gives the same order
  (no hashing is involved in storage order).
* `World::check_integrity` verifies the bookkeeping (column lengths, entity records and rows, parent and children
  lists, persistent ids, counts); the tests call it after every step.

### Registering component types

A type is registered once per world. The typed `insert` registers a new type itself, the way ECS users expect. The
`Scene` side (`add_component`) accepts only types registered before, as the `object-system` contract says (a scene
loaded from a file must not invent types). Two different types with the same type key cannot be registered in one
world (`SceneError::Unsupported`). As decision D7 of `object-system` says, registering is generic and so is not
available through `dyn Scene`: the host registers on the concrete world, then boxes it.

`get`, `get_mut`, `has` and `remove` of `World` take an `Entity` and take precedence over the methods of the same
names in `SceneExt`, which take an `ObjectId`. Passing an `ObjectId` to the former is a compile error, not a silent
mix-up.

### Decisions

| # | Decision |
|:--|:---------|
| D1 | Archetype tables with one column per component type. A separate sparse-set storage for seldom-added components stays an option for a later milestone, after measurements. |
| D2 | Safe code only in E1. `unsafe` may enter later, in one module with Miri, if benchmarks (E9) show that the dynamic call per column per move or the borrow splitting for parallel systems needs it. |
| D3 | The name, persistent id, enabled flag and hierarchy of an entity live in the entity table, not in components. This is the simplest thing that satisfies the contract; milestone E6 (hierarchy and transforms) decides whether the hierarchy becomes components that systems can query. |
| D4 | Persistent ids are never reused while the entity lives and are unique per world; `ObjectUuid` is the only id that is saved. |
| D5 | `Scene::update` does nothing until the systems of E4 exist. Since E4 it runs the world's schedule (D18). |

## Queries (E2)

A query visits every entity that has some components and hands out those components. It is described by two types:
the **data** it hands out and an optional **filter**.

```rust
for (entity, position, velocity) in world.query::<(Entity, &Position, &Velocity)>() { /* read */ }
for (position, velocity) in world.query_mut::<(&mut Position, &Velocity)>()? { /* change */ }
let frozen = world.query_filtered::<Entity, (With<Frozen>, Without<Tag>)>();
```

| Item | Purpose |
|:-----|:--------|
| `QueryData` | What a query hands out: `&T`, `&mut T`, `Entity`, `Option<&T>`, `Option<&mut T>`, and tuples of up to eight of these. Sealed (not implementable outside the crate). |
| `ReadOnlyQueryData` | The data that only reads (`&T`, `Entity`, `Option<&T>` and tuples of them): `World::query` and `entity_query` need only `&World`. |
| `QueryFilter` | `()`, `With<T>`, `Without<T>` and tuples of up to eight filters. They narrow the visits without handing anything out. |
| `World::query`, `query_filtered` | Read-only visits, on `&World`. Return a `QueryIter`. |
| `World::query_mut`, `query_filtered_mut` | Visits that may change components, on `&mut World`. Return a `Result`: a query that asks for one type twice with a write (`(&mut A, &A)`, `(&mut A, &mut A)`, `(&A, Option<&mut A>)`) is refused with `QueryError::ConflictingAccess`. Two shared accesses of one type are fine. |
| `World::entity_query`, `entity_query_mut` | The same for one entity: `Ok(None)` if it does not have what the data needs, `QueryError::UnknownEntity` if it is not alive. |
| `Access` | What a query reads, writes, requires and excludes, as lists of `TypeKey`s, computed from the types alone (`Access::of::<D, F>()`, no world needed). `is_compatible` says whether two queries can run together: no write meets a read or write of the same type, or no entity can be in both (one requires a type, by data or `With`, that the other excludes with `Without`). This is what the scheduler of E4 builds on. |
| `QueryError` | `ConflictingAccess { type_path }`, `UnknownEntity { entity }`. |

**What a query visits.** Archetypes in the order they were created, and the rows of each in row order, so the same
sequence of operations always gives the same order. Empty archetypes are skipped. A component type the world has not
registered matches no entity: `&T` and `With<T>` visit nothing, `Option<&T>` gives `None`, `Without<T>` passes
everything. A query never registers a type.

**How it works, in safe code.** The columns of an archetype are separate objects, so a query takes the ones it needs
apart (each unique once, or shared any number of times) and walks them in step with ordinary slice iterators
(`Iter`, `IterMut`), one per part of the tuple. One `Vec` of column references is made per visited archetype per
query, not per entity. Read-only and mutable queries share one implementation; the type system keeps `&mut` data
away from `&World`.

### Decisions of E2

| # | Decision |
|:--|:---------|
| D6 | Queries are real iterators over ordinary slice iterators, with no `unsafe`. The price is that each query borrows the world for as long as it lives, and that two queries cannot run at once on one `&mut World`. Systems get round that by taking the columns of the world apart (E4, D15), still without `unsafe`. |
| D7 | `query_mut` returns a `Result`, because the conflict of one type accessed twice with a write is only visible from the types, not to the compiler. `query` on `&World` cannot conflict and returns the iterator directly. |
| D8 | The access set depends on types only (`TypeKey`), not on a world, so a scheduler can compute and compare it before any world exists. |
| D9 | Filters are `With` and `Without` (and tuples) only; `Or`, `Changed` and `Added` need change detection (E8). Tuple size is limited to eight, by macro. |
| D10 | Queries scan all archetypes each time and resolve component ids per call; a cached query state (the list of matching archetypes) is deferred until benchmarks (E9) show it matters. |

## Deferred commands (E3)

While a query runs, the world is borrowed, so the entities it visits cannot be spawned, despawned or given other
components on the spot. A `Commands` queue records such changes and `World::apply_commands` (or `Commands::apply`) carries
them out afterwards, one by one, in the order they were recorded.

```rust
let mut commands = Commands::new();
for (entity, health) in world.query::<(Entity, &Health)>() {
    if health.current <= 0 {
        commands.entity(entity).despawn();
    }
}
let report = world.apply_commands(&mut commands);
```

| Item | Purpose |
|:-----|:--------|
| `Commands` | The queue. `Send`, made without a world, so a system can fill its own. `spawn`, `spawn_desc(ObjectDesc)`, `entity(target)`, `custom(closure)`, `apply(&mut World)`, `len`, `is_empty`. Applying empties the queue; it can be reused. |
| `EntityCommands` | Commands for one entity, chained: `insert(value)`, `remove::<T>()`, `despawn()`, `set_parent(target)`, `clear_parent()`, `set_name(..)`, `set_enabled(..)`, and `id()` / `pending()` for the entity. |
| `EntityTarget`, `PendingEntity` | What a command acts on: an `Entity` that exists (`From<Entity>`), or one that an earlier command of the same queue spawns (`From<PendingEntity>`). |
| `CommandReport` | What happened: `is_ok`, `errors()`, `command_count()`, `spawned()`, and `entity(pending)` to find the real `Entity` of a spawn. Must be used (`#[must_use]`): a failed command is recorded nowhere else. |
| `CommandError`, `CommandFailure` | A failed command and its position in the queue; the world refused it (`Scene(SceneError)`) or it acts on an entity that was never spawned (`TargetNotSpawned`). |

**Entities that do not exist yet.** `commands.spawn()` cannot return an `Entity`, because the world is not there to
make it. It returns the commands of the entity to be; `.id()` is a target that later commands of the same queue can use
(`commands.entity(child).set_parent(parent)`, also when parent and child are both new, in either order of spawning).
After the apply, `report.entity(pending)` gives the real entity. A handle is good for one queue and one apply: after
`apply` the queue gets a new identity, and a handle from before (or from another queue) names nothing
(`TargetNotSpawned`).

**When a command fails.** The batch is not all-or-nothing. A command that fails (the entity was despawned by an earlier
command, a persistent id is taken, the component is already there, a parent loop) is recorded in the report with its
index, and the remaining commands still run, since every change the world accepts is complete by itself. A command
that depends on a failed spawn fails with `TargetNotSpawned`.

**Order.** Commands run in the order they were recorded, and the world announces each accepted change on its event bus
when it is applied (recording announces nothing). Queues from several systems are applied one after the other where it is
safe to change the world, in an order the caller chooses, so the result does not depend on which thread filled which
queue.

### Decisions of E3

| # | Decision |
|:--|:---------|
| D11 | A spawn returns a handle, not an `Entity`: reserving real ids while the world is borrowed would need interior mutability or `unsafe`. The ids of the spawned entities are the same as if the spawns were done directly, in order. |
| D12 | A failing command is reported and does not stop the queue; the caller reads the `CommandReport`. |
| D13 | Handles carry the identity of their queue (a number from a global counter, used only to recognise misuse); applying gives the queue a new one. Queues are not merged: each is applied by itself. |
| D14 | The commands are the ones the world's typed API has: spawn (with an `ObjectDesc`), despawn, insert, remove, parent, name, enabled, plus `custom` for anything else. `insert` registers a new component type, like `World::insert`. |

## Systems and the schedule (E4)

A **system** is an ordinary function whose parameters say what it needs; a **schedule** runs systems in stages, with the
systems that cannot interfere running at the same time. The crate now also depends on `threading`.

```rust
fn movement(mut movers: Query<(&mut Position, &Velocity)>, frame: Frame) {
    for (position, velocity) in movers.iter_mut() {
        position.x += velocity.dx * frame.delta_seconds;
    }
}

world.schedule_mut().add_stage("update")?;
world.schedule_mut().add_system("update", movement)?;
world.update(&frame)?;            // Scene::update runs the schedule
```

| Item | Purpose |
|:-----|:--------|
| `Query<'w, D, F>` | A system parameter: the entities one query visits, taken apart from the world for this run. `iter()` (read-only data), `iter_mut()`, `&query` / `&mut query` in a `for`, `len`, `is_empty`; it can be walked any number of times. Same data and filters as `World::query`, same order of visits. |
| `SystemCommands<'w>` | A system parameter: this system's own `Commands` queue (it derefs to `Commands`). Once per system. |
| `Frame` | A system parameter: the `FrameContext` that `Scene::update` was given (it derefs to it). |
| `SystemParam`, `SystemParams`, `SystemParamFunction`, `IntoSystem` | The machinery behind "a function of up to eight parameters is a system" (sealed; closures work too if their parameter types are written out). `IntoSystem::into_system` refuses a function whose queries conflict. |
| `System`, `SystemError` | A function with the state of its parameters, with a name (`named`). `SystemError`: a query that accesses a type twice with a write (`Query`), two queries of the system that conflict (`ConflictingParams`), a parameter that can only be there once is there twice (`DuplicateParam`). Two queries of one system may use the same type only if both read it or if no entity can be in both. |
| `Schedule` | Stages and their systems. `add_stage`, `add_system(stage, f)`, `add_named_system`, `stage_names`, `system_count`, `waves(stage)`, and `run(&mut World, &FrameContext, Option<&ThreadPool>) -> ScheduleReport`. |
| `ScheduleReport`, `StageReport`, `SystemCommandError` | What a run did: for each stage its number of systems and waves; the commands that failed, with the name of the system whose queue they were in. `#[must_use]`. |
| `ScheduleError` | `UnknownStage`, `DuplicateStage`, and the `SystemError` of a function that cannot be a system. |
| `World::schedule`, `schedule_mut`, `set_thread_pool(Option<Arc<ThreadPool>>)`, `last_schedule_report` | The world owns a schedule and optionally the pool it runs on. `Scene::update` runs the schedule once (the schedule is taken out of the world while it runs, so a system cannot add systems). |
| `ColumnNeed`, `ColumnSet` | What a scheduler hands out: the columns of one archetype that a query needs, unique for what it changes, shared for what it reads. |

**What a schedule promises.**

* Stages run one after the other in the order they were added. At the end of a stage the command queues of its systems
  are applied, one after the other **in the order the systems were added to the stage**; that is where spawned entities
  appear and despawned ones go. The next stage sees the result.
* Inside a stage the result is the one you get from running the systems one after the other in the order they were
  added (commands aside). Systems whose queries conflict keep that order; systems that do not may run at the same time.
  Running with a pool, on a pool without threads, or without a pool gives the same world.
* A failed command is reported in the `ScheduleReport` and the rest still run (see E3).

**How it runs in parallel, in safe code.** The systems of a stage are sorted into *waves*: a system goes into the wave
after the last earlier system it conflicts with (`Access::is_compatible` of any query of one against any query of the
other), so the systems of one wave are pairwise compatible. Before a wave runs, the world's columns are taken apart: the
archetypes are separate objects, and so is every column of an archetype, so a column that one system changes is lent to
that system alone, and a column that several systems only read is lent to all of them as a shared reference. Each system
then runs as a job of `ThreadPool::scope` holding only its own columns (a wave with one system runs on the calling
thread), and the next wave is prepared when the jobs are done. A `Query` walks the sets it was given with ordinary slice
iterators, so no part of this needs `unsafe`.

### Decisions of E4

| # | Decision |
|:--|:---------|
| D15 | Parallelism in safe code by taking the world's columns apart for each wave, with a barrier between waves. The price is that a wave waits for its slowest system; a finer scheduler would need `unsafe` (a shared view of the world) and is a matter for the benchmarks of E9. |
| D16 | The meaning of a stage is "systems in the order they were added", and the scheduler may only reorder what cannot be told apart. There is no explicit `before`/`after` ordering, no run conditions and no system sets yet; ordering between conflicting systems is the order of adding, between stages the order of the stages. |
| D17 | A system is a function of one to eight `SystemParam`s (the trick of `for<'a> &'a mut F: FnMut(P..) + FnMut(P::Item<'_>..)`); the access of each `Query` is known from its types, so conflicts are found when a system is added, not when it runs. |
| D18 | `Scene::update` runs the world's schedule, so the editor can update an ECS project through `dyn Scene`. The pool is optional: `set_thread_pool(Some(Arc<ThreadPool>))`. A schedule can also be run on its own with `Schedule::run`. |
| D19 | Every system has its own command queue; the queues are applied at the end of the stage in the order of the systems, so the result of the commands does not depend on which thread ran what. |
| D20 | Not in E4: `Query::get(entity)` (a system's view has no entity locations), resources and events as parameters (E5), exclusive systems that take `&mut World`, change detection (E8). |

## Not yet

Resources and events (E5),
hierarchy and transforms as part of the storage (E6), a faster scene save/load path (E7), change detection (E8),
benchmarks, Miri runs and the FFI decision (E9).

## Tests

```sh
cargo test -p ecs
```

* `tests/conformance.rs` runs the suite of `object-system` against `World`.
* `tests/differential.rs` gives the world and the reference scene the same random operations (create with parents,
  destroy, re-parent including refused loops, rename, enable, add and remove components including unregistered types
  and missing ones; 40 seeds of 250 steps and one run of 3000) and checks after every step that they agree on the
  results (the same kind of success or error), on all scene data, on the set of component types of every object and
  on the value of the transient component the scene data leaves out, and that `check_integrity` holds.
* `tests/world.rs` covers the typed API: archetype sharing and moves with other entities keeping their data,
  despawning with swap-remove fix-ups, stale entities, registration rules, a type-key clash, a hierarchy despawn,
  deterministic order, and 5000 entities moved between archetypes.
* `tests/query.rs` covers what queries visit (tuples, optional data, filters, one entity), changing components through
  `query_mut`, the order of visits, types the world has never seen, the refusal of conflicting access, access sets and
  their compatibility, large archetypes and tuples of eight. The differential test also compares, after every step,
  `query::<(Entity, &Health)>`, a filtered query and an optional query with a scan through the `Scene` trait, and a
  change made with `query_mut` with the same change made through the scene.
* `tests/commands.rs` covers changes recorded during a query, handles to spawned entities, the order of commands, parents
  among new entities, failed spawns and the commands that depend on them, stale and foreign handles, custom commands,
  queues filled on other threads, the order of the announced events, and a randomised test that does the same operations
  directly on one world and as commands (applied in chunks) on another and requires equal worlds, the same entity
  ids, the same order of a query, and the same number of failures.
* `tests/systems.rs` covers a system running on every `Scene::update`, the waves a schedule makes (including writers
  that no entity can share, and a system whose two queries meet the other system's two queries crosswise), the
  refusal of systems that conflict with themselves, two systems that really run at the same time (they wait for
  each other, so a sequential run would time out), systems that only read one column sharing it, commands applied at
  the end of a stage in the order of the systems, failed commands named after their system, closures as systems,
  walking a query again, queries that match nothing, a pool without threads, the world's own schedule and pool, and
  a randomised test: random sets of systems from a menu of seven, run for several frames on three copies of a random
  world, by hand with `query_mut`, by a schedule without a pool and by a schedule on a pool of four threads, which
  must give equal scene data. The tests ran 40 times in a row without a failure to look for timing problems.
* Deliberate bugs in the scheduler (conflicts ignored when sorting into waves, a conflicting system in the same wave,
  queues applied in reverse, compatibility decided by `any` instead of `all`, read-only columns lent as unique) were
  each caught by the tests, then removed.
* Unit tests cover the columns, the registry and the entity id.
