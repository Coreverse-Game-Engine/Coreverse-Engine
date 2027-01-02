# Classic object model (`oop`)

`engine/rust/crates/oop` is the classic object model of the engine, the one a project chooses with
`object_model = "oop"` (see [Object system](object-system.md)). It is at milestone **O10** (the project manifest and the [C ABI](ffi.md#scene-functions)); the crate itself is at **O9**: the O2 spike, which
tested the surface of `object-system`, now has a solid core (fixed update rules, safety against a panicking
behaviour, a self-check), the life of a behaviour, deferred commands, update phases with fixed steps and
priorities, and searches, resources and events for behaviours, world transforms, and saving and loading. It has been hardened for very deep and very wide scenes
and is clean under Miri.

The crate depends on `object-system` (and `event`, `reflection`), never on `ecs` (only its tests do, to move scenes between the two). It has no `unsafe` code.

## The model

The world is a tree of **objects**. An object has a name, a persistent id, an enabled flag and **components**
(reflected values, at most one per type). A component that also implements `Behaviour` is updated once per frame:

```rust
pub trait Behaviour: Component {
    const PRIORITY: i32 = 0;
    fn on_enable(&mut self, cx: &mut UpdateContext<'_>) {}
    fn on_start(&mut self, cx: &mut UpdateContext<'_>) {}
    fn fixed_update(&mut self, cx: &mut UpdateContext<'_>) {}
    fn update(&mut self, cx: &mut UpdateContext<'_>) {}
    fn late_update(&mut self, cx: &mut UpdateContext<'_>) {}
    fn on_disable(&mut self, cx: &mut UpdateContext<'_>) {}
    fn on_destroy(&mut self, cx: &mut UpdateContext<'_>) {}
}
```

There is no inheritance. A behaviour is an ordinary component (so it is saved, shown by the inspector and moved to the
other model like any other) with an `update` method; it is what the ECS would call one system over one component,
which keeps converting between the models mechanical (`aose`).

| Item | Purpose |
|:-----|:--------|
| `OopScene` | The scene. Implements `Scene` and `ComponentRegistrar`; reports `ObjectModel::Oop`. `register_behaviour::<T>()` registers a type and makes it a behaviour (registering it again, also first as a plain component, is fine). |
| `Behaviour` | A component with `update(&mut self, &mut UpdateContext)`. |
| `OopScene::check_integrity` | Checks the scene's bookkeeping, for tests and diagnostics; linear in the size of the scene. |
| `OopScene::set_fixed_timestep`, `set_max_fixed_steps`, `fixed_alpha` | The fixed steps of `fixed_update`. |
| `find`, `find_all`, `find_in_children`, `find_in_parents`, `find_by_name`, `find_child` | Searches, on `OopScene`. |
| `insert_resource`, `resource`, `resource_mut`, `remove_resource`, `resource_scope` | Resources, on `OopScene`. |
| `send_event`, `events`, `receive_bus_events` | Events, on `OopScene`. |
| `OopScene::destroy_many` | Destroys many objects and their descendants at once. |
| `Commands`, `ObjectTarget`, `CommandError` | Changes recorded to be made later (`cx.commands()`, `OopScene::commands`). |
| `UpdateContext` | What a behaviour is given: `object()` (the object it is on), `frame()` (the `FrameContext`), `scene()` (the whole `OopScene`), `commands()` (changes to make later), and short forms `get`, `get_mut` (own object), `resource`, `resource_mut`, `send_event`, `events`. |

## The life of a behaviour

All methods have an empty default. **Nothing is called until the scene is updated**, so a scene that is
only edited (in the editor) runs no game code.

| Method | When | Then |
|:-------|:-----|:-----|
| `on_enable` | at the start of an update in which the object is active: the first time, and after every `on_disable` | |
| `on_start` | once, after the first `on_enable` | every newly active behaviour has had `on_enable` |
| `fixed_update` | zero or more times per update while active, once per fixed step | |
| `update` | every update while active | |
| `late_update` | every update while active, after every `update` | |
| `on_disable` | the object stops being active (`set_enabled`, `set_parent`), or the component is about to go | inside the call that causes it |
| `on_destroy` | the component or its object is about to go, if it was ever enabled | the object is still alive |

* An update goes through its list once per phase (see below).
* Destroying a subtree ends lives children before parents, and within an object last added first; each behaviour gets
  `on_disable`, then `on_destroy`.
* **While a method of a behaviour runs, its object cannot go away.** Destroying it (or an ancestor) takes effect when
  the method has returned. A behaviour that removes its own component or disables its own object hears about it
  after its method returns.
* **An object being destroyed is frozen**: no component is added or removed, it is not moved, and nothing is created
  or moved below it (`SceneError::Unsupported`).
* A **panic** in `on_disable`, `on_destroy` or an event handler during them does not stop the operation: it
  completes, then the panic reaches the caller.
* Very long chains (an `on_destroy` that destroys the next object, and so on) are not run recursively past a fixed
  depth; the rest is done when the outer callbacks have returned.
* Dropping a scene calls nothing. The state of a life is not saved: after loading, it begins again.

## Commands

`cx.commands()` records changes (`spawn`, `destroy`, `add`, `remove`, `set_enabled`, `set_parent`) instead of making
them. `spawn` returns the new object's persistent id, which later commands can name.

* Recorded during an update, they are applied **after every behaviour has run**, in order. Recorded by a callback of
  an operation outside an update, they are applied before that operation returns.
* `destroy` commands that follow one another are done as one `destroy_many`: every behaviour of all of them is told
  before any object is removed.
* A refused command is skipped; `OopScene::take_command_errors` returns the refusals since the last update started.
  Destroying an object that is already gone is not an error.
* If a behaviour panics, the commands not yet applied are dropped (as the ECS does with a stage's commands).

## What `Scene::update` does

An update lists the behaviours of the active objects and goes through that list once per phase:

```text
on_enable → on_start → fixed_update × due steps → update → late_update → deferred commands
```

**Order within a phase:** higher `Behaviour::PRIORITY` first (the default is 0). Equal priorities run in
**hierarchy order**: an object before its children, siblings in the order they were attached, the behaviours of one
object in the order they were added. The same scene and the same deltas always give the same calls in the same
order. Priorities do not change the order of `on_disable` and `on_destroy`.

**Fixed steps.** The scene saves up `delta_seconds` and runs `fixed_update` once for every full step: 1/60 s unless
changed with `set_fixed_timestep`. In `fixed_update`, `cx.frame().delta_seconds` is the step and `elapsed_seconds`
the time of all steps so far. At most `set_max_fixed_steps` steps (8) run in one update and the time beyond is
dropped, so a slow frame does not make the next one slower. `fixed_alpha` says how far into the next step the scene
is. Time is counted in whole nanoseconds.

Objects that are not active are skipped. Through `cx.scene()` a behaviour may change other objects, create and
destroy objects (also its own) and add and remove components.

**What an update runs is listed when it starts.** A change made during the update can take entries from that list but
never adds one:

| During an update | Effect on this update |
|:-----------------|:----------------------|
| an object or a behaviour component is added | first runs in the next update |
| a component is removed and added again | it is a new component: first runs in the next update |
| an object is destroyed or a component removed | skipped from then on |
| an object is disabled and enabled again before its turn | its behaviours wait for the next update |
| an object (or an ancestor) is disabled | skipped from then on, also the object's own later behaviours |
| an object is enabled | first runs in the next update |
| an object is moved in the hierarchy | keeps its place in the order; whether it is active is read when its turn comes |

* A behaviour reaches **its own component** only through `&mut self`: while it runs, the scene still lists the
  component (`has_component` is true) but refuses to hand it out (`SceneError::ComponentBusy`). For the same reason a
  scene cannot be captured from inside a behaviour.
* A behaviour cannot call `update`: it is refused with `SceneError::Unsupported`.
* **A panic** in a behaviour reaches the caller of `update`. The component is put back first, with whatever it had
  changed; the rest of that update does not run; the scene stays usable. This needs unwinding (not `panic = "abort"`).

## Working with other objects

**Typed access.** `scene.get::<T>(id)`, `get_mut`, `add`, `remove` and `has` come from `object-system`'s `SceneExt`;
`cx.get::<T>()` and `cx.get_mut::<T>()` reach the other components of the behaviour's own object.

**Searches** go in hierarchy order and also find disabled objects. They walk the objects they cover: keep the result
as an `ObjectRef` instead of searching in every update.

**Resources** hold what belongs to no object, such as a score, the input or a service: one value per type, not saved
with the scene. `resource_scope` lends one out together with the scene, to change both at once.

**Events.** `send_event` puts an event aside; during the **next** update every behaviour can read it with
`events::<E>()`, and then it is gone. So who hears it does not depend on who runs first. Read events in `update` or
`late_update`: `fixed_update` runs any number of times per update and would see them that often.

A handler of an `EventBus` cannot reach the scene, so the scene collects for it: after
`receive_bus_events::<E>(&bus)`, what is published on the bus (the scene's own events included) is readable from the
next update on. Dropping the scene, or `stop_receiving_bus_events`, unsubscribes. Unlike the ECS, where each reader
keeps its own place in a buffer of two frames, an event here is readable for exactly one update.

`tests/mini_game.rs` is a small game that uses the public API only.

## Transforms

The names are those of the ECS, and so is the arithmetic (`parent_world * local`).

| Method | What it does |
|:-------|:-------------|
| `propagate_transforms` | Computes the world transform of every object with a `Transform`. An object without one passes its parent's matrix on. |
| `global_transform(id)` | What the last propagation computed; `None` without a `Transform` then. |
| `compute_global_transform(id)` | The world transform now, from the object and its ancestors. |
| `set_parent_keeping_world_transform` | Moves an object and changes its `Transform` so that it stays where it is. |

`update` propagates at its end, after the deferred commands; a behaviour that needs a value that includes this
update's movement asks `compute_global_transform`. After changing a scene outside an update, call
`propagate_transforms`. Unlike in the ECS, the world transform is not a component: it is not found by searches and
`get::<GlobalTransform>` does not give it.

## Saving, loading and the other model

`save_scene` and `load_scene` are `object-system`'s `capture` and `apply`; `load_scene` also propagates the
transforms. Data saved by either model loads into either, if the component types are registered.

* **The order of an object's components is kept** by the classic model, because behaviours of equal priority run in
  that order. The ECS has no such order: a scene that went through it comes back with the components of each object
  in the order of their type paths. Where the order between two behaviours matters, give them different `PRIORITY`s.
* Resources, events, the state of a behaviour's life and the fixed-step clock are not part of a scene.

`tests/cross_model.rs` moves random scenes to the real ECS and back and compares the data and the world transforms.

## What the spike found

The point of O2 was to find out whether the common surface fits. It does:

1. **The `Scene` contract needed no change.** `OopScene` passes `conformance::run_all` as it is, and the cross-model
   tests (below) pass too. The ECS flavour of the reference scene did not leak into the contract.
2. **Behaviours stay out of the surface.** Making a behaviour a component gives the editor, the scene files and the
   other model what they need (the data), while running it is the model's business. `register_behaviour` is a method
   of `OopScene`, not of `ComponentRegistrar`.
3. **Registration is generic, so it is not available through `dyn Scene`** (decision D7 of `object-system`). The host
   builds the concrete scene, registers the component types, and only then boxes it as `Box<dyn Scene>` and hands it
   to the editor or to `apply`. One routine generic over `R: ComponentRegistrar` serves both models; a model-specific
   extra (such as `register_behaviour`) is called by model-specific code. The `ecs` crate has to follow the same
   shape.
4. **A scene moves between the models.** Captured from an `OopScene`, applied to the reference scene (standing in for
   the other model) and back to a fresh `OopScene`, the objects and components are equal, and the behaviours run
   again, continuing from the saved state.

## Size and speed

* Whether an object is active is stored, not looked up through its ancestors, so the depth of the hierarchy does not
  make an update slower. Enabling, disabling and moving an object update the objects below it.
* `destroy_object` goes through the list of its siblings. To remove many children of one object use `destroy_many`
  (or `destroy` commands), which goes through each list once. It checks every id first: if one is not alive, nothing
  is destroyed. Called from inside a behaviour's callback it destroys one object after the other.
* The world transforms are computed only if a `Transform` or the hierarchy may have changed since the last time;
  then for the whole scene.
* Every phase visits every behaviour of the schedule, also one that did not write that method (Rust cannot tell
  whether a default method was overridden). That costs little per behaviour but is paid again for every fixed step.

The benchmarks (`cargo bench -p oop`) cover an update, disabling and enabling, propagation and `destroy_many` on wide
and deep hierarchies of 1 000 and 10 000 objects.

## Tests

```sh
cargo test -p oop
cargo +nightly miri test -p oop
```

| File | What it covers |
|:-----|:---------------|
| `tests/conformance.rs` | The suite of `object-system` against `OopScene`. |
| `tests/behaviours.rs` | The order of an update, active and inactive objects, the frame, changes made by behaviours, moving a scene to the other model and back. |
| `tests/update_rules.rs` | The table above, the refused nested update and the panicking behaviour. |
| `tests/lifecycle.rs` | The life of a behaviour and deferred commands. |
| `tests/phases.rs` | Phases, priorities and fixed steps. |
| `tests/behaviour_api.rs` | Searches, resources and events. |
| `tests/mini_game.rs` | A small game written with the public API. |
| `tests/transforms.rs` | World transforms, moving in place, the order of components after loading. |
| `tests/cross_model.rs` | Scenes moved to the ECS and back. |
| `tests/hardening.rs` | Scenes 20 000 objects deep and wide (60 under Miri), `destroy_many`. |
| `tests/differential.rs` | Random operations on `OopScene` and the reference scene, compared after every step. |
| `tests/chaos.rs` | Behaviours that change the scene at random and sometimes panic; `check_integrity` after every change. |
| `src/scene/integrity.rs` | `check_integrity` finds deliberately broken bookkeeping. |
