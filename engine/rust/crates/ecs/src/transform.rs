//! Transforms in the world: the world matrix of every object, computed from the local [`Transform`]s down the
//! hierarchy.
//!
//! [`Transform`] (from `object-system`) is where an object is *relative to its parent*. What the renderer and
//! physics want is where it is in the world. [`World::propagate_transforms`] computes that, parent after parent, and
//! keeps it in the [`GlobalTransform`] component of every object that has a `Transform`.
//!
//! * `GlobalTransform` is a **transient** component (see [`World::register_transient`]): derived data, so it is not
//!   listed through the `Scene` trait and never saved with a scene; queries and the typed API see it like any other
//!   component, e.g. `Query<(&Transform, &GlobalTransform)>`.
//! * The world matrix is `parent_world * local.to_matrix()`, so a parent with an uneven scale and a rotated child
//!   keeps the shear that [`Transform`] itself cannot hold. An object without a `Transform` passes its parent's world
//!   matrix on unchanged (it counts as the identity), and gets no `GlobalTransform`.
//! * Disabled objects are propagated too: enabling one needs no recomputation, and a system that cares asks
//!   [`HierarchyView::is_active`](crate::HierarchyView::is_active).
//! * [`World::propagate_transforms`] is **incremental** (E8): it looks at what changed since its last call (the
//!   change ticks of the `Transform` column, and the tick the entity table keeps for new and reparented objects)
//!   and recomputes only those objects and what their change reaches; a subtree whose parent matrix did not change
//!   is not visited. [`World::propagate_transforms_full`] looks at everything and is the reference it is tested
//!   against.
//!
//! Run it between the systems that change transforms and the systems that read the result, as an exclusive system:
//! [`Schedule::add_transform_propagation`](crate::Schedule::add_transform_propagation).

use std::collections::{BTreeMap, HashMap, HashSet};

use math::{Mat4, Vec3};
use object_system::{SceneError, SceneResult, Transform};
use reflection::{Reflect, Typed};

use crate::entity::Entity;
use crate::world::World;

/// The matrix that takes a point of an object's local space to the world: the product of the transforms of the
/// object and all its ancestors. Kept up to date by [`World::propagate_transforms`]; between a change of a
/// `Transform` or of the hierarchy and the next propagation it is stale.
#[derive(Copy, Clone, Debug, PartialEq, Reflect)]
#[reflect(name = "ecs::GlobalTransform")]
pub struct GlobalTransform {
    /// The world matrix.
    pub matrix: Mat4,
}

impl GlobalTransform {
    /// The world matrix of an object that is not moved at all.
    pub const IDENTITY: Self = Self {
        matrix: Mat4::IDENTITY,
    };

    /// A global transform from a world matrix.
    #[must_use]
    pub const fn from_matrix(matrix: Mat4) -> Self {
        Self { matrix }
    }

    /// The position of the object in the world.
    #[must_use]
    pub fn translation(&self) -> Vec3 {
        self.matrix.w_axis.xyz()
    }

    /// Moves a point from the object's local space to the world.
    #[must_use]
    pub fn transform_point(&self, point: Vec3) -> Vec3 {
        self.matrix.transform_point3(point)
    }

    /// The world matrix taken apart as a [`Transform`]; `None` for a flattened axis or a non-finite value (see
    /// [`Transform::from_matrix`]). A matrix with shear (a rotated child under an unevenly scaled parent) gives a
    /// result that is not the same matrix again.
    #[must_use]
    pub fn to_transform(&self) -> Option<Transform> {
        Transform::from_matrix(self.matrix)
    }
}

