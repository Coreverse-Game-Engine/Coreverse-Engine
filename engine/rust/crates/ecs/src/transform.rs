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
//! * It walks the whole hierarchy every time it is called. Doing only what changed needs change detection (E8).
//!
//! Run it between the systems that change transforms and the systems that read the result, as an exclusive system:
//! [`Schedule::add_transform_propagation`](crate::Schedule::add_transform_propagation).

use math::{Mat4, Vec3};
use object_system::{SceneError, SceneResult, Transform};
use reflection::Reflect;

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
    /// Computes the world matrix of every object that has a [`Transform`] and stores it in its
    /// [`GlobalTransform`] (added if missing); an object that has a `GlobalTransform` but no `Transform` any more
    /// loses it. Cheap to call twice: the second call changes nothing.
    ///
    /// # Errors
    ///
    /// [`SceneError::Unsupported`] if another type is registered under the name of `GlobalTransform`.
    pub fn propagate_transforms(&mut self) -> SceneResult<()> {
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
            match self.get_mut::<GlobalTransform>(entity) {
                Ok(global) => global.matrix = matrix,
                Err(_) => self.insert(entity, GlobalTransform { matrix })?,
            }
        }
        for entity in stale {
            self.remove::<GlobalTransform>(entity)?;
        }
        Ok(())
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
