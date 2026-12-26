//! The world: entities, their components, and the structure around them.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;

use event::EventBus;
use object_system::events::{
    ComponentAdded, ComponentRemoved, ObjectCreated, ObjectDestroyed, ObjectEnabledChanged,
    ObjectRenamed, ObjectReparented,
};
use object_system::{Component, ObjectDesc, ObjectUuid, SceneError, SceneResult};
use reflection::{Reflect, TypeKey};
use threading::ThreadPool;

use crate::access::{Access, QueryError};
use crate::archetype::{ArchetypeId, Archetypes, EMPTY};
use crate::change::Tick;
use crate::column::TypedColumn;
use crate::component::{ComponentId, Components};
use crate::entity::Entity;
use crate::events::BridgeEntry;
use crate::query::{
    ArchetypeView, ColumnSet, Prepare, QueryData, QueryFilter, QueryIter, ReadOnlyQueryData,
};
use crate::resource::Resources;
use crate::schedule::{Schedule, ScheduleReport};

/// What the world keeps about one entity besides its components.
///
/// The name, the persistent id, the enabled flag and the hierarchy are the part of the object-model contract
/// that is not a component; they live in the entity table, next to the entity's place in its archetype.
pub(crate) struct Record {
    pub(crate) uuid: ObjectUuid,
    pub(crate) name: String,
    pub(crate) enabled: bool,
    pub(crate) parent: Option<Entity>,
    pub(crate) children: Vec<Entity>,
    pub(crate) archetype: ArchetypeId,
    pub(crate) row: usize,
    /// The change tick at which the entity was made or last got another parent; incremental transform propagation
    /// looks at it, since the hierarchy is not a component and has no ticks of its own.
    pub(crate) hierarchy_tick: u64,
}

pub(crate) struct Slot {
    pub(crate) generation: u32,
    pub(crate) record: Option<Record>,
}

/// A world of entities with components, stored in archetypes.
///
/// An entity is an id; its components are values of registered types; all entities with the same set of component
/// types are stored together, one column per type (an *archetype*), so that adding or removing a component moves
/// the entity to another archetype. This milestone (E1) is the storage core and the object-model contract:
///
/// * the typed API of this type: [`spawn`](Self::spawn), [`despawn`](Self::despawn), [`insert`](Self::insert),
///   [`get`](Self::get), [`get_mut`](Self::get_mut), [`remove`](Self::remove), [`has`](Self::has);
/// * the `object-system` contract: `World` implements [`Scene`](object_system::Scene) and
///   [`ComponentRegistrar`](object_system::ComponentRegistrar), so the editor and the scene files can use it
///   without knowing it is an ECS.
///
/// Queries ([`query`](Self::query)), deferred commands ([`Commands`](crate::Commands)) and systems (a
/// [`Schedule`] the world owns, run by `Scene::update`) are described on their own types.
///
/// # Registering component types
///
/// A component type is registered once per world. The typed [`insert`](Self::insert) registers the type if it is
/// new, the way ECS users expect; the [`Scene`](object_system::Scene) side
/// ([`add_component`](object_system::Scene::add_component)) accepts only types that were registered before, as the
/// contract of `object-system` says (a scene loaded from a file must not invent types).
///
/// # Name clashes with `SceneExt`
///
/// `get`, `get_mut`, `has` and `remove` also exist as methods of [`SceneExt`](object_system::SceneExt), which
/// take an [`ObjectId`](object_system::ObjectId). On a `World` the methods of this type take an [`Entity`] and
/// win; passing an `ObjectId` to them is a compile error, not a silent mix-up.
pub struct World {
    pub(crate) slots: Vec<Slot>,
    free: Vec<u32>,
    pub(crate) roots: Vec<Entity>,
    pub(crate) by_uuid: HashMap<ObjectUuid, Entity>,
    pub(crate) components: Components,
    pub(crate) archetypes: Archetypes,
    pub(crate) bus: Option<EventBus>,
    pub(crate) resources: Resources,
    pub(crate) bridges: Vec<BridgeEntry>,
    /// The tick that changes made now are recorded at (E8). Starts at 1 so that tick 0 is before everything.
    pub(crate) change_tick: u64,
    /// The tick of the last transform propagation: what changed after it still has to be propagated.
    pub(crate) last_propagation: u64,
    live: usize,
    schedule: Schedule,
    pool: Option<Arc<ThreadPool>>,
    last_report: Option<ScheduleReport>,
}

