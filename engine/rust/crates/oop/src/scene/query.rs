//! Finding objects, by a component they have or by name.
//!
//! "First" and the order of the results are the hierarchy order: an object before its children, siblings in the
//! order they were attached. Disabled objects are found too; ask `is_active` to leave them out. The searches
//! walk the objects they cover, so keep what is found (as an [`ObjectRef`](object_system::ObjectRef)) rather
//! than searching in every update.

use object_system::{Component, ObjectId, Scene};

use super::OopScene;

impl OopScene {
    /// The objects of a subtree (of the whole scene for `None`), in hierarchy order.
    fn walk(&self, root: Option<ObjectId>) -> impl Iterator<Item = ObjectId> {
        let mut stack: Vec<ObjectId> = match root {
            Some(root) if self.contains(root) => vec![root],
            Some(_) => Vec::new(),
            None => self.roots.iter().rev().copied().collect(),
        };
        std::iter::from_fn(move || {
            let id = stack.pop()?;
            if let Ok(object) = self.object(id) {
                stack.extend(object.children.iter().rev().copied());
            }
            Some(id)
        })
    }

    fn has_a<T: Component>(&self, object: ObjectId) -> bool {
        self.has_component(object, T::static_type_info().key())
            .unwrap_or(false)
    }

    /// The first object with a `T`.
    #[must_use]
    pub fn find<T: Component>(&self) -> Option<ObjectId> {
        self.walk(None).find(|&id| self.has_a::<T>(id))
    }

    /// Every object with a `T`.
    #[must_use]
    pub fn find_all<T: Component>(&self) -> Vec<ObjectId> {
        self.walk(None).filter(|&id| self.has_a::<T>(id)).collect()
    }

    /// The first of `object` and its descendants that has a `T`.
    #[must_use]
    pub fn find_in_children<T: Component>(&self, object: ObjectId) -> Option<ObjectId> {
        self.walk(Some(object)).find(|&id| self.has_a::<T>(id))
    }

    /// The nearest of `object` and its ancestors that has a `T`.
    #[must_use]
    pub fn find_in_parents<T: Component>(&self, object: ObjectId) -> Option<ObjectId> {
        std::iter::successors(Some(object), |&id| self.parent(id).ok().flatten())
            .find(|&id| self.has_a::<T>(id))
    }

    /// The first object with this name.
    #[must_use]
    pub fn find_by_name(&self, name: &str) -> Option<ObjectId> {
        self.walk(None)
            .find(|&id| self.object(id).is_ok_and(|object| object.name == name))
    }

    /// The first child of `object` with this name.
    #[must_use]
    pub fn find_child(&self, object: ObjectId, name: &str) -> Option<ObjectId> {
        self.object(object)
            .ok()?
            .children
            .iter()
            .copied()
            .find(|&id| self.object(id).is_ok_and(|child| child.name == name))
    }
}
