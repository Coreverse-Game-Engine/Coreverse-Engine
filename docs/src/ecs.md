# ECS world (`ecs`)

`engine/rust/crates/ecs` is the entity-component-system model of the engine, the one a project chooses with
`object_model = "ecs"` (see [Object system](object-system.md)). It is built in milestones; this page describes **E1**,
the storage core. The crate depends on `object-system` (and `ccore`, `event`, `reflection`), never on `oop`, and has no
`unsafe` code.

## What E1 contains

A `World` holds **entities** with **components** (values of reflected types). Entities with exactly the same set of
component types are stored together in an **archetype**, one column per type, so adding or removing a component moves
the entity to another archetype.

| Item | Purpose |
|:-----|:--------|
| `Entity` | A slot index and a generation (a wrapper of `ccore::GenerationId`). Valid until the entity is despawned; stale afterwards even if the slot is reused. Converts to and from `object_system::ObjectId` without loss. |
| `ComponentId` | A component type of one world: a small number in the order of registration; archetypes sort their components by it. |
| `World` | Entities, the component registry and the archetypes. `spawn`, `spawn_desc`, `despawn`, `insert`, `get`, `get_mut`, `remove`, `has`, `register`, `component_id`, `entities`, `len`, `archetype_count`, `component_type_count`, `check_integrity`. |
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
| D5 | `Scene::update` does nothing until the systems of E4 exist. |

## Not in E1

Queries (E2), deferred commands (E3), systems and the scheduler on `threading` (E4), resources and events (E5),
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
* Unit tests cover the columns, the registry and the entity id.
