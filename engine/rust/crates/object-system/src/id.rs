//! Object identity: a runtime id for the running scene and a persistent id for files.

use std::fmt;

use ccore::id::GenerationId;

/// Names one object of a running [`Scene`](crate::Scene): a slot index plus a generation.
///
/// It is meaningful only inside the process and the scene that made it. When an object is destroyed and its
/// slot is reused, the generation changes, so an old id is recognised as stale instead of naming the new
/// object. Use [`ObjectUuid`] for anything that is saved.
///
/// Both models build their own id type (an ECS entity, a slot of an object table) on the same shape, so this
/// is a plain wrapper of [`GenerationId`] that either can convert from and to without loss.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct ObjectId(GenerationId);

impl ObjectId {
    /// The id of slot `index` in generation `generation`.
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

    /// The same id as a [`GenerationId`].
    #[must_use]
    pub const fn generation_id(self) -> GenerationId {
        self.0
    }
}

impl From<GenerationId> for ObjectId {
    fn from(id: GenerationId) -> Self {
        Self(id)
    }
}

impl From<ObjectId> for GenerationId {
    fn from(id: ObjectId) -> Self {
        id.0
    }
}

impl fmt::Display for ObjectId {
    /// `index#generation`, for example `3#1`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

ccore::define_persistent_id!(
    /// Names an object in a saved scene, forever.
    ///
    /// Every object of a scene has one. It is made when the object is created (or given by the caller, which
    /// is how a loaded scene keeps the ids it was saved with), it is unique inside the scene, and it is the
    /// name by which saved data refers to another object (a parent, for now).
    ObjectUuid
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_id_keeps_index_and_generation() {
        let id = ObjectId::new(7, 3);
        assert_eq!((id.index(), id.generation()), (7, 3));
        assert_eq!(GenerationId::from(id), GenerationId::new(7, 3));
        assert_eq!(ObjectId::from(GenerationId::new(7, 3)), id);
        assert_eq!(id.to_string(), "7#3");
    }

    #[test]
    fn a_new_generation_is_a_different_id() {
        assert_ne!(ObjectId::new(1, 0), ObjectId::new(1, 1));
        assert!(ObjectId::new(1, 0) < ObjectId::new(1, 1));
    }

    #[test]
    fn uuids_are_unique_and_nil_is_stable() {
        assert_ne!(ObjectUuid::new(), ObjectUuid::new());
        assert_eq!(ObjectUuid::nil(), ObjectUuid::nil());
        let uuid = ObjectUuid::new();
        assert_eq!(ObjectUuid::from_uuid(uuid.uuid()), uuid);
    }
}