impl World {
    /// An empty world that knows no component types.
    #[must_use]
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            roots: Vec::new(),
            by_uuid: HashMap::new(),
            components: Components::default(),
            archetypes: Archetypes::new(),
            bus: None,
            resources: Resources::default(),
            bridges: Vec::new(),
            change_tick: 1,
            last_propagation: 0,
            live: 0,
            schedule: Schedule::new(),
            pool: None,
            last_report: None,
        }
    }

    /// The schedule of systems this world runs on every [`Scene::update`](object_system::Scene::update).
    #[must_use]
    pub fn schedule(&self) -> &Schedule {
        &self.schedule
    }

    /// The schedule, for adding stages and systems.
    pub fn schedule_mut(&mut self) -> &mut Schedule {
        &mut self.schedule
    }

    /// Sets the thread pool that [`Scene::update`](object_system::Scene::update) runs the systems of a wave on;
    /// without one they run on the calling thread. The world is the same either way.
    pub fn set_thread_pool(&mut self, pool: Option<Arc<ThreadPool>>) {
        self.pool = pool;
    }

    /// What the last [`Scene::update`](object_system::Scene::update) did (the stages it ran and the commands that
    /// failed); `None` before the first update.
    #[must_use]
    pub fn last_schedule_report(&self) -> Option<&ScheduleReport> {
        self.last_report.as_ref()
    }

    /// Runs the world's schedule once. The schedule is taken out of the world while it runs, so systems cannot
    /// add systems to it.
    ///
    /// If a system panics, the panic goes on to the caller as it is, but the schedule is put back first (a world
    /// does not lose its systems because one of them failed), the world's own bookkeeping is intact, and the commands
    /// that the systems of the stage had recorded are dropped, not applied. [`World::last_schedule_report`] keeps
    /// the report of the last run that finished.
    pub(crate) fn run_schedule(&mut self, frame: &object_system::FrameContext) {
        let mut schedule = std::mem::take(&mut self.schedule);
        let pool = self.pool.clone();
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            schedule.run(self, frame, pool.as_deref())
        }));
        self.schedule = schedule;
        match outcome {
            Ok(report) => self.last_report = Some(report),
            Err(payload) => resume_unwind(payload),
        }
    }

    /// The number of entities.
    #[must_use]
    pub fn len(&self) -> usize {
        self.live
    }

    /// Whether the world has no entities.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// Whether `entity` is alive.
    #[must_use]
    pub fn contains(&self, entity: Entity) -> bool {
        self.record(entity).is_ok()
    }

    /// Every entity, in the order of their slots (so the same sequence of operations always gives the same
    /// order).
    #[must_use]
    pub fn entities(&self) -> Vec<Entity> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.record.is_some())
            .map(|(index, slot)| Entity::new(index as u32, slot.generation))
            .collect()
    }

    /// The number of component types registered in this world.
    #[must_use]
    pub fn component_type_count(&self) -> usize {
        self.components.len()
    }

    /// The number of archetypes: one for each distinct set of component types an entity had (the empty set
    /// included), whether or not entities are in it now.
    #[must_use]
    pub fn archetype_count(&self) -> usize {
        self.archetypes.len()
    }

    /// Registers `T` (or finds it) and returns its id in this world.
    ///
    /// # Errors
    ///
    /// [`SceneError::Unsupported`] if another type is already registered under the same type key.
    pub fn register<T: Component>(&mut self) -> SceneResult<ComponentId> {
        self.components.register::<T>()
    }

    /// Registers `T` as a **transient** component: derived data that the object-model side of the world does not
    /// see. It is not listed by [`Scene::component_types`](object_system::Scene::component_types), cannot be reached by key
    /// ([`Scene::component`](object_system::Scene::component), `add_component`, `remove_component`), so it is
    /// never part of a saved scene, and adding or removing it announces no event. The typed API of the world and
    /// queries treat it like any other component. A `T` that is registered already becomes transient. Used for
    /// [`GlobalTransform`](crate::GlobalTransform).
    ///
    /// # Errors
    ///
    /// [`SceneError::Unsupported`] if another type is registered under the same name.
    pub fn register_transient<T: Component>(&mut self) -> SceneResult<ComponentId> {
        self.components.register_transient::<T>()
    }

    /// The id of `T` in this world, if it is registered.
    #[must_use]
    pub fn component_id<T: Component>(&self) -> Option<ComponentId> {
        self.components.id_of(T::static_type_info().key())
    }

    /// Spawns an entity with no components: an enabled root with an empty name and a new persistent id.
    pub fn spawn(&mut self) -> Entity {
        self.spawn_desc(ObjectDesc::default())
            .expect("a default description is always valid")
    }

    /// Spawns an entity from an object description (name, parent, persistent id, enabled flag).
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`] if the parent does not exist, [`SceneError::NilUuid`] or
    /// [`SceneError::DuplicateUuid`] for a persistent id that is not usable.
    pub fn spawn_desc(&mut self, desc: ObjectDesc) -> SceneResult<Entity> {
        let uuid = match desc.uuid {
            Some(uuid) if uuid == ObjectUuid::nil() => return Err(SceneError::NilUuid),
            Some(uuid) if self.by_uuid.contains_key(&uuid) => {
                return Err(SceneError::DuplicateUuid { uuid });
            }
            Some(uuid) => uuid,
            None => ObjectUuid::new(),
        };
        let parent = match desc.parent {
            Some(parent) => {
                let parent = Entity::from(parent);
                self.record(parent)?;
                Some(parent)
            }
            None => None,
        };
        let entity = self.place_entity(uuid, desc.name, desc.enabled, parent, EMPTY);
        self.announce(&ObjectCreated {
            object: entity.into(),
            uuid,
            parent: parent.map(Into::into),
        });
        Ok(entity)
    }

    /// Makes the entity table entry of a new entity and puts it at the end of `archetype`'s entity list, in the
    /// list of its parent's children (or the roots) and in the uuid index. The caller pushes one value into every
    /// column of the archetype and announces the creation.
    pub(crate) fn place_entity(
        &mut self,
        uuid: ObjectUuid,
        name: String,
        enabled: bool,
        parent: Option<Entity>,
        archetype: ArchetypeId,
    ) -> Entity {
        let row = self.archetypes.get(archetype).entities.len();
        let record = Record {
            uuid,
            name,
            enabled,
            parent,
            children: Vec::new(),
            archetype,
            row,
            hierarchy_tick: self.change_tick,
        };
        let entity = if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            slot.record = Some(record);
            Entity::new(index, slot.generation)
        } else {
            let index = u32::try_from(self.slots.len())
                .expect("a world holds at most u32::MAX entity slots");
            self.slots.push(Slot {
                generation: 0,
                record: Some(record),
            });
            Entity::new(index, 0)
        };
        self.archetypes.get_mut(archetype).entities.push(entity);
        self.siblings_mut(parent).push(entity);
        self.by_uuid.insert(uuid, entity);
        self.live += 1;
        entity
    }

    /// Despawns `entity` and all its descendants (descendants first), dropping their components.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`] if `entity` is not alive.
    ///
    /// Taking it out of the list of its siblings costs a pass over that list, so despawning many siblings one by
    /// one is quadratic in their number (100 000 roots take about 1.7 s, 10 000 about 18 ms); use
    /// [`despawn_many`](Self::despawn_many) for that.
    pub fn despawn(&mut self, entity: Entity) -> SceneResult<()> {
        let parent = self.record(entity)?.parent;
        let order = self.subtree_of(entity)?;
        self.siblings_mut(parent).retain(|&other| other != entity);
        self.destroy(&order);
        Ok(())
    }

    /// Despawns every entity in `entities` and everything below them, like calling [`despawn`](Self::despawn) for
    /// each, in time linear in the number of entities involved: the lists of siblings are cleaned once, not once
    /// per entity. An entity that is listed twice, or that hangs under another listed one, is despawned once. The
    /// order of the announced [`ObjectDestroyed`] events is: the entities in the order given, each after its
    /// descendants.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`] for the first entity that is not alive; nothing is despawned then.
    pub fn despawn_many(&mut self, entities: &[Entity]) -> SceneResult<()> {
        for &entity in entities {
            self.record(entity)?;
        }
        let listed: std::collections::HashSet<Entity> = entities.iter().copied().collect();
        let mut done: std::collections::HashSet<Entity> = std::collections::HashSet::new();
        let mut subtrees: Vec<Vec<Entity>> = Vec::new();
        let mut removed_from: HashMap<Option<Entity>, std::collections::HashSet<Entity>> =
            HashMap::new();
        for &entity in entities {
            if !done.insert(entity) {
                continue;
            }
            // Under another listed entity: that one takes it along.
            if self
                .hierarchy()
                .ancestors(entity)
                .any(|ancestor| listed.contains(&ancestor))
            {
                continue;
            }
            let parent = self.record(entity)?.parent;
            removed_from.entry(parent).or_default().insert(entity);
            subtrees.push(self.subtree_of(entity)?);
        }
        for (parent, gone) in removed_from {
            self.siblings_mut(parent)
                .retain(|other| !gone.contains(other));
        }
        // `destroy` goes through its list backwards, so the subtrees are put last to first.
        let order: Vec<Entity> = subtrees.into_iter().rev().flatten().collect();
        self.destroy(&order);
        Ok(())
    }

    /// `entity` and everything below it, in preorder (every entity comes before its descendants).
    fn subtree_of(&self, entity: Entity) -> SceneResult<Vec<Entity>> {
        let mut order = Vec::new();
        let mut stack = vec![entity];
        while let Some(current) = stack.pop() {
            order.push(current);
            stack.extend(self.record(current)?.children.iter().copied());
        }
        Ok(order)
    }

    /// Removes the entities of `order` (given as preorder subtrees, or several of them one after the other) from
    /// the world, each after its descendants. The lists of siblings are the caller's business.
    fn destroy(&mut self, order: &[Entity]) {
        // Every subtree is destroyed backwards: its entities come after their descendants.
        for &current in order.iter().rev() {
            let slot = &mut self.slots[current.index() as usize];
            let record = slot.record.take().expect("collected as alive");
            // A slot whose generation cannot grow any more is retired instead of reused.
            if let Some(next) = slot.generation.checked_add(1) {
                slot.generation = next;
                self.free.push(current.index());
            }
            if let Some(moved) = self
                .archetypes
                .get_mut(record.archetype)
                .remove_row(record.row)
            {
                self.record_mut(moved)
                    .expect("an entity in an archetype is alive")
                    .row = record.row;
            }
            self.by_uuid.remove(&record.uuid);
            self.live -= 1;
            self.announce(&ObjectDestroyed {
                object: current.into(),
                uuid: record.uuid,
            });
        }
    }

    /// Adds a component to `entity`, registering its type if it is new.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`], [`SceneError::ComponentExists`] if the entity already has one of this
    /// type, [`SceneError::Unsupported`] if the type clashes with another registered one.
    pub fn insert<T: Component>(&mut self, entity: Entity, value: T) -> SceneResult<()> {
        let id = self.register::<T>()?;
        self.insert_value(entity, id, Box::new(value))
    }

    /// Removes the `T` component of `entity`.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`], [`SceneError::ComponentMissing`].
    pub fn remove<T: Component>(&mut self, entity: Entity) -> SceneResult<()> {
        self.remove_raw(entity, T::static_type_info().key())
    }

    /// Whether `entity` has a `T` component.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    pub fn has<T: Component>(&self, entity: Entity) -> SceneResult<bool> {
        self.has_raw(entity, T::static_type_info().key())
    }

    /// The `T` component of `entity`.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`], [`SceneError::ComponentMissing`].
    pub fn get<T: Component>(&self, entity: Entity) -> SceneResult<&T> {
        let key = T::static_type_info().key();
        let (archetype, row, column) = self.locate(entity, key)?;
        self.archetypes.get(archetype).columns[column]
            .as_any()
            .downcast_ref::<TypedColumn<T>>()
            .map(|column| &column.0[row])
            .ok_or_else(|| missing(entity, key))
    }

    /// The `T` component of `entity`, for changing.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`], [`SceneError::ComponentMissing`].
    pub fn get_mut<T: Component>(&mut self, entity: Entity) -> SceneResult<&mut T> {
        let key = T::static_type_info().key();
        let (archetype, row, column) = self.locate(entity, key)?;
        let tick = self.change_tick;
        self.archetypes.get_mut(archetype).columns[column]
            .as_any_mut()
            .downcast_mut::<TypedColumn<T>>()
            .map(|column| {
                column.2[row] = tick;
                &mut column.0[row]
            })
            .ok_or_else(|| missing(entity, key))
    }

    /// Visits every entity that has the components `D` needs, yielding what `D` hands out, in the order of the
    /// archetypes and their rows. `D` may only read (`&T`, [`Entity`], `Option<&T>`, tuples of these); use
    /// [`query_mut`](Self::query_mut) to change components. A type the world has not registered matches no
    /// entity.
    ///
    /// ```ignore
    /// for (entity, position, velocity) in world.query::<(Entity, &Position, &Velocity)>() { /* ... */ }
    /// ```
    #[must_use]
    pub fn query<D: ReadOnlyQueryData>(&self) -> QueryIter<'_, D> {
        self.query_filtered::<D, ()>()
    }

    /// Like [`query`](Self::query), narrowed by a filter ([`With`](crate::With), [`Without`](crate::Without),
    /// or a tuple of them).
    ///
    /// `Added` and `Changed` compare against [`Tick::ZERO`] here, so they match everything that was ever added or
    /// changed; use [`query_filtered_since`](Self::query_filtered_since) to ask about a period.
    #[must_use]
    pub fn query_filtered<D: ReadOnlyQueryData, F: QueryFilter>(&self) -> QueryIter<'_, D, F> {
        self.query_filtered_since(Tick::ZERO)
    }

    /// Like [`query_filtered`](Self::query_filtered), with [`Added`](crate::Added) and [`Changed`](crate::Changed)
    /// comparing against `since`: they match what was added or changed after it. Take `since` from
    /// [`checkpoint`](Self::checkpoint) before the changes you want to find.
    #[must_use]
    pub fn query_filtered_since<D: ReadOnlyQueryData, F: QueryFilter>(
        &self,
        since: Tick,
    ) -> QueryIter<'_, D, F> {
        QueryIter::shared(
            self.archetypes.as_slice(),
            &self.components,
            (self.change_tick, since.0),
        )
    }

    /// Like [`query`](Self::query) for data that may change components (`&mut T`, `Option<&mut T>`).
    ///
    /// # Errors
    ///
    /// [`QueryError::ConflictingAccess`] if the data accesses one type twice and one access is a write.
    pub fn query_mut<D: QueryData>(&mut self) -> Result<QueryIter<'_, D>, QueryError> {
        self.query_filtered_mut::<D, ()>()
    }

    /// Like [`query_mut`](Self::query_mut), narrowed by a filter.
    ///
    /// # Errors
    ///
    /// [`QueryError::ConflictingAccess`], as for [`query_mut`](Self::query_mut).
    pub fn query_filtered_mut<D: QueryData, F: QueryFilter>(
        &mut self,
    ) -> Result<QueryIter<'_, D, F>, QueryError> {
        self.query_filtered_mut_since(Tick::ZERO)
    }

    /// Like [`query_filtered_mut`](Self::query_filtered_mut), with `Added` and `Changed` comparing against `since`
    /// (see [`query_filtered_since`](Self::query_filtered_since)). A `&mut T` in the data records its changes at the
    /// current tick.
    ///
    /// # Errors
    ///
    /// [`QueryError::ConflictingAccess`], as for [`query_mut`](Self::query_mut).
    pub fn query_filtered_mut_since<D: QueryData, F: QueryFilter>(
        &mut self,
        since: Tick,
    ) -> Result<QueryIter<'_, D, F>, QueryError> {
        Access::of::<D, F>()?;
        Ok(QueryIter::unique(
            self.archetypes.as_mut_slice(),
            &self.components,
            (self.change_tick, since.0),
        ))
    }

    /// The current change tick: what the changes made now are recorded at.
    #[must_use]
    pub fn change_tick(&self) -> Tick {
        Tick(self.change_tick)
    }

    /// Starts a new period for change detection: returns a tick that everything changed from now on is newer than.
    /// Pass it to [`query_filtered_since`](Self::query_filtered_since) later to find what changed in between.
    /// (A system's runs do this by themselves, see [`Tick`].)
    pub fn checkpoint(&mut self) -> Tick {
        let tick = self.change_tick;
        self.change_tick += 1;
        Tick(tick)
    }

    /// What `D` hands out for one entity, or `None` if the entity does not have what `D` needs.
    ///
    /// # Errors
    ///
    /// [`QueryError::UnknownEntity`] if the entity is not alive.
    pub fn entity_query<D: ReadOnlyQueryData>(
        &self,
        entity: Entity,
    ) -> Result<Option<D::Item<'_>>, QueryError> {
        let record = self
            .record(entity)
            .map_err(|_| QueryError::UnknownEntity { entity })?;
        let archetype = self.archetypes.get(record.archetype);
        let data = D::prepare(&Prepare(&self.components));
        if !D::matches(&data, &ArchetypeView(&archetype.components)) {
            return Ok(None);
        }
        let mut columns = ColumnSet::shared(archetype).with_ticks(self.change_tick, 0);
        Ok(D::iter(&data, &mut columns).nth(record.row))
    }

    /// Like [`entity_query`](Self::entity_query) for data that may change components.
    ///
    /// # Errors
    ///
    /// [`QueryError::UnknownEntity`], [`QueryError::ConflictingAccess`].
    pub fn entity_query_mut<D: QueryData>(
        &mut self,
        entity: Entity,
    ) -> Result<Option<D::Item<'_>>, QueryError> {
        Access::of::<D, ()>()?;
        let (archetype_id, row) = {
            let record = self
                .record(entity)
                .map_err(|_| QueryError::UnknownEntity { entity })?;
            (record.archetype, record.row)
        };
        let data = D::prepare(&Prepare(&self.components));
        let tick = self.change_tick;
        let archetype = self.archetypes.get_mut(archetype_id);
        if !D::matches(&data, &ArchetypeView(&archetype.components)) {
            return Ok(None);
        }
        let mut columns = ColumnSet::unique(archetype).with_ticks(tick, 0);
        Ok(D::iter(&data, &mut columns).nth(row))
    }

    /// Checks that the world's bookkeeping agrees with itself: every column is as long as its archetype has
    /// entities, every live entity sits in the row its record names, every archetype row holds a live entity
    /// that points back, parents and children agree, the roots and the persistent ids are complete, and the
    /// counts add up. It is meant for tests and diagnostics, and takes time proportional to the world.
    ///
    /// # Errors
    ///
    /// A description of the first inconsistency found.
    pub fn check_integrity(&self) -> Result<(), String> {
        let mut seen = 0;
        for index in 0..self.archetypes.len() {
            let archetype = self.archetypes.get(index);
            if archetype
                .components
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
            {
                return Err(format!(
                    "archetype {index}: components are not sorted and distinct"
                ));
            }
            if archetype.columns.len() != archetype.components.len() {
                return Err(format!("archetype {index}: a column is missing"));
            }
            for (column, component) in archetype.columns.iter().zip(&archetype.components) {
                if column.len() != archetype.entities.len() {
                    return Err(format!(
                        "archetype {index}: the column of component {} has {} values for {} entities",
                        component.index(),
                        column.len(),
                        archetype.entities.len()
                    ));
                }
            }
            for (row, &entity) in archetype.entities.iter().enumerate() {
                let record = self
                    .record(entity)
                    .map_err(|_| format!("archetype {index}, row {row}: {entity} is not alive"))?;
                if (record.archetype, record.row) != (index, row) {
                    return Err(format!(
                        "{entity} is in archetype {index} row {row} but its record says {} row {}",
                        record.archetype, record.row
                    ));
                }
                seen += 1;
            }
        }
        if seen != self.live {
            return Err(format!(
                "archetypes hold {seen} entities, the world counts {}",
                self.live
            ));
        }
        if self.by_uuid.len() != self.live {
            return Err("the persistent ids do not cover every entity".to_owned());
        }
        let mut listed = self.roots.len();
        for entity in self.entities() {
            let record = self.record(entity).expect("listed as alive");
            if self.by_uuid.get(&record.uuid) != Some(&entity) {
                return Err(format!("{entity}: its persistent id does not find it"));
            }
            let siblings = match record.parent {
                Some(parent) => {
                    &self
                        .record(parent)
                        .map_err(|_| format!("{entity}: its parent {parent} is not alive"))?
                        .children
                }
                None => &self.roots,
            };
            if siblings.iter().filter(|&&other| other == entity).count() != 1 {
                return Err(format!("{entity} is not listed exactly once by its parent"));
            }
            listed += record.children.len();
        }
        if listed != self.live {
            return Err(format!(
                "the roots and children list {listed} entities, the world counts {}",
                self.live
            ));
        }
        Ok(())
    }

    pub(crate) fn record(&self, entity: Entity) -> SceneResult<&Record> {
        self.slots
            .get(entity.index() as usize)
            .filter(|slot| slot.generation == entity.generation())
            .and_then(|slot| slot.record.as_ref())
            .ok_or(SceneError::UnknownObject {
                object: entity.into(),
            })
    }

    pub(crate) fn record_mut(&mut self, entity: Entity) -> SceneResult<&mut Record> {
        self.slots
            .get_mut(entity.index() as usize)
            .filter(|slot| slot.generation == entity.generation())
            .and_then(|slot| slot.record.as_mut())
            .ok_or(SceneError::UnknownObject {
                object: entity.into(),
            })
    }

    pub(crate) fn announce<E: 'static>(&self, event: &E) {
        if let Some(bus) = &self.bus {
            bus.publish(event);
        }
    }

    /// The list `parent` keeps its children in, or the roots for `None`.
    pub(crate) fn siblings_mut(&mut self, parent: Option<Entity>) -> &mut Vec<Entity> {
        match parent {
            Some(parent) => {
                &mut self
                    .record_mut(parent)
                    .expect("the parent of a live entity is alive")
                    .children
            }
            None => &mut self.roots,
        }
    }

    /// The archetype, row and column of the component of type `key` of `entity`.
    fn locate(&self, entity: Entity, key: TypeKey) -> SceneResult<(ArchetypeId, usize, usize)> {
        let record = self.record(entity)?;
        let column = self
            .components
            .id_of(key)
            .and_then(|id| self.archetypes.get(record.archetype).column_index(id))
            .ok_or_else(|| missing(entity, key))?;
        Ok((record.archetype, record.row, column))
    }

    pub(crate) fn has_by_key(&self, entity: Entity, key: TypeKey) -> SceneResult<bool> {
        if self.components.is_transient(key) {
            self.record(entity)?;
            return Ok(false);
        }
        self.has_raw(entity, key)
    }

    fn has_raw(&self, entity: Entity, key: TypeKey) -> SceneResult<bool> {
        let record = self.record(entity)?;
        Ok(self
            .components
            .id_of(key)
            .and_then(|id| self.archetypes.get(record.archetype).column_index(id))
            .is_some())
    }

    pub(crate) fn reflect_by_key(&self, entity: Entity, key: TypeKey) -> SceneResult<&dyn Reflect> {
        if self.components.is_transient(key) {
            self.record(entity)?;
            return Err(missing(entity, key));
        }
        let (archetype, row, column) = self.locate(entity, key)?;
        Ok(self.archetypes.get(archetype).columns[column].reflect(row))
    }

    pub(crate) fn reflect_mut_by_key(
        &mut self,
        entity: Entity,
        key: TypeKey,
    ) -> SceneResult<&mut dyn Reflect> {
        if self.components.is_transient(key) {
            self.record(entity)?;
            return Err(missing(entity, key));
        }
        let (archetype, row, column) = self.locate(entity, key)?;
        let tick = self.change_tick;
        let column = &mut self.archetypes.get_mut(archetype).columns[column];
        column.set_changed(row, tick);
        Ok(column.reflect_mut(row))
    }

    pub(crate) fn component_keys(&self, entity: Entity) -> SceneResult<Vec<TypeKey>> {
        let record = self.record(entity)?;
        Ok(self
            .archetypes
            .get(record.archetype)
            .components
            .iter()
            .filter(|&&id| !self.components.info(id).transient)
            .map(|&id| self.components.info(id).key)
            .collect())
    }

    /// Adds a component whose type is registered as `id`. `value` is a value of the type or a dynamic value of
    /// its shape; nothing changes if it cannot be built.
    pub(crate) fn insert_value(
        &mut self,
        entity: Entity,
        id: ComponentId,
        value: Box<dyn Reflect>,
    ) -> SceneResult<()> {
        let (archetype, row) = {
            let record = self.record(entity)?;
            (record.archetype, record.row)
        };
        let (key, build, new_column) = {
            let info = self.components.info(id);
            (info.key, info.build, info.new_column)
        };
        if self.archetypes.get(archetype).column_index(id).is_some() {
            return Err(SceneError::ComponentExists {
                object: entity.into(),
                type_path: key.path().to_owned(),
            });
        }
        let built = build(value).map_err(|error| SceneError::InvalidComponent {
            type_path: key.path().to_owned(),
            reason: error.to_string(),
        })?;
        // Nothing below can fail.
        let tick = self.change_tick;
        let target = self.archetypes.with(archetype, id, new_column);
        let (new_row, moved) = self.archetypes.move_entity(entity, archetype, row, target);
        let destination = self.archetypes.get_mut(target);
        let column = destination
            .column_index(id)
            .expect("the target archetype has the new component");
        destination.columns[column].push(built, tick);
        self.relocate(entity, moved, target, new_row, row);
        if !self.components.info(id).transient {
            self.announce(&ComponentAdded {
                object: entity.into(),
                component: key,
            });
        }
        Ok(())
    }

    /// Removes the component of type `key`.
    pub(crate) fn remove_by_key(&mut self, entity: Entity, key: TypeKey) -> SceneResult<()> {
        if self.components.is_transient(key) {
            self.record(entity)?;
            return Err(missing(entity, key));
        }
        self.remove_raw(entity, key)
    }

    fn remove_raw(&mut self, entity: Entity, key: TypeKey) -> SceneResult<()> {
        let (archetype, row, _) = self.locate(entity, key)?;
        let id = self
            .components
            .id_of(key)
            .expect("locate found the component, so its type is registered");
        let target = self.archetypes.without(archetype, id);
        let (new_row, moved) = self.archetypes.move_entity(entity, archetype, row, target);
        self.relocate(entity, moved, target, new_row, row);
        if !self.components.info(id).transient {
            self.announce(&ComponentRemoved {
                object: entity.into(),
                component: key,
            });
        }
        Ok(())
    }

    /// Records the new place of a moved entity, and the new row of the entity that filled its old place.
    fn relocate(
        &mut self,
        entity: Entity,
        filler: Option<Entity>,
        archetype: ArchetypeId,
        row: usize,
        old_row: usize,
    ) {
        let record = self.record_mut(entity).expect("the entity is alive");
        record.archetype = archetype;
        record.row = row;
        if let Some(filler) = filler {
            self.record_mut(filler)
                .expect("an entity in an archetype is alive")
                .row = old_row;
        }
    }

    pub(crate) fn rename(&mut self, entity: Entity, name: &str) -> SceneResult<()> {
        let record = self.record_mut(entity)?;
        if record.name == name {
            return Ok(());
        }
        name.clone_into(&mut record.name);
        self.announce(&ObjectRenamed {
            object: entity.into(),
        });
        Ok(())
    }

    pub(crate) fn set_enabled_flag(&mut self, entity: Entity, enabled: bool) -> SceneResult<()> {
        let record = self.record_mut(entity)?;
        if record.enabled == enabled {
            return Ok(());
        }
        record.enabled = enabled;
        self.announce(&ObjectEnabledChanged {
            object: entity.into(),
            enabled,
        });
        Ok(())
    }

    pub(crate) fn reparent(&mut self, entity: Entity, parent: Option<Entity>) -> SceneResult<()> {
        let old_parent = self.record(entity)?.parent;
        if let Some(parent) = parent {
            self.record(parent)?;
            let mut ancestor = Some(parent);
            while let Some(current) = ancestor {
                if current == entity {
                    return Err(SceneError::HierarchyCycle {
                        object: entity.into(),
                        parent: parent.into(),
                    });
                }
                ancestor = self.record(current)?.parent;
            }
        }
        if old_parent == parent {
            return Ok(());
        }
        self.siblings_mut(old_parent)
            .retain(|&other| other != entity);
        self.siblings_mut(parent).push(entity);
        let tick = self.change_tick;
        let record = self.record_mut(entity)?;
        record.parent = parent;
        record.hierarchy_tick = tick;
        self.announce(&ObjectReparented {
            object: entity.into(),
            old_parent: old_parent.map(Into::into),
            new_parent: parent.map(Into::into),
        });
        Ok(())
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

fn missing(entity: Entity, key: TypeKey) -> SceneError {
    SceneError::ComponentMissing {
        object: entity.into(),
        type_path: key.path().to_owned(),
    }
}