impl Default for GlobalTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl World {
    /// Brings every [`GlobalTransform`] up to date, doing only the work that changes made since the last call
    /// call for: the objects whose `Transform` was added or changed, that were made or got another parent, or
    /// that lost their `Transform`, and everything below them whose matrix really changes as a result. A subtree
    /// whose parent matrix came out the same as before is not visited. The first call does everything.
    ///
    /// When a large part of the world changed (more than a third of its objects), it does one walk over
    /// everything instead, which is cheaper then and gives the same result.
    ///
    /// A `GlobalTransform` is written only when its value is different, so a system can watch
    /// [`Changed<GlobalTransform>`](crate::Changed). Objects with a `Transform` get a `GlobalTransform` if they
    /// have none; an object that has one but no `Transform` any more loses it. Calling it twice in a row does
    /// nothing the second time.
    ///
    /// This relies on changes being recorded (see [`Tick`](crate::Tick)): a `Transform` changed through
    /// [`Mut::bypass_change_detection`](crate::Mut::bypass_change_detection) is not noticed; call
    /// [`propagate_transforms_full`](Self::propagate_transforms_full) after such a change.
    ///
    /// # Errors
    ///
    /// [`SceneError::Unsupported`] if another type is registered under the name of `GlobalTransform`.
    pub fn propagate_transforms(&mut self) -> SceneResult<()> {
        let global_id = self.register_transient::<GlobalTransform>()?;
        let since = self.last_propagation;
        let mut queue: BTreeMap<usize, Vec<Entity>> = BTreeMap::new();
        let mut queued: HashSet<Entity> = HashSet::new();
        let mut stale: Vec<Entity> = Vec::new();

        // What changed, found without looking at single entities: per archetype, and then in the entity table.
        let transform_id = self.components.id_of(Transform::static_type_info().key());
        let mut dirty: Vec<Entity> = Vec::new();
        for index in 0..self.archetypes.len() {
            let archetype = self.archetypes.get(index);
            let transform = transform_id.and_then(|id| archetype.column_index(id));
            let global = archetype.column_index(global_id);
            match (transform, global) {
                (None, Some(_)) => stale.extend(archetype.entities.iter().copied()),
                (Some(_), None) => dirty.extend(archetype.entities.iter().copied()),
                (Some(column), Some(_)) => {
                    let ticks = archetype.columns[column].changed_ticks();
                    dirty.extend(
                        archetype
                            .entities
                            .iter()
                            .zip(ticks)
                            .filter(|&(_, &tick)| tick > since)
                            .map(|(&entity, _)| entity),
                    );
                }
                (None, None) => {}
            }
        }
        for (index, slot) in self.slots.iter().enumerate() {
            if slot
                .record
                .as_ref()
                .is_some_and(|record| record.hierarchy_tick > since)
            {
                dirty.push(Entity::new(index as u32, slot.generation));
            }
        }
        // Depths are worked out once per object, from the depth of its parent, not by walking up every time.
        let mut depths: HashMap<Entity, usize> = HashMap::new();
        // When a large part of the world changed, one walk over everything is cheaper than queueing it object by
        // object (measured: about three times cheaper when every object moved), and gives the same result.
        if (dirty.len() + stale.len()) * 3 > self.len() {
            return self.propagate_transforms_full();
        }
        for entity in dirty {
            self.enqueue_for_propagation(entity, &mut queue, &mut queued, &mut depths);
        }

        // Objects that lost their Transform lose the matrix; what hangs below them is recomputed.
        for &entity in &stale {
            self.remove::<GlobalTransform>(entity)?;
            let children = self.record(entity)?.children.clone();
            for child in children {
                self.enqueue_for_propagation(child, &mut queue, &mut queued, &mut depths);
            }
        }

        // Top down, so that a parent's matrix is known when its children are computed.
        let mut computed: HashMap<Entity, Mat4> = HashMap::new();
        while let Some((_, level)) = queue.pop_first() {
            for entity in level {
                let parent_world = match self.record(entity)?.parent {
                    None => Mat4::IDENTITY,
                    Some(parent) => match computed.get(&parent) {
                        Some(&world) => world,
                        None => {
                            // A parent that did not change: its matrix comes from its transforms, once for all
                            // of its children.
                            let world = self.compute_global_transform(parent)?.matrix;
                            computed.insert(parent, world);
                            world
                        }
                    },
                };
                let local = self.get::<Transform>(entity).ok().copied();
                let world = local.map_or(parent_world, |local| parent_world * local.to_matrix());
                computed.insert(entity, world);
                // An object without a Transform passes its parent's matrix on, so what is below it moved too.
                let moved = if local.is_some() {
                    self.write_global_transform(entity, world)?
                } else {
                    true
                };
                if moved {
                    let children = self.record(entity)?.children.clone();
                    for child in children {
                        self.enqueue_for_propagation(child, &mut queue, &mut queued, &mut depths);
                    }
                }
            }
        }
        self.last_propagation = self.checkpoint().0;
        Ok(())
    }

    /// Like [`propagate_transforms`](Self::propagate_transforms), but looks at every object instead of at what
    /// changed: the reference the incremental one is tested against, and the way to recover after changing a
    /// `Transform` without recording it. Still writes a `GlobalTransform` only when it differs.
    ///
    /// # Errors
    ///
    /// [`SceneError::Unsupported`] if another type is registered under the name of `GlobalTransform`.
    pub fn propagate_transforms_full(&mut self) -> SceneResult<()> {
        self.register_transient::<GlobalTransform>()?;
        let mut worlds: Vec<(Entity, Mat4)> = Vec::new();
        let mut stale: Vec<Entity> = Vec::new();
        let mut stack: Vec<(Entity, Mat4)> = self
            .roots
            .iter()
            .rev()
            .map(|&root| (root, Mat4::IDENTITY))
            .collect();
        while let Some((entity, parent_world)) = stack.pop() {
            let local = self.get::<Transform>(entity).ok();
            let world = local.map_or(parent_world, |local| parent_world * local.to_matrix());
            if local.is_some() {
                worlds.push((entity, world));
            } else if self.has::<GlobalTransform>(entity).unwrap_or(false) {
                stale.push(entity);
            }
            if let Ok(record) = self.record(entity) {
                stack.extend(record.children.iter().rev().map(|&child| (child, world)));
            }
        }
        for (entity, matrix) in worlds {
            self.write_global_transform(entity, matrix)?;
        }
        for entity in stale {
            self.remove::<GlobalTransform>(entity)?;
        }
        self.last_propagation = self.checkpoint().0;
        Ok(())
    }

