//! Saving and loading a whole world as [`SceneData`].
//!
//! `object-system` already has a model-independent [`capture`](object_system::data::capture) and
//! [`apply`](object_system::data::apply) that work on any [`Scene`](object_system::Scene), `World` included. They
//! go through the `Scene` trait one object and one component at a time: `apply` adds every component with its own
//! archetype move (an entity with four components walks through four archetypes, and leaves the three in-between
//! ones behind), announces each step, and undoes a failed load by destroying what it made, which announces again.
//! This module is the same operation written for the storage:
//!
//! * [`World::save_scene`] gives exactly the [`SceneData`] that `capture` gives (the tests compare them), but looks
//!   up the registry once per archetype instead of once per component.
//! * [`World::load_scene`] gives the same world as `apply` (the tests compare that too), but works in two phases:
//!   first it checks the data against the world and builds every component value, touching nothing; then it puts
//!   each entity straight into its final archetype, which cannot fail. So a load either happens completely or
//!   changes nothing and announces nothing, and it leaves no archetypes behind that no entity has.
//!
//! **What it does not do is make loading much faster.** Measured once on 50 000 objects with four components each
//! (an unoptimised comparison, not a benchmark): `load_scene` took about 0.17 s against 0.18 s for `apply` in a
//! release build (0.24 s against 0.27-0.29 s in the dev profile), and `save_scene` about the same as `capture`. Most
//! of the time is the conversion of every component to and from a [`Value`](serialization::Value) through
//! reflection, which both paths share (this is what the numbers suggest; it was not profiled). A faster path needs a
//! typed codec that skips `Value`, which is a decision for E9.
//!
//! What a scene holds is the objects: names, flags, hierarchy and the components that are not transient. Resources
//! and events are not part of it (D21), and neither is [`GlobalTransform`](crate::GlobalTransform) (D29); after a
//! load call [`World::propagate_transforms`] (or run the schedule) to have world matrices again.

use std::collections::HashMap;

use object_system::data::{ComponentData, ObjectData, SceneData, SceneDataError};
use object_system::events::{ComponentAdded, ObjectCreated};
use object_system::{ObjectModel, ObjectUuid, SceneError};
use reflection::{Reflect, TypeRegistry};

use crate::archetype::ArchetypeId;
use crate::component::ComponentId;
use crate::entity::Entity;
use crate::world::World;

/// An object whose components are read and built, waiting to be put into the world.
struct Prepared {
    uuid: ObjectUuid,
    name: String,
    enabled: bool,
    parent: Option<ObjectUuid>,
    /// The component types, sorted, without repeats.
    ids: Vec<ComponentId>,
    /// The values, in the order of `ids`.
    values: Vec<Box<dyn Reflect>>,
}

