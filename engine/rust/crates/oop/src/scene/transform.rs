//! Where objects are in the world. The names follow the ECS's (`World::propagate_transforms` and the rest).

use math::Mat4;
use object_system::{GlobalTransform, ObjectId, SceneError, SceneResult, Transform};
use reflection::Typed;

use super::{GameObject, OopScene};

/// The local transform of an object, if it has one.
fn local(object: &GameObject) -> Option<Transform> {
    let key = Transform::static_type_info().key();
    object
        .components
        .iter()
        .find(|slot| slot.key == key)?
        .value
        .as_ref()?
        .downcast_ref()
        .copied()
}

impl OopScene {
    /// Computes the [`GlobalTransform`] of every object that has a [`Transform`], down the hierarchy:
    /// `parent_world * local`. An object without a `Transform` passes its parent's matrix on and has none.
    /// Disabled objects are computed too.
    ///
    /// [`Scene::update`](object_system::Scene::update) does this at its end; call it after changing the scene outside an update. It walks the
    /// whole scene.
    pub fn propagate_transforms(&mut self) {
        if !std::mem::take(&mut self.transforms_dirty) {
            return;
        }
        let mut stack: Vec<(ObjectId, Mat4)> = self
            .roots
            .iter()
            .map(|&root| (root, Mat4::IDENTITY))
            .collect();
        while let Some((id, parent_world)) = stack.pop() {
            let Ok(object) = self.object_mut(id) else {
                continue;
            };
            let local = local(object);
            let world = local.map_or(parent_world, |local| parent_world * local.to_matrix());
            object.global = local.map(|_| GlobalTransform::from_matrix(world));
            stack.extend(object.children.iter().map(|&child| (child, world)));
        }
    }

    /// What the last [`propagate_transforms`](Self::propagate_transforms) computed for an object; `None` if it
    /// had no `Transform` then, or is not alive. It does not follow later changes.
    #[must_use]
    pub fn global_transform(&self, object: ObjectId) -> Option<GlobalTransform> {
        self.object(object).ok()?.global
    }

    /// The world matrix of an object, computed now from the `Transform`s of the object and its ancestors.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    pub fn compute_global_transform(&self, object: ObjectId) -> SceneResult<GlobalTransform> {
        let mut current = self.object(object)?;
        let mut path = vec![local(current)];
        while let Some(parent) = current.parent {
            current = self.object(parent)?;
            path.push(local(current));
        }
        let matrix = path
            .into_iter()
            .rev()
            .flatten()
            .fold(Mat4::IDENTITY, |world, local| world * local.to_matrix());
        Ok(GlobalTransform::from_matrix(matrix))
    }

    /// [`Scene::set_parent`](object_system::Scene::set_parent), changing the object's `Transform` so that it stays where it is in the world, like
    /// dragging an object under another one in an editor. Without a `Transform`, or if the parent is the same,
    /// nothing but the hierarchy is touched. Nothing changes if it fails.
    ///
    /// # Errors
    ///
    /// The errors of `set_parent`, and [`SceneError::Unsupported`] if the new parent has a scale of zero on an
    /// axis or the result cannot be taken apart. With a shear in the way (an unevenly scaled parent above a
    /// rotation) the object gets the closest `Transform`, which is not the same place in every detail.
    pub fn set_parent_keeping_world_transform(
        &mut self,
        object: ObjectId,
        parent: Option<ObjectId>,
    ) -> SceneResult<()> {
        let local = if local(self.object(object)?).is_some() {
            let world = self.compute_global_transform(object)?;
            let parent_world = match parent {
                Some(parent) => self.compute_global_transform(parent)?,
                None => GlobalTransform::IDENTITY,
            };
            Some(world.relative_to(&parent_world).ok_or_else(|| {
                SceneError::Unsupported {
                    what: "keeping the world transform: the new parent has a zero scale or the result \
                           cannot be taken apart"
                        .to_owned(),
                }
            })?)
        } else {
            None
        };
        self.move_object(object, parent, local)
    }
}
