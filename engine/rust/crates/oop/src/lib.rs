//! `oop` — the classic object model of the Coreverse Engine (plan milestone O8: transforms and scenes).
//!
//! In this model the world is a tree of **objects**; an object has a name, a persistent id, an enabled flag, and
//! **components**; a component that also implements [`Behaviour`] is updated every frame and told when it starts, is
//! disabled and goes away. That is the whole model:
//! there is no inheritance, because Rust has none and because a behaviour that is a component is exactly what
//! the ECS side can convert to (a system over one component).
//!
//! [`OopScene`] implements the [`Scene`](object_system::Scene) and
//! [`ComponentRegistrar`](object_system::ComponentRegistrar) traits of `object-system` and passes its
//! `object_system::conformance` suite, which is what the spike set out to show: the common
//! surface fits a model that is not the ECS. It deliberately does **not** depend on the `ecs` crate.
//!
//! The crate is built in milestones. O2 was a spike that tested the surface of `object-system`; O4 made its core
//! solid: fixed update rules, safety against a panicking behaviour, and
//! [`check_integrity`](OopScene::check_integrity); O5 added the life of a behaviour and deferred
//! [`Commands`]. O6 added fixed and late updates and priorities; O7 added searches, resources and events; O8 added world transforms and
//! saving and loading. See `docs/src/oop.md`.

mod behaviour;
mod commands;
mod scene;

pub use behaviour::{Behaviour, UpdateContext};
pub use commands::{CommandError, Commands, ObjectTarget};
pub use scene::OopScene;
