//! `ecs` — the entity-component-system world of the Coreverse Engine (milestone E1: storage core).
//!
//! A [`World`] holds **entities** ([`Entity`]: a slot and a generation) with **components** (values of reflected
//! types). Entities with the same set of component types are stored together in an **archetype**, one column per
//! type, so adding or removing a component moves the entity to another archetype. All of it is safe Rust:
//! columns are `Vec<T>` behind an object-safe trait.
//!
//! This milestone is the storage core and the object-model contract:
//!
//! * the typed API of [`World`] (`spawn`, `despawn`, `insert`, `get`, `get_mut`, `remove`, `has`), with the
//!   component registry ([`ComponentId`]) it needs;
//! * `World` implements the [`Scene`](object_system::Scene) and
//!   [`ComponentRegistrar`](object_system::ComponentRegistrar) traits of `object-system` and passes its
//!   `object_system::conformance` suite, and the same random sequences of operations as the
//!   reference scene, so the editor and the scene files use it like any other model.
//!
//! Queries, deferred commands, systems with their scheduler, resources, change detection, the hierarchy as part of
//! the storage, and benchmarks come in later milestones (E2 onwards). It depends on `object-system`, never on
//! `oop`.

mod archetype;
mod column;
mod component;
mod entity;
mod scene;
mod world;

pub use component::ComponentId;
pub use entity::Entity;
pub use world::World;
