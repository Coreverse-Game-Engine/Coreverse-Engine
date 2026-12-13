//! `oop` — the classic object model of the Coreverse Engine (milestone O2, a spike).
//!
//! In this model the world is a tree of **objects**; an object has a name, a persistent id, an enabled flag, and
//! **components**; a component that also implements [`Behaviour`] is updated every frame. That is the whole model:
//! there is no inheritance, because Rust has none and because a behaviour that is a component is exactly what
//! the ECS side can convert to (a system over one component).
//!
//! [`OopScene`] implements the [`Scene`](object_system::Scene) and
//! [`ComponentRegistrar`](object_system::ComponentRegistrar) traits of `object-system` and passes its
//! [`conformance`](object_system::conformance) suite, which is what the spike set out to show: the common
//! surface fits a model that is not the ECS. It deliberately does **not** depend on the `ecs` crate.
//!
//! This is a spike: it is small and simple (a table of slots, components in a `Vec`), written to test the
//! surface of `object-system` before that surface is frozen, not to be fast. See `docs/src/oop.md` for what it
//! found.

mod behaviour;
mod scene;

pub use behaviour::{Behaviour, UpdateContext};
pub use scene::OopScene;
