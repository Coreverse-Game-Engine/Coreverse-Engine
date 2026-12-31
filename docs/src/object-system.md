# Object system

`engine/rust/crates/object-system` is the small contract that the two object models of the engine have in common.
A Coreverse project chooses its model when it is created, **ECS** (entities, components, systems) or classic
**OOP** (objects that own components and behaviours), and keeps it. The editor, the scene files and the tools have
to work with both without knowing which one they hold, and each model has to stay free to be what it is. This crate
is the minimal surface between them. It is being built in milestones; this page describes **O1**.

The model-specific crates (`ecs`, later `oop`) depend on `object-system`, never the other way round, and never on
each other. Subsystems (`physics`, `animation`, `audio`, the renderer's scene extraction) are meant to keep a core
that works on plain data and to get one thin adapter per model, as a Cargo feature (`ecs`, `oop`); features are
additive, so the editor can switch both on.

The crate uses `ccore`, `event`, `math`, `reflection` (with its `math` feature), `serialization` (with its `math`
feature), `thiserror` and `uuid`, has no `unsafe` code, and has one feature: `testing`.

## What is there

| Item | Purpose |
|:-----|:--------|
| `ObjectModel` | `Ecs` or `Oop`. `as_str()` gives the text a project manifest stores (`"ecs"`, `"oop"`); `FromStr` reads it without regard to case; reflected. |
| `ObjectId` | A runtime id (slot index and generation, a wrapper of `ccore::GenerationId`). Valid until the object is destroyed, then stale even when the slot is reused. Never saved. |
| `ObjectUuid` | A persistent id (UUID, made with `ccore::define_persistent_id!`). Unique in a scene, never nil, what saved data uses to refer to an object. |
| `Scene` | The object-safe trait of a world of objects (below). |
| `SceneExt` | Typed shortcuts over the by-key methods: `has::<T>`, `get::<T>`, `get_mut::<T>`, `add(object, value)`, `remove::<T>`. Implemented for every scene, `dyn Scene` included. |
| `ComponentRegistrar` | The part of a scene that needs the component type at compile time: `register_component::<T>()`. Idempotent. `register_standard_components` registers `Transform`. |
| `Component` | Any `Typed + Send + Sync + 'static` type (a blanket implementation; nothing to implement). |
| `ObjectDesc` | What to create an object with: name, parent, uuid, enabled; built with `new`, `with_parent`, `with_uuid`, `disabled`. |
| `Transform` | The one component both models agree on: `translation`, `rotation`, `scale`, plain data, `T * R * S`. `to_matrix`, `from_matrix`, `transform_point`, `mul_transform`. |
| `GlobalTransform` | The world matrix of an object. Derived data and `transient`: each model computes it, no scene saves it (D9). |
| `ObjectRef` | A saveable reference from a component to another object, held as its persistent id. `resolve(&scene)` finds it; `ObjectRef::NONE` refers to nothing (D10). |
| `FrameContext` | What one `Scene::update` is told: frame number, delta seconds, elapsed seconds. Plain data; a scene never reads a clock. |
| `events::*` | `ObjectCreated`, `ObjectDestroyed`, `ObjectReparented`, `ObjectRenamed`, `ObjectEnabledChanged`, `ComponentAdded`, `ComponentRemoved`. |
| `SceneError` | Why an operation was refused (`UnknownObject`, `DuplicateUuid`, `NilUuid`, `HierarchyCycle`, `ComponentNotRegistered`, `ComponentExists`, `ComponentMissing`, `ComponentBusy`, `InvalidComponent`, `Unsupported`); converts into `ccore::CoreError`. |
| `SceneData`, `capture`, `apply` | The model-neutral form of a scene (below). |

## The `Scene` contract

`Scene` is for tools and boundaries (the editor's hierarchy and inspector, saving and loading), where one dynamic
call per operation is cheap. It is **not** how a game runs: queries, archetypes, systems, behaviours and update
order belong to the model and use the model's own types. The rules every model has to follow are written on the
trait and tested by the conformance suite:

* **Ids.** An `ObjectId` stays valid until the object is destroyed; afterwards every operation fails with
  `UnknownObject`, even when the slot has been reused for another object.
* **Hierarchy.** At most one parent. `children` and `roots` are in the order the objects were attached: a new object
  goes last, `set_parent` puts a moved object last in its new place, and giving an object the parent it already has
  changes nothing. A loop is refused (`HierarchyCycle`). Destroying an object destroys its descendants, descendants
  first.
* **Components.** At most one component per type and object. A type must be registered before a component of it can
  be added. `add_component` takes a `Box<dyn Reflect>` that is either a value of the type or a dynamic value of its
  shape (what `serialization` reads from a file): the scene builds the real value (`Box<dyn Reflect>::take_or_convert`).
  `component_types` lists each type once, in no particular order. Changing a component through `component_mut`
  announces nothing.
* **Atomicity.** An operation that fails changes nothing.
* **Enabled.** The flag is stored and reported; what a disabled object stops doing is up to the model.
  `is_active` is the flag of the object and all its ancestors.
* **Events.** With an event bus set (`set_event_bus`), every accepted change is announced once, after it is made,
  with `EventBus::publish` (so a handler runs inside the call and cannot reach the scene). No-ops and refused
  changes announce nothing. Destroying announces each object, descendants first, and nothing about components.

## Scene data

`SceneData` describes a scene without naming any model's types: `model`, and a list of `ObjectData` (`uuid`, `name`,
`enabled`, `parent` as a uuid, `components`), where a `ComponentData` is a type path and a `serialization::Value`.

* `capture(&dyn Scene, &TypeRegistry)` reads it out of any scene: parents before children (a depth-first walk with
  an explicit stack, so a very deep hierarchy cannot overflow the call stack), roots and children in order, the
  components of an object sorted by type path, components of `transient` types left out.
* `apply(&mut dyn Scene, &SceneData, &TypeRegistry)` builds the objects in any scene, whatever model saved the data:
  this is how a scene moves from one model to the other. It validates first (`SceneData::validate`: no nil or
  repeated uuid, every parent present, no loop of parents, no component type twice in an object; linear time), and
  if anything fails afterwards it destroys what it made. Data in any order is accepted.
* `to_value` / `from_value` turn it into and from a `Value` (a struct with `format` = `"coreverse-scene"`,
  `version`, `model` and `objects`; a newer version is refused); `to_json_string` / `from_json_str` into and from
  JSON. JSON has one number kind, so a float comes back wider (`F64`) and is narrowed when `apply` binds it to its
  type.

Saving scene data to a file of a project is not part of O1; it belongs to the milestones that own projects and
assets.

## Testing a model

With the `testing` feature there are two more modules:

* `reference::ReferenceScene`: a deliberately simple scene (a table of slots with generations, every component a boxed
  reflected value). It is neither fast nor meant for games; it is the oracle other models are compared with.
* `conformance`: the tests every model has to pass, with fixture components (`Health`, `Label`, `Marker`,
  `Scratch`, `Link`, `Unregistered`). A model runs the whole suite with one line in its own tests,
  `object_system::conformance::run_all(|| MyScene::new())`, where `MyScene` is a `Scene + ComponentRegistrar`; each
  check is also public. The suite covers lifecycle and stale ids, names and flags, uuids, hierarchy and its order,
  subtree destruction, object references, components (also from dynamic values), registration, events, update, scene data (round trip
  through `Value` and JSON, atomic `apply`, any order) and a hierarchy 5000 levels deep.

```sh
cargo test -p object-system --all-features
```

## Decisions

| # | Decision |
|:--|:---------|
| D1 | The surface is object-safe and used at boundaries only; hot paths use the model's own types. The editor chooses the model at run time, an exported game is built for one. |
| D2 | `ObjectId` wraps `GenerationId`, so an ECS entity or an OOP slot converts to and from it without loss; `ObjectUuid` is the only id that is saved. |
| D3 | `Transform` is plain data (an ordinary component). Computing world transforms is each model's job. |
| D4 | Components are reached through `reflection`, so the inspector and the scene files need no model-specific code. |
| D5 | Scene data is neutral and carries the model only as information, which makes it the bridge between the models (and for `aose`). |
| D6 | `capture` and `validate` never recurse, so hostile or very deep data cannot overflow the stack. |
| D7 | Registering a component type is generic and stays off the object-safe trait: the host registers on the concrete scene, then boxes it. One routine generic over `R: ComponentRegistrar` serves both models (found by the `oop` spike, O2). |
| D8 | Behaviours are not part of the surface. The classic model makes a behaviour a reflected component with an update method, so scene data carries it like any component (O2). |
| D9 | `GlobalTransform` is shared, so the renderer's extraction and physics read one type from either model. Computing it stays with each model (D3). It moved here from `ecs`, which re-exports it (O3). |
| D10 | A component refers to another object with `ObjectRef` (the persistent id), never with an `ObjectId`. A reference does not keep its target alive and is not checked when data is loaded (O3). |
| D11 | A component that is in use (a running behaviour) is refused with `ComponentBusy`, not `Unsupported`: the request can succeed later (O3). |
| D12 | `capture` lists the components of an object by type path, unless the scene says their order means something (`Scene::keeps_component_order`, the classic model: behaviours run in that order). `GlobalTransform::relative_to` is the one formula both models use to move an object without moving it in the world (O8). |
