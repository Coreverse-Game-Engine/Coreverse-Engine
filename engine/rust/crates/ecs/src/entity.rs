//! Entities: the ids of the things a world holds.

use std::fmt;

use ccore::id::GenerationId;
use object_system::ObjectId;

/// Names one entity of a [`World`](crate::World): a slot index plus a generation.
///
/// It is valid until the entity is despawned; afterwards the world recognises it as stale even when the slot is
/// reused for another entity. It is the ECS's own name for what `object-system` calls an [`ObjectId`], and the
/// two convert into each other without loss.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct Entity(GenerationId);

impl Entity {
    /// The entity of slot `index` in generation `generation`.
    #[must_use]
    pub const fn new(index: u32, generation: u32) -> Self {
        Self(GenerationId::new(index, generation))
    }

    /// The slot index.
    #[must_use]
    pub const fn index(self) -> u32 {
        self.0.index()
    }

    /// The generation of the slot.
    #[must_use]
    pub const fn generation(self) -> u32 {
        self.0.generation()
    }
}

impl From<ObjectId> for Entity {
    fn from(object: ObjectId) -> Self {
        Self(object.generation_id())
    }
}

impl From<Entity> for ObjectId {
    fn from(entity: Entity) -> Self {
        Self::from(entity.0)
    }
}

impl fmt::Display for Entity {
    /// `index#generation`, for example `3#1`, the same text as [`ObjectId`].
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_to_and_from_object_ids_without_loss() {
        let entity = Entity::new(7, 3);
        let object = ObjectId::from(entity);
        assert_eq!((object.index(), object.generation()), (7, 3));
        assert_eq!(Entity::from(object), entity);
        assert_eq!(entity.to_string(), object.to_string());
    }

    #[test]
    fn a_new_generation_is_another_entity() {
        assert_ne!(Entity::new(1, 0), Entity::new(1, 1));
    }
}