impl World {
    /// The whole world as scene data: every object with its name, flag, parent and components, parents before
    /// their children, roots and children in their order, components sorted by type path. The same as
    /// [`capture`](object_system::data::capture) on this world, with the model [`ObjectModel::Ecs`].
    ///
    /// # Errors
    ///
    /// [`SceneDataError::UnregisteredComponent`] if a component's type is not in `registry`,
    /// [`SceneDataError::ComponentWrite`] if a component cannot be written.
    pub fn save_scene(&self, registry: &TypeRegistry) -> Result<SceneData, SceneDataError> {
        // For each archetype, once: which columns are saved, under which path, in path order.
        let mut plans: Vec<Option<Vec<(usize, &'static str)>>> = vec![None; self.archetypes.len()];
        let mut objects = Vec::with_capacity(self.len());
        let mut stack: Vec<Entity> = self.roots.iter().rev().copied().collect();
        while let Some(entity) = stack.pop() {
            let record = self
                .record(entity)
                .expect("the hierarchy lists live entities only");
            let plan = match &mut plans[record.archetype] {
                Some(plan) => plan,
                slot @ None => slot.insert(self.save_plan(record.archetype, registry)?),
            };
            let archetype = self.archetypes.get(record.archetype);
            let mut components = Vec::with_capacity(plan.len());
            for &(column, path) in plan.iter() {
                let value = serialization::to_value(
                    registry,
                    archetype.columns[column].reflect(record.row),
                )
                .map_err(|source| SceneDataError::ComponentWrite {
                    type_path: path.to_owned(),
                    source,
                })?;
                components.push(ComponentData {
                    type_path: path.to_owned(),
                    value,
                });
            }
            let parent = record.parent.map(|parent| {
                self.record(parent)
                    .expect("the parent of a live entity is alive")
                    .uuid
            });
            objects.push(ObjectData {
                uuid: record.uuid,
                name: record.name.clone(),
                enabled: record.enabled,
                parent,
                components,
            });
            stack.extend(record.children.iter().rev().copied());
        }
        Ok(SceneData {
            model: ObjectModel::Ecs,
            objects,
        })
    }

    /// The columns of an archetype that a scene saves, with the path each is saved under, sorted by path.
    fn save_plan(
        &self,
        archetype: ArchetypeId,
        registry: &TypeRegistry,
    ) -> Result<Vec<(usize, &'static str)>, SceneDataError> {
        let archetype = self.archetypes.get(archetype);
        let mut plan = Vec::with_capacity(archetype.components.len());
        for (column, &id) in archetype.components.iter().enumerate() {
            let info = self.components.info(id);
            if info.transient {
                continue;
            }
            let registration = registry.get_by_key(&info.key).ok_or_else(|| {
                SceneDataError::UnregisteredComponent {
                    type_path: info.key.path().to_owned(),
                }
            })?;
            if registration.info().metadata().is_transient() {
                continue;
            }
            plan.push((column, registration.path()));
        }
        plan.sort_unstable_by_key(|&(_, path)| path);
        Ok(plan)
    }

    /// Builds the objects of `data` in this world, with the persistent ids, names, flags, hierarchy and
    /// components the data holds, and returns them in the order of the data. The world gives the same result as
    /// [`apply`](object_system::data::apply) would, and `data` may be of either model.
    ///
    /// The data is [validated](SceneData::validate) and every component is read and built before anything is
    /// changed, so a load that fails changes nothing and announces nothing. If the world is not empty the objects
    /// are added to what is there (a persistent id that is taken is an error). A component type has to be
    /// registered in the world already ([`World::register`]), as for `apply`.
    ///
    /// # Errors
    ///
    /// The errors of [`SceneData::validate`], [`SceneDataError::UnregisteredComponent`] (not in `registry`),
    /// [`SceneDataError::ComponentRead`], and [`SceneDataError::Scene`] for what the world refuses: a taken
    /// persistent id ([`SceneError::DuplicateUuid`]), a type the world does not know
    /// ([`SceneError::ComponentNotRegistered`]), a value of the wrong shape ([`SceneError::InvalidComponent`]).
    pub fn load_scene(
        &mut self,
        data: &SceneData,
        registry: &TypeRegistry,
    ) -> Result<Vec<Entity>, SceneDataError> {
        data.validate()?;
        let prepared = self.prepare_load(data, registry)?;

        // From here nothing can fail.
        let mut created: Vec<Entity> = Vec::with_capacity(prepared.len());
        let mut by_uuid: HashMap<ObjectUuid, Entity> = HashMap::with_capacity(prepared.len());
        let mut later: Vec<(Entity, ObjectUuid)> = Vec::new();
        let mut archetypes: HashMap<Vec<ComponentId>, ArchetypeId> = HashMap::new();
        let tick = self.change_tick;
        for item in prepared {
            let archetype = match archetypes.get(&item.ids) {
                Some(&archetype) => archetype,
                None => {
                    let archetype = self.archetype_of(&item.ids);
                    archetypes.insert(item.ids.clone(), archetype);
                    archetype
                }
            };
            // A parent that comes later in the data is attached after the objects that have theirs.
            let parent = item.parent.and_then(|parent| by_uuid.get(&parent).copied());
            let entity = self.place_entity(item.uuid, item.name, item.enabled, parent, archetype);
            for (column, value) in self
                .archetypes
                .get_mut(archetype)
                .columns
                .iter_mut()
                .zip(item.values)
            {
                column.push(value, tick);
            }
            self.announce(&ObjectCreated {
                object: entity.into(),
                uuid: item.uuid,
                parent: parent.map(Into::into),
            });
            for &id in &item.ids {
                self.announce(&ComponentAdded {
                    object: entity.into(),
                    component: self.components.info(id).key,
                });
            }
            if let (Some(wanted), None) = (item.parent, parent) {
                later.push((entity, wanted));
            }
            by_uuid.insert(item.uuid, entity);
            created.push(entity);
        }
        for (entity, parent) in later {
            let parent = by_uuid[&parent];
            self.reparent(entity, Some(parent))
                .expect("validated data has no loops and every parent was made");
        }
        Ok(created)
    }

    /// Phase one of a load: checks the data against the world and builds every component value.
    fn prepare_load(
        &self,
        data: &SceneData,
        registry: &TypeRegistry,
    ) -> Result<Vec<Prepared>, SceneDataError> {
        let mut prepared = Vec::with_capacity(data.objects.len());
        for item in &data.objects {
            if self.by_uuid.contains_key(&item.uuid) {
                return Err(SceneError::DuplicateUuid { uuid: item.uuid }.into());
            }
            let mut parts: Vec<(ComponentId, Box<dyn Reflect>)> =
                Vec::with_capacity(item.components.len());
            for component in &item.components {
                let registration = registry.get_by_path(&component.type_path).ok_or_else(|| {
                    SceneDataError::UnregisteredComponent {
                        type_path: component.type_path.clone(),
                    }
                })?;
                let id = self
                    .components
                    .scene_id_of(registration.key())
                    .ok_or_else(|| SceneError::ComponentNotRegistered {
                        type_path: registration.path().to_owned(),
                    })?;
                let value =
                    serialization::from_value_dyn(registry, registration.path(), &component.value)
                        .map_err(|source| SceneDataError::ComponentRead {
                            type_path: component.type_path.clone(),
                            source,
                        })?;
                let value = (self.components.info(id).build)(value).map_err(|error| {
                    SceneError::InvalidComponent {
                        type_path: registration.path().to_owned(),
                        reason: error.to_string(),
                    }
                })?;
                parts.push((id, value));
            }
            parts.sort_unstable_by_key(|&(id, _)| id);
            if let Some(pair) = parts.windows(2).find(|pair| pair[0].0 == pair[1].0) {
                // Two paths (a type's path and an alias) that name one type.
                return Err(SceneDataError::DuplicateComponent {
                    object: item.uuid,
                    type_path: self.components.info(pair[0].0).key.path().to_owned(),
                });
            }
            let (ids, values) = parts.into_iter().unzip();
            prepared.push(Prepared {
                uuid: item.uuid,
                name: item.name.clone(),
                enabled: item.enabled,
                parent: item.parent,
                ids,
                values,
            });
        }
        Ok(prepared)
    }

    /// The archetype with exactly the component types `ids` (sorted), made if it does not exist.
    fn archetype_of(&mut self, ids: &[ComponentId]) -> ArchetypeId {
        let components = &self.components;
        self.archetypes
            .for_components(ids, |id| (components.info(id).new_column)())
    }

    /// The whole world as JSON text: [`save_scene`](Self::save_scene) written as a document of the format
    /// `coreverse-scene`.
    ///
    /// # Errors
    ///
    /// The errors of `save_scene`, and [`SceneDataError::Write`].
    pub fn save_scene_json(&self, registry: &TypeRegistry) -> Result<String, SceneDataError> {
        self.save_scene(registry)?.to_json_string()
    }

    /// Reads a document of the format `coreverse-scene` and builds its objects with
    /// [`load_scene`](Self::load_scene).
    ///
    /// # Errors
    ///
    /// [`SceneDataError::Read`] and the other errors of reading a document, then the errors of `load_scene`.
    pub fn load_scene_json(
        &mut self,
        text: &str,
        registry: &TypeRegistry,
    ) -> Result<Vec<Entity>, SceneDataError> {
        let data = SceneData::from_json_str(text)?;
        self.load_scene(&data, registry)
    }
}
