//! `ecs` — the entity-component-system world of the Coreverse Engine (milestones E1: storage core, E2: queries, E3: deferred commands).
//!
//! A [`World`] holds **entities** ([`Entity`]: a slot and a generation) with **components** (values of reflected
//! types). Entities with the same set of component types are stored together in an **archetype**, one column per
//! type, so adding or removing a component moves the entity to another archetype. All of it is safe Rust:
//! columns are `Vec<T>` behind an object-safe trait.
//!
//! The crate is built in milestones. So far it has the storage core and the object-model contract (E1), queries
//! (E2) and deferred commands (E3):
//!
//! * the typed API of [`World`] (`spawn`, `despawn`, `insert`, `get`, `get_mut`, `remove`, `has`), with the
//!   component registry ([`ComponentId`]) it needs;
//! * `World` implements the [`Scene`](object_system::Scene) and
//!   [`ComponentRegistrar`](object_system::ComponentRegistrar) traits of `object-system` and passes its
//!   `object_system::conformance` suite, and the same random sequences of operations as the
//!   reference scene, so the editor and the scene files use it like any other model;
//! * queries ([`World::query`], [`World::query_mut`] and their siblings): `&T`, `&mut T`, [`Entity`],
//!   `Option<&T>` and tuples as data, [`With`] and [`Without`] as filters, and the [`Access`] set of a query that a
//!   scheduler can compare, all in safe code.
//!
//! * deferred commands ([`Commands`], [`World::apply_commands`]): spawn, despawn, insert, remove and hierarchy
//!   changes recorded while the world is borrowed (for instance by a query) and applied later, in order.
//!
//! Systems with their scheduler, resources, change detection, the hierarchy as part of the storage, and
//! benchmarks come in later milestones (E4 onwards). It depends on `object-system`, never on
//! `oop`.

mod access;
mod archetype;
mod column;
mod commands;
mod component;
mod entity;
mod query;
mod scene;
mod world;

pub use access::{Access, QueryError, RawAccess};
pub use commands::{
    CommandError, CommandFailure, CommandReport, Commands, EntityCommands, EntityTarget,
    PendingEntity,
};
pub use component::ComponentId;
pub use entity::Entity;
pub use query::{
    ArchetypeView, ColumnSet, OptionalIter, Prepare, QueryData, QueryFilter, QueryIter,
    ReadOnlyQueryData, With, Without, Zip1, Zip2, Zip3, Zip4, Zip5, Zip6, Zip7, Zip8,
};
pub use world::World;
