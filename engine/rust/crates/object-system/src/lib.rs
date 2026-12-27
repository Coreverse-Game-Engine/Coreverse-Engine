//! `object-system` — the small contract that the ECS and the classic OOP object model have in common.
//!
//! A Coreverse project chooses its [`ObjectModel`] when it is created. The editor, the scene files and the
//! tools must work with both without knowing which one they hold, and each model must stay free to be what it
//! is. This crate is the **minimal common surface** between them, and nothing more: the model-specific crates
//! (`ecs`, later `oop`) depend on it, never the other way round, and never on each other.
//!
//! # What is here (milestone O1)
//!
//! * [`ObjectModel`]: `Ecs` or `Oop`, with the text (`"ecs"`, `"oop"`) a project manifest stores.
//! * [`ObjectId`] (a runtime id: slot and generation) and [`ObjectUuid`] (a persistent id for files).
//! * [`Scene`]: the object-safe trait of a world of objects: create and destroy objects, names, enabled flags,
//!   a parent/child hierarchy, components reached through reflection, one `update` per frame, events on an
//!   [`event::EventBus`]. [`SceneExt`] adds typed shortcuts, [`ComponentRegistrar`] the compile-time part
//!   (teaching a scene a component type). The rules every model must follow are written on [`Scene`] and
//!   tested by the `conformance` suite (feature `testing`).
//! * [`Transform`]: the one component both models agree on, plain data.
//! * [`events`]: what a scene announces.
//! * [`SceneData`] with [`capture`] and [`apply`]: the model-neutral form of a scene (also as a
//!   [`serialization::Value`] and as JSON text). A scene saved from one model can be loaded into the other.
//!
//! # What is deliberately not here
//!
//! Queries, archetypes, systems, schedules, virtual methods, behaviours, inheritance: all of that is the
//! model's. The [`Scene`] trait is for tools and boundaries (the editor's hierarchy and inspector, saving and
//! loading, scripting hooks), where one dynamic call per operation is cheap; a game's hot loops use the
//! model's own types and never go through it.
//!
//! # Testing a model
//!
//! With the `testing` feature there are two more modules: `reference`, a deliberately simple scene that is
//! the oracle other models are compared with, and `conformance`, the tests every model has to pass:
//! `conformance::run_all(|| MyScene::new())`.

pub mod data;
pub mod error;
pub mod events;
pub mod frame;
pub mod id;
pub mod model;
pub mod object_ref;
pub mod scene;
pub mod transform;

#[cfg(any(test, feature = "testing"))]
pub mod conformance;
#[cfg(any(test, feature = "testing"))]
pub mod reference;

pub use data::{
    ComponentData, FORMAT_NAME, FORMAT_VERSION, ObjectData, SceneData, SceneDataError, apply,
    capture,
};
pub use error::{SceneError, SceneResult};
pub use frame::FrameContext;
pub use id::{ObjectId, ObjectUuid};
pub use model::{ObjectModel, UnknownObjectModel};
pub use object_ref::ObjectRef;
pub use scene::{
    Component, ComponentRegistrar, ObjectDesc, Scene, SceneExt, register_standard_components,
};
pub use transform::{GlobalTransform, Transform};