    /// Stores `matrix` as the `GlobalTransform` of `entity` (adding the component if needed) unless it is the value
    /// already there. Returns whether the stored value changed.
    fn write_global_transform(&mut self, entity: Entity, matrix: Mat4) -> SceneResult<bool> {
        match self.get::<GlobalTransform>(entity) {
            Ok(old) if old.matrix == matrix => Ok(false),
            Ok(_) => {
                self.get_mut::<GlobalTransform>(entity)?.matrix = matrix;
                Ok(true)
            }
            Err(_) => {
                self.insert(entity, GlobalTransform { matrix })?;
                Ok(true)
            }
        }
    }

    /// Puts `entity` in the queue of objects to recompute, at its depth, once.
    fn enqueue_for_propagation(
        &self,
        entity: Entity,
        queue: &mut BTreeMap<usize, Vec<Entity>>,
        queued: &mut HashSet<Entity>,
        depths: &mut HashMap<Entity, usize>,
    ) {
        if !queued.insert(entity) {
            return;
        }
        let depth = self.depth_remembered(entity, depths);
        queue.entry(depth).or_default().push(entity);
    }

    /// The number of ancestors of `entity`, remembering the depth of every object on the way up, so that asking for
    /// every object of a deep hierarchy costs one step per object and not one per level.
    fn depth_remembered(&self, entity: Entity, depths: &mut HashMap<Entity, usize>) -> usize {
        let hierarchy = self.hierarchy();
        let mut chain = Vec::new();
        let mut current = Some(entity);
        let mut base = 0;
        while let Some(object) = current {
            if let Some(&depth) = depths.get(&object) {
                base = depth + 1;
                break;
            }
            chain.push(object);
            current = hierarchy.parent(object);
        }
        // `chain` runs from the entity up to the object just below one whose depth is known (or to a root).
        for (offset, &object) in chain.iter().rev().enumerate() {
            depths.insert(object, base + offset);
        }
        depths[&entity]
    }

    /// The world matrix of `entity`, computed now from the `Transform`s of the entity and its ancestors (not read
    /// from the stored [`GlobalTransform`], which can be stale). An object without a `Transform` counts as the
    /// identity.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    pub fn compute_global_transform(&self, entity: Entity) -> SceneResult<GlobalTransform> {
        self.record(entity)?;
        let hierarchy = self.hierarchy();
        let mut path: Vec<Entity> = hierarchy.ancestors(entity).collect();
        path.reverse();
        path.push(entity);
        let matrix = path.iter().fold(Mat4::IDENTITY, |world, &current| {
            self.get::<Transform>(current)
                .map_or(world, |local| world * local.to_matrix())
        });
        Ok(GlobalTransform { matrix })
    }

    /// Makes `parent` the parent of `entity` (`None`: a root) and changes the entity's `Transform` so that it
    /// stays where it is in the world, like dragging an object under another one in an editor. Without a
    /// `Transform` it is the same as [`Scene::set_parent`](object_system::Scene::set_parent). Nothing changes if
    /// it fails.
    ///
    /// # Errors
    ///
    /// The errors of `set_parent` ([`SceneError::UnknownObject`], [`SceneError::HierarchyCycle`]), and
    /// [`SceneError::Unsupported`] if the new parent cannot be undone (a scale of zero on an axis) or the matrix
    /// of the result cannot be taken apart (a flattened axis, a non-finite value). With a shear in the way (an
    /// unevenly scaled parent above a rotation) the entity gets the closest `Transform`, which is not the same
    /// place in every detail.
    pub fn set_parent_keeping_world_transform(
        &mut self,
        entity: Entity,
        parent: Option<Entity>,
    ) -> SceneResult<()> {
        self.record(entity)?;
        let local = if self.has::<Transform>(entity)? {
            let world = self.compute_global_transform(entity)?.matrix;
            let parent_world = match parent {
                Some(parent) => self.compute_global_transform(parent)?.matrix,
                None => Mat4::IDENTITY,
            };
            let local = parent_world
                .inverse()
                .and_then(|inverse| Transform::from_matrix(inverse * world))
                .ok_or_else(|| SceneError::Unsupported {
                    what: "keeping the world transform: the new parent has a zero scale or the result cannot be taken apart"
                        .to_owned(),
                })?;
            Some(local)
        } else {
            None
        };
        self.reparent(entity, parent)?;
        if let Some(local) = local {
            *self.get_mut::<Transform>(entity)? = local;
        }
        Ok(())
    }
}
