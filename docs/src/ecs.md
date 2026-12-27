# ECS world (`ecs`)

`engine/rust/crates/ecs` is the entity-component-system model of the engine, the one a project chooses with
`object_model = "ecs"` (see [Object system](object-system.md)). It is built in milestones; this page describes **E1**,
the storage core, **E2**, queries, **E3**, deferred commands, **E4**, systems and the schedule, **E5**, resources and events, **E6**, the hierarchy view and transforms, and **E7**, saving and loading scenes, **E8**, change detection, and **E9**, benchmarks, hardening and the FFI decision. The crate depends on `object-system` (and `ccore`, `event`, `reflection`), never on `oop`, and has no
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
| D3 | The name, persistent id, enabled flag and hierarchy of an entity live in the entity table, not in components. This is the simplest thing that satisfies the contract; E6 decided that it stays there and that systems read it through a view (D28). |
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
| `QueryData` | What a query hands out: `&T`, `&mut T` (since E8 a `Mut<T>` that derefs to `T`), `Ref<T>` (E8), `Entity`, `Option<&T>`, `Option<&mut T>`, and tuples of up to eight of these. Sealed (not implementable outside the crate). |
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
| D9 | Filters are `With` and `Without` (and tuples) only; `Changed` and `Added` came with change detection (E8), `Or` is still open. Tuple size is limited to eight, by macro. |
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
| D20 | Not in E4: `Query::get(entity)` (a system's view has no entity locations), resources and events as parameters (done in E5, see below), exclusive systems that take `&mut World`, change detection (E8). |

## Resources and events (E5)

A **resource** is a value that exists once per world (a clock, an input snapshot, a configuration); an **event** is a
value one system sends and others read. Both are parameters of system functions, and both take part in the conflict
graph of E4, so a schedule with resources and events still runs in parallel in safe code and still gives the same world
with or without a pool.

```rust
struct Clock { seconds: f32 }
struct Hit { target: Entity }

fn tick(frame: Frame, mut clock: ResMut<Clock>) { clock.seconds += frame.delta_seconds; }
fn strike(mut out: EventWriter<Hit>, targets: Query<Entity, With<Target>>) {
    for target in &targets { out.send(Hit { target }); }
}
fn react(mut hits: EventReader<Hit>, clock: Res<Clock>) {
    for hit in hits.read() { /* ... */ }
}

world.insert_resource(Clock { seconds: 0.0 });
world.schedule_mut().add_stage("update")?;
world.schedule_mut().add_system("update", tick)?;
world.schedule_mut().add_system("update", strike)?;
world.schedule_mut().add_system("update", react)?;
```

| Item | Purpose |
|:-----|:--------|
| `Resource` | Any `Send + Sync + 'static` type; nothing to implement. One value per type per world. |
| `World::insert_resource`, `init_resource`, `remove_resource`, `resource`, `resource_mut`, `contains_resource` | The world's own API (insert returns the value it replaces). |
| `Res<'w, T>`, `ResMut<'w, T>` | System parameters: shared / unique access to the resource `T` (they deref to it). `Option<Res<T>>` and `Option<ResMut<T>>` run without the resource. |
| `ResourceAccess`, `ResourceKey`, `ResourceUse` | What a system reads, changes and requires among the resources, from its parameter types alone (`System::resources`); `ResourceAccess::is_compatible` is what the scheduler compares, next to `Access` of the queries. |
| `SkippedSystem`, `ScheduleReport::skipped` | A system whose required resource was missing when its wave started: it did not run; the report names the stage, the system and the missing types. `ScheduleReport::is_ok` is `false` then. |
| `Events<E>` | The queue of one event type in the world: the events of the last two frames (`len`, `iter`, `iter_since`, `total`, `send`, `clear`). `World::events`, `events_mut`, `send_event`, `advance_events`. |
| `EventWriter<'w, E>` | System parameter: `send`, `send_batch`. |
| `EventReader<'w, E>` | System parameter with a cursor of its own: `read` (what it has not read yet, and marks it read), `len`, `is_empty`, `clear`. |
| `World::forward_events::<E>()`, `World::receive_events::<E>()`, `BridgeError` | The opt-in bridge between the world's queue of `E` and the `event` crate's bus (see below). |
| `Commands::insert_resource`, `remove_resource`, `send_event` | The same changes as deferred commands, applied at the end of the stage. |

**What the scheduler does with them.**

* A resource or an event queue is used like a component column: a system that changes it (`ResMut`, `EventWriter`) never
  runs at the same time as another system that uses it; systems that only read it (`Res`, `EventReader`) may. Between
  systems that conflict the order of adding is kept, so a reader added after a writer sees what the writer sent in the
  same frame. A system that uses `Res<T>` and `ResMut<T>` (or two `ResMut<T>`, or a reader and a writer of one event
  type) is refused when it is made (`SystemError::ConflictingResource`).
* Before a wave runs, the resources it needs are taken apart like the columns: the store is a map of separate boxed
  values, one per type, so a resource that one system changes is lent to that system alone and one that several only read
  is lent to all of them as a shared reference. No `unsafe`.
* `Schedule::run` makes the queue of every event type a system uses (so `EventReader` never fails for a missing queue)
  and starts the frame for the events: the events sent two frames ago are dropped, those of the last frame stay.

**Events: lifetime and cursors.** An event is readable in the frame it was sent (by the systems that run after the
writer) and in the next frame (by all of them), then it is gone. Every `EventReader` parameter keeps what it has read, so
a reader that runs in both frames sees an event once; a system that is skipped or does not run for two frames misses what
was dropped in between. Events sent by commands arrive at the end of the stage and are read by the next stage.

**The bridge to the bus.** The `event` bus calls handlers at once, on the thread that publishes, and a handler cannot
reach the world; a system needs the opposite. So the two are joined on request, per event type:
`world.forward_events::<E>()` publishes the events of `E` that are sent in the world on the world's bus, once each in
sending order, at the end of every stage (events that exist when forwarding is switched on are not announced);
`world.receive_events::<E>()` subscribes to the bus (it follows `set_event_bus`, also a later or a new bus) and turns
what is published, from any thread, into events of the world at the start of the next frame. The events of
`object-system` (`ObjectCreated`, ...) can be received this way. One type cannot go both ways (`BridgeError::EchoLoop`).

### Decisions of E5

| # | Decision |
|:--|:---------|
| D21 | A resource is any `Send + Sync + 'static` value, stored by `TypeId`, not reflected, and not part of scene files (`SceneData` is about objects and their components). A resource that has to be saved is a component of an entity or a matter for E7. |
| D22 | Resources and event queues are part of the conflict graph next to the components (`System::resources`, `System::is_compatible`); they are separate lists from `Access`, which stays about component types (`TypeKey`). The wave scheduler of E4 needed no change except that it asks for both. |
| D23 | A system whose **required** resource is missing is **skipped and reported** (`ScheduleReport::skipped`), not run and not a panic; the next wave of the same run already sees a resource that an earlier stage's commands inserted. `Option<Res<T>>` / `Option<ResMut<T>>` are the ways to run without it. |
| D24 | Events are queues of the world with two buffers and a frame being one `Schedule::run`; they are stored like resources, so reading and writing them is ordered by the same graph and needs no locks; every reader parameter has its own cursor (an atomic counter in the parameter's state, which `SystemParam::refresh` now keeps instead of making it anew before every wave). |
| D25 | The bus is joined by opt-in bridges per type, in both directions, never both for one type; forwarding happens at stage ends and receiving at frame starts, so no handler runs inside a wave and the world is the same with or without a pool. |
| D26 | `Commands` got `insert_resource`, `remove_resource` and `send_event` (E3 had left them for E5). |
| D27 | Not in E5: `is_changed` / `is_added` on resources (E8), reflecting or saving resources (E7 if wanted), non-`Send` resources, per-type retention other than two frames, delivering events to the bus on the pool (`publish_parallel`), exclusive systems. Behaviour that changed for E4 users: `ScheduleReport::is_ok` is also `false` for a skipped system (none could exist before); `Schedule::run` advances the events, so use `World::advance_events` only when you send and read events without a schedule. |

## Hierarchy and transforms (E6)

**The hierarchy stays in the entity table (D28).** Parent and children are part of the object-model contract, are one
list edit to change, and a scene file stores them with the object, so they are not components and not columns. E6 makes
them *readable by systems*: `HierarchyView` is a `Copy` handle that borrows the entity table and nothing else
(`World::hierarchy()`), and `Hierarchy<'w>` is the system parameter that hands it out. The table changes only between
waves (commands apply at the end of a stage), so a view never changes under a running system and the parameter never
conflicts with anything.

| Item | Purpose |
|:-----|:--------|
| `HierarchyView` | `contains`, `parent`, `children`, `roots`, `ancestors`, `descendants` (parents before children, siblings in order), `depth`, `root_of`, `is_ancestor_of`, `is_enabled`, `is_active` (the same as `Scene::is_active`). A dead entity has no parent, no children and is in no walk. |
| `Hierarchy<'w>` | The system parameter; derefs to `HierarchyView`. |
| `GlobalTransform { matrix: Mat4 }` | Defined in `object-system` since `oop` O3 and re-exported here. The world matrix of an object, `parent_world * local.to_matrix()`, so the shear of a rotated child under an unevenly scaled parent stays in the matrix. `translation()`, `transform_point`, `to_transform()`. |
| `World::propagate_transforms()` | Computes every `GlobalTransform` in one walk from the roots; adds the component to objects that have a `Transform`, removes it from those that lost theirs; an object without a `Transform` passes its parent's matrix on. Disabled objects are propagated too. Calling it twice changes nothing. |
| `World::compute_global_transform(entity)` | The world matrix computed now from the transforms of the entity and its ancestors, not read from the (possibly stale) component. |
| `World::set_parent_keeping_world_transform(entity, parent)`, `EntityCommands::set_parent_keeping_world_transform` | Reparenting that rewrites the entity's local `Transform` so it stays where it is in the world. Fails without changing anything (cycle, a parent with a flattened axis). |
| `World::register_transient::<T>()` | Registers derived data that the object-model side cannot see (see D29). |
| `System::exclusive`, `Schedule::add_exclusive_system`, `Schedule::add_transform_propagation` | A system that takes `&mut World` (see D30), and the ready-made one that runs propagation. |

```rust
let schedule = world.schedule_mut();
schedule.add_system("update", move_things)?;      // changes Transform
schedule.add_transform_propagation("update")?;    // barrier: GlobalTransform is up to date after it
schedule.add_system("update", cull_and_draw)?;    // reads Query<(&Mesh, &GlobalTransform)>
```

### Decisions of E6

| # | Decision |
|:--|:---------|
| D28 | The hierarchy is **not** moved into components or columns (this settles the open question of D3): the entity table already gives O(1) parent/children access, the contract suite and scene capture depend on it, and a `Parent`/`Children` component pair would need keeping in sync with the entity's own record. What was missing was access from systems, which `HierarchyView` provides. |
| D29 | `GlobalTransform` is a **transient** component: registered with `register_transient`, it is derived data, so it is not listed by `Scene::component_types`, not reachable by key (`component`, `has_component` say no; `add_component` / `remove_component` refuse), never captured into `SceneData`, and adding or removing it announces no event. The typed API, queries and systems see it like any other component. The component is registered the first time propagation runs (so component ids of worlds that never propagate do not change). |
| D30 | An **exclusive system** conflicts with every other system, so it is alone in its wave and is a barrier inside its stage: everything added before it is finished, everything added after it waits. It takes `&mut World` and has no parameters, no commands and no resources of its own; its changes are immediate, not deferred. It is the first place where a scheduled function sees the whole world, so it is kept to what cannot be split into queries (propagation, rebuilding an index). |
| D31 | Propagation walked the whole hierarchy on every call in E6. Since E8 it is incremental (D45); the full walk is `propagate_transforms_full`. |
| D32 | `Transform::mul_transform` stays the cheap approximation for code that wants a `Transform` back; the stored world data is the matrix, because it is the only form that is exact for every hierarchy. |
| D33 | Not in E6: dirty flags (E8), a `GlobalTransform` for inverse use (`inverse()` of the matrix when needed), transform interpolation, world-space setters (`set_global_translation`) beyond `set_parent_keeping_world_transform`, hierarchy-aware despawn commands (despawn already removes the whole subtree), `Children`/`Parent` as queryable data. |

## Saving and loading scenes (E7)

`object-system` already saves and loads any model: `capture(&scene, &registry)` gives a `SceneData` (names, flags,
persistent ids, hierarchy, components as type path + `Value`), `apply(&mut scene, &data, &registry)` builds it, and
`World` passes through both because it implements `Scene`. E7 adds the same two operations written for the storage, as
methods of `World`:

| Item | Purpose |
|:-----|:--------|
| `World::save_scene(&registry)` | The `SceneData` of the world, equal to what `capture` gives (the tests compare them on random worlds), with the model `Ecs`. Components that are transient in the reflection metadata (`#[reflect(transient)]`) or in the world (`GlobalTransform`) are not written. |
| `World::load_scene(&data, &registry)` | Builds the objects of `data` and returns the entities in the order of the data. Two phases: first the data is validated and every component is read and built (the world is not touched); then each entity is put straight into its final archetype. A load that fails changes nothing and announces nothing. It adds to what the world has; a persistent id that is taken is an error. |
| `World::save_scene_json`, `load_scene_json` | The same as a document of the format `coreverse-scene` as text. |

Components must be registered in the world before a load (`World::register::<T>()`, or the `Scene` registrar), as for
`apply`; a type that the type registry knows and the world does not gives `SceneError::ComponentNotRegistered`. After a
load, call `World::propagate_transforms()` (or run the schedule) to have `GlobalTransform`s again. Resources and events
are not part of a scene (D21).

### Decisions of E7

| # | Decision |
|:--|:---------|
| D34 | `save_scene` / `load_scene` are **additions**, not replacements: `capture` and `apply` keep working on a `World` and stay the reference. The tests check the fast operations against them (equal data for equal worlds, on both orders of objects and across models: `World` to `ReferenceScene` and back). |
| D35 | A load is **atomic by construction** (build everything, then place everything) and not by undoing: a failed load announces no event, where `apply` announces the creations and then the destructions. The events of a successful load are the same kinds as `apply`'s (`ObjectCreated`, a `ComponentAdded` per component, `ObjectReparented` for a parent that comes later in the data), in data order. |
| D36 | A load puts an entity in the archetype of its final component set directly (`Archetypes::for_components`); the generic path walks through every in-between archetype and leaves them in the world, which a test counts (2 archetypes against 5 for four components). |
| D37 | **Speed is not the argument.** Measured once on 50 000 objects x 4 components, `load_scene` is about 10 % faster than `apply` (0.17 s against 0.18 s, release) and `save_scene` about equal to `capture`; the time is mostly the `Value` conversion through reflection, which both share (not profiled). A typed codec without `Value` is an E9 question; until then the reason to use these methods is the atomic load and the clean archetypes. |
| D38 | Not in E7: scene files on disk and project integration (the `project-system` and `asset` milestones), prefab instancing with new uuids, merging two scenes with uuid remapping, saving resources, binary scene format. |

## Change detection (E8)

Systems often need only what changed: the transforms that moved, the health that dropped, the resource that was
rewritten. E8 gives every component value and every resource two ticks (when it was added, when it was last changed),
gives every system a tick for each of its runs, and lets queries filter on them.

```rust
fn on_damage(hits: Query<(Entity, &Health), Changed<Health>>, newcomers: Query<Entity, Added<Health>>) { /* ... */ }
fn heal(mut healths: Query<&mut Health>) {
    for mut health in &mut healths {
        if health.current < health.max { health.current += 1; }   // only these rows count as changed
    }
}
```

| Item | Purpose |
|:-----|:--------|
| `Tick` | A moment in the world's life, counted in changes; `Tick::ZERO` is before everything. |
| `World::checkpoint()`, `World::change_tick()` | `checkpoint` returns a tick that everything changed from now on is newer than; `change_tick` is the tick changes are recorded at now. |
| `Added<T>`, `Changed<T>` | Row filters: only entities whose `T` was added / added or changed after the last run of the system. They visit entities that have a `T` and do not hand it out. In a system the comparison is with the system's own last run; in `World::query_filtered_since(since)` and `query_filtered_mut_since(since)` with `since`. `query_filtered` compares with `Tick::ZERO`. |
| `Mut<'w, T>` | What `&mut T` hands out. Derefs to `T`; a **mutable deref** records the change (`*a = ..`, `a.x += 1`), looking does not. `is_added`, `is_changed`, `set_changed`, `bypass_change_detection`, `into_inner`. |
| `Ref<'w, T>` | A query item that reads `T` and knows its ticks: `is_added`, `is_changed`, `added()`, `last_changed()`. |
| `Res::is_added/is_changed`, `ResMut::is_added/is_changed/set_changed/bypass_change_detection`, `World::is_resource_changed(since)` | The same for resources. `ResMut` records a change on a mutable deref; `World::insert_resource` (a replacement counts as a change) and `resource_mut` record one. |
| `System::last_run()` | The tick of the system's last run. |

**How a system sees changes.** Every run of a system takes the next tick from the world, in the order the systems run,
so no two runs share one. A value is new for a system if it was added or changed after that system's last run (its
first run sees everything as added). So what a system changes is newer than what ran before it and older than what runs
after it: a reader added after a writer sees the change in the same frame, a reader added before it in the next frame,
each exactly once; and a system does not see its own changes as news on its next run, but it sees the changes that code
with `&mut World` made in between.

**Where changes are recorded.** Through `Mut` (on the mutable deref), `World::get_mut`, `World::insert` and the scene's
`add_component` / `component_mut`, `load_scene`, and for resources as above. A move between archetypes keeps the ticks of
the components that stay. **Removal is not tracked**: there is nothing left to carry a tick (use the scene's events).

**Scheduling.** A `Changed<T>` or `Added<T>` filter reads the ticks of `T`'s column, so for the conflict graph it counts
as a read of `T` (a system that writes `T` is not run at the same time), but inside one query it may sit next to `&mut T`
(`Query<&mut T, Changed<T>>`). The column is given to the query even if the data does not ask for it.

### Incremental transform propagation

`World::propagate_transforms()` now does only what changed since its last call: objects whose `Transform` column ticks
say changed or added, objects without a `GlobalTransform`, objects that were made or got another parent (the entity
table keeps a `hierarchy_tick` for that, since the hierarchy is not a component), and objects that lost their
`Transform` (found per archetype, without looking at single objects). They are processed top down by depth; an object's
children are queued only if its matrix really changed (an object without a `Transform` always passes the change on). A
`GlobalTransform` is written only when its value differs, so `Changed<GlobalTransform>` means that the matrix moved.
`propagate_transforms_full()` looks at everything, writes the same way, and is what the tests compare against.

### Decisions of E8

| # | Decision |
|:--|:---------|
| D39 | **Ticks live in the columns**, two `Vec<u64>` next to the values (added, changed). 64 bits, so there is no wrap-around handling and no periodic clamping, at the price of 16 bytes per component value. They move with the value between archetypes. |
| D40 | **`&mut T` hands out `Mut<T>`.** That is a source-level change for code that named the item (`|a: &mut T|`, passing it where `&mut T` is expected); code that only dereferences keeps working, and needs `mut` on the binding. It is the only way to record a change precisely (on the mutable deref) without marking every row a query visits. Tests of E1-E7 needed nothing but `mut` bindings. |
| D41 | **One tick per system run**, taken in running order when the wave is made, rather than one per frame; this is what makes "a reader after a writer sees it in the same frame, a reader before it in the next, once" true and testable. Exclusive systems take no tick (they use the world's current one, or `checkpoint`). |
| D42 | **Row filters are masks.** `QueryFilter::row_mask` gives a `Vec<bool>` per archetype, computed before the data takes its columns, and the iterator skips runs of rows that fail with `nth`. A mask allocation per archetype per walk is the price; `Query::len` and `is_empty` count through it. |
| D43 | **Time moves only through `checkpoint` and system runs.** World-level writes stamp the current tick without advancing it; a system's run or a `checkpoint` advances it. So a write made after a checkpoint is newer than it, and a write made before a system's run but after its previous one is seen by it. |
| D44 | Resources get ticks too (D27 promised it): `Res`/`ResMut` carry them, `ResMut` records on a mutable deref. Replacing a resource keeps its `added` tick and counts as a change. |
| D45 | Propagation is incremental and writes only differing matrices; its safety net is `propagate_transforms_full`, needed only after changes that bypass detection (`Mut::bypass_change_detection`). E9 added a fallback to the full walk when more than a third of the objects changed (D49). |
| D46 | Not in E8: `RemovedComponents`, `Or` filters, `Changed` on `Option<&T>`, `Added`/`Changed` for the hierarchy as a queryable thing, a `Tick` for events, per-field change detection, benchmarks (E9). |

## Benchmarks, hardening and the FFI decision (E9)

### Benchmarks

`cargo bench -p ecs` runs `benches/ecs_bench.rs` (criterion, also available as the manual `Benchmarks` workflow);
`cargo bench -p ecs -- --quick despawn` runs one group quickly (criterion takes one filter). Groups: `world`
(spawn, insert, despawn), `archetype_move`, `query`, `change_detection`, `schedule`, `commands`, `events`, `scene`
(against the generic `capture` / `apply`) and `transform_propagation`.

The figures below are **a `--quick` run on a single-core container** (so the pool rows say nothing about scaling), in
the `bench` profile, repeated once: the two runs agree within a few percent. Read them as orders of magnitude and as
ratios inside one table, not as figures to compare with another machine.

| Benchmark | Size | Result |
|:----------|:-----|:-------|
| `world/spawn` | 100 000 | 29.9 ms (about 0.3 µs per entity) |
| `world/spawn_and_insert_3` | 100 000 | 69 ms |
| `world/despawn_all` (one `despawn` per entity, all roots) | 10 000 / 100 000 | 17.6 ms / **1.64 s** (quadratic) |
| `world/despawn_many` | 10 000 / 100 000 | 2.0 ms / 32 ms |
| `archetype_move/insert_one_component` | 50 000 | 6.9 ms (about 140 ns per move) |
| `query/read_1` (`&Position`) | 100 000 | 210 µs (about 2 ns per entity) |
| `query/read_3` | 100 000 | 297 µs |
| `change_detection/write_recording` against `write_bypassing` | 100 000 | 441 µs against 363 µs (recording costs about a fifth more on a loop that only writes) |
| `change_detection/changed_filter` with 1 % / 10 % / 100 % changed, nothing changed | 100 000 | 69 µs / 91 µs / 347 µs / 56 µs |
| `schedule/empty_systems_no_pool` | 1 / 10 / 100 systems | 0.27 µs / 2.9 µs / 60 µs per run |
| `schedule/three_independent_systems` | 100 000 each | no pool 1.20 ms, pool of one 1.21 ms |
| `commands/spawn_with_two_components` | 10 000 | 6.2 ms |
| `events/send_and_read_10k_counters` | 10 000 | 2.2 µs: the floor, events that are a counter, both loops vectorized |
| `events/one_event_per_entity_10k` | 10 000 | 49 µs (a query, one send per entity, a reader that looks at each: about 5 ns per event) |
| `scene/save_scene` against `capture_generic` | 10 000 objects, 4 components | 23.0 ms against 28.2 ms |
| `scene/load_scene` against `apply_generic` | same | 33.3 ms against 35.9 ms |
| `scene/json_text_load` | same | 128 ms (about 95 ms of it is reading the text) |
| `transform_propagation/full_walk_nothing_changed` | 100 000 | 9.4 ms |
| `transform_propagation/incremental_nothing_changed` | 100 000 | 0.42 ms |
| `transform_propagation/incremental_1_percent_of_subtrees_moved` | 100 000 | 0.70 ms |
| `transform_propagation/incremental_every_object_moved` against `full_walk_every_object_moved` | 100 000 | 14.9 ms against 13.6 ms (moving the objects alone: 2.4 ms) |

What the numbers showed, and what changed because of them:

* **`despawn` of many siblings is quadratic.** Taking an entity out of its parent's list of children (or the roots)
  is a pass over that list, because the order of children is part of the contract. 100 000 roots despawned one by one
  take 1.6 s. `World::despawn_many` (and `Commands::despawn_many`) clean each list once: 33 ms for the same job.
  `despawn` itself is unchanged and documented as O(siblings).
* **The first incremental propagation was about three times slower than a full walk when every object moved** (35 ms
  against about 12 ms in the first measurement). E8 said they were the same; that comparison was wrong (it compared
  with the first full walk, which also adds the components). Propagation now falls back to the full walk when more than
  a third of the objects changed, and the two are within about 10 % of each other (14.9 ms and 13.6 ms).
* **Queueing deep hierarchies would have been quadratic** (the depth of every queued object was found by walking up).
  This one was found by reading the code, not measured before the fix. Depths are remembered now, and the test that
  propagates, saves, loads and despawns a chain of 100 000 levels takes about a second.
* Left as they are, measured: recording a change costs about a fifth more than writing without recording on a loop that
  only writes (under 1 ns per entity); the machinery of a schedule costs about 0.6 µs per system per run (60 µs for 100
  systems, so the wave plan is recomputed every run and is not free; at 60 frames per second that is 0.4 % of a frame
  for 100 systems); `Changed` over unchanged data costs a mask pass (56 µs for 100 000 entities).
* Not explained: `query/write_1_through_mut`, which only adds a constant to one field, takes about 2.6 times as long
  per entity as `query/write_2_read_1`, which reads two more columns. It is reproducible, so it is not noise; it is not
  in the table and I have not found the reason.

### Hardening

| What | How it is covered |
|:-----|:------------------|
| A system panics | The panic goes on to the caller, but `World::update` puts the schedule back first (it used to be lost), resources and the entity table are intact, the commands that the stage had recorded are dropped and the entity count is unchanged (`tests/hardening.rs`). On a pool the other systems of the wave finish; without one the ones after the panicking system do not run. |
| Entity slots | The slot index is a `u32`; running out is a clear panic (`expect`), not a silent wrap. A slot whose generation counter is used up is retired, as before. |
| Deep hierarchies | Every walk is iterative; propagation remembers depths. 100 000 levels are propagated (full and incremental), queried, reparented (a cycle is refused), saved, loaded and despawned; 20 000 children of one parent likewise. |
| Hostile scene data | 600 random byte-level mutations of a valid scene document (flipped, cut, doubled, inserted structure characters, repeated persistent ids, out-of-range digits) never panic; when the load is refused nothing of it remains: not an object, not an archetype. |
| Long mixed runs | 80 frames of spawning, despawning, reparenting, events, change-driven reactions and propagation on no pool, on one worker and on three give the same world after every frame (compared by names, since persistent ids are random) and pass `check_integrity` each frame. |
| Miri | See below. |

Known limits, not fixed: the events that wait in the inbox of `receive_events` and in a queue that no frame advances are
not bounded (a flood of bus events with no frames running grows memory); `despawn` of one sibling is O(siblings); the
wave plan is recomputed on every run; the masks of `Added`/`Changed` allocate per archetype per walk.

### Miri

`cargo miri test -p ecs` for the library tests and every test file but one passes (see `PROGRESS.md` for the exact
list and the toolchain); random tests use small worlds under `cfg(miri)`. The one left out is
`conformance::passes_the_conformance_suite`: the suite of `object-system`, run on `World`, takes longer than fifteen
minutes under Miri on the machine used here; the other tests of that file were run. The `Miri` workflow lists the crate.

### The FFI decision

**Decision (D52): the ECS world gets no C ABI now.** The C++ side (editor, renderer) will reach worlds through the
model-neutral object surface, once, after `oop` exists, and not through ECS types.

* What C++ needs is what `Scene` and `SceneData` already say: objects, names, flags, hierarchy, components as values
  (for an inspector), and for drawing the world matrix of each object and what to draw with it. All of that is
  independent of the model, so one C ABI over `Scene` (an opaque handle, `cv_scene_*` functions, component values as
  JSON text or `SceneData` chunks, a batch export of ids and matrices) serves ECS and `oop` worlds. Building it now
  for `World` alone would be built twice.
* What is specific to ECS (queries, systems, commands, change ticks, resources, events) is made of Rust generics and
  closures. A C ABI would need runtime type descriptors for all of it, and a C++ function running over a query would
  run outside the scheduler's access sets, which breaks the guarantee that two running systems never share a column.
  So there are **no C++ systems**; native extension goes through the `plugin` and `scripting` crates later.
* Frames: the renderer should read a per-frame, read-only *extract* of what to draw (ids, matrices, mesh and material
  references) that Rust produces after propagation, not pointers into columns, which move whenever an entity changes
  archetype. How that extract looks is decided when the renderer is joined to the world.
* Constraints for the later API: a handle is used from one thread at a time (the thread that runs `update`, between
  updates); no pointer into a world outlives the call that returned it; values cross as text or copied buffers.

### Decisions of E9

| # | Decision |
|:--|:---------|
| D47 | Benchmarks are criterion, in `benches/ecs_bench.rs`, run by hand or by the manual `Benchmarks` workflow; no number is asserted in a test except one generous bound (100 000 siblings despawned in a second), because timings on shared machines are not stable. |
| D48 | `World::despawn_many` and `Commands::despawn_many` are the linear way to remove many siblings. Children stay in a `Vec` because their order is part of the contract; a single `despawn` stays O(siblings) and says so. |
| D49 | `propagate_transforms` falls back to the full walk when more than a third of the objects are dirty; the incremental path stays the default for sparse change. |
| D50 | A panicking system does not take the schedule with it; the pending commands of the failed stage are dropped, not applied (a half-applied stage would be worse than a missing one). |
| D51 | Under `cfg(miri)` the random tests shrink to what Miri can finish in minutes; the full sizes run natively. |
| D52 | No FFI for `ecs` now (above). |
| D53 | Not in E9: caching the wave plan, a bounded inbox for bus events, an O(1) removal from the list of children (it needs another representation of the order), a typed scene codec without `Value`, `RemovedComponents`, `Or` filters, `oop`. |

## Not yet

`oop` in full, after `ecs` is settled; the model-neutral C ABI over `Scene` (D52); the renderer's extract of the world;
`Or` filters, removal detection, a faster scene codec and a cached wave plan if they turn out to be needed.

## Tests

```sh
cargo test -p ecs
```

* `tests/conformance.rs` runs the suite of `object-system` against `World`.
* `tests/hardening.rs` covers E9: a panicking system (on a pool and without), 100 000-level hierarchies, damaged scene
  text, a long mixed run on a pool, and `despawn_many`.
* `tests/change_detection.rs` and `tests/incremental_transform.rs` cover E8: added versus changed since a checkpoint,
  `Mut` marking only written rows, `Ref`, `bypass_change_detection`, ticks surviving archetype moves, filters
  combined with `With`/`Without` and with each other, `Changed<T>` next to `&mut T`, a reader before and after a
  writer in a schedule, a system's own changes, `Query::len`, the conflict graph, resources, a pool against no pool,
  a random sequence of operations against a model that counts steps, and incremental propagation: what it rewrites,
  where it stops, new/reparented/removed objects, a bypassed change, and equality with the recursive definition after
  random changes.
* `tests/scene_io.rs` covers E7: `save_scene` against `capture` and `load_scene` against `apply` on random worlds
  (also with children before parents), JSON text, `World` -> `ReferenceScene` -> `World`, the atomic failures (unknown
  type, type unknown to the world, wrong shape, taken uuid, a loop; each in the last object, with an event counter),
  loading into a world with free slots, the archetype count, the announced events, no resources and no `GlobalTransform`
  in a scene, and a 5 000-level hierarchy.
* `tests/hierarchy.rs` and `tests/transform.rs` cover E6: the hierarchy view against the `Scene` trait on random forests,
  the `Hierarchy` parameter, propagation against the recursive definition (exact), the transient `GlobalTransform`
  (not listed, not saved, no events), reparenting that keeps the world transform, exclusive systems as barriers, and
  that a pool gives the same matrices as no pool.
* `tests/resources.rs` and `tests/events.rs` cover E5: the world's resource API, `Res`/`ResMut` and their `Option` forms,
  skipped systems, conflicts and waves, commands for resources and events, event lifetime and cursors, the bridge to the
  bus, and that a pool gives the same world as no pool.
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
