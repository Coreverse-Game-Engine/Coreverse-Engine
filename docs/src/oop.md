# Classic object model (`oop`)

`engine/rust/crates/oop` is the classic object model of the engine, the one a project chooses with
`object_model = "oop"` (see [Object system](object-system.md)). It is at milestone **O2**, which is a **spike**: a
small, simple implementation (a table of slots with generations, components in a `Vec`) written to test the surface
of `object-system` against a model that is not the ECS **before that surface is frozen**. It is not fast and not
finished; the full `oop` crate comes after `ecs` is settled.

The crate depends on `object-system` (and `event`, `reflection`), never on `ecs`. It has no `unsafe` code.

## The model

The world is a tree of **objects**. An object has a name, a persistent id, an enabled flag and **components**
(reflected values, at most one per type). A component that also implements `Behaviour` is updated once per frame:

```rust
pub trait Behaviour: Component {
    fn update(&mut self, cx: &mut UpdateContext<'_>);
}
```

There is no inheritance. A behaviour is an ordinary component (so it is saved, shown by the inspector and moved to the
other model like any other) with an `update` method; it is what the ECS would call one system over one component,
which keeps converting between the models mechanical (`aose`).

| Item | Purpose |
|:-----|:--------|
| `OopScene` | The scene. Implements `Scene` and `ComponentRegistrar`; reports `ObjectModel::Oop`. `register_behaviour::<T>()` registers a type and makes it a behaviour (registering it again, also first as a plain component, is fine). |
| `Behaviour` | A component with `update(&mut self, &mut UpdateContext)`. |
| `UpdateContext` | What a behaviour is given: `object()` (the object it is on), `frame()` (the `FrameContext`), `scene()` (the whole `OopScene`). |

## What `Scene::update` does

Behaviours run in **hierarchy order**: an object before its children, siblings in the order they were attached, the
behaviours of one object in the order they were added. Objects that are not active (disabled, or below a disabled
object) are skipped. Through `cx.scene()` a behaviour may do anything the scene allows (change other objects, create
and destroy objects, also its own, add and remove components), under these rules:

* The order is fixed when the update starts. An object created during an update is first updated in the next one; an
  object destroyed during an update, or a component removed, is skipped from then on.
* A behaviour reaches **its own component** only through `&mut self`: while it runs, the scene still lists the
  component (`has_component` is true) but refuses to hand it out (`SceneError::ComponentBusy`). It is back when the
  behaviour returns, unless the behaviour removed it or its object.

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

What the spike does **not** cover: a behaviour that is added or removed in the middle of the hierarchy while an
update walks it beyond the rules above, start/destroy callbacks (`on_start`, `on_destroy`), update groups or
priorities, fixed-step updates, and performance (the slot table and the `Vec`s are the simplest thing that works).
They belong to the full crate.

## Tests

```sh
cargo test -p oop
```

`tests/conformance.rs` runs the suite of `object-system` against `OopScene`. `tests/behaviours.rs` covers the order of
an update, active and inactive objects, the frame, objects made and destroyed during an update (also an object's own,
and one that has not run yet), a behaviour removing its own component, the refusal to read the running component,
registration as a plain component and then as a behaviour, moving a scene to the other model and back, and the host
registering on the concrete scene before boxing it.
