//! A saveable reference from a component to another object of the scene.

use ccore::id::UuidId;
use reflection::Reflect;

use crate::error::SceneResult;
use crate::id::{ObjectId, ObjectUuid};
use crate::scene::Scene;

/// A component field that refers to another object, such as the target a camera follows.
///
/// It holds the persistent id of the object, so it survives saving, loading and moving a scene to the other
/// model. An [`ObjectId`] does not, and must not be stored in saved data.
///
/// A reference does not keep its object alive: after the object is destroyed, or if it was never part of the
/// scene, [`resolve`](Self::resolve) gives `None`. [`ObjectRef::NONE`], the default, refers to nothing.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Reflect)]
#[reflect(
    name = "object_system::ObjectRef",
    Default,
    Clone,
    PartialEq,
    Debug,
    Hash
)]
pub struct ObjectRef {
    /// The persistent id of the object; the nil uuid stands for no object.
    target: UuidId,
}

impl ObjectRef {
    /// A reference to nothing.
    pub const NONE: Self = Self {
        target: UuidId::nil(),
    };

    /// A reference to the object with this persistent id. The nil uuid gives [`ObjectRef::NONE`].
    #[must_use]
    pub fn new(uuid: ObjectUuid) -> Self {
        Self {
            target: UuidId::from_uuid(uuid.uuid()),
        }
    }

    /// A reference to a live object of `scene`.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`](crate::SceneError::UnknownObject).
    pub fn to<S: Scene + ?Sized>(scene: &S, object: ObjectId) -> SceneResult<Self> {
        scene.uuid(object).map(Self::new)
    }

    /// Whether this is [`ObjectRef::NONE`].
    #[must_use]
    pub fn is_none(&self) -> bool {
        *self == Self::NONE
    }

    /// The persistent id referred to, `None` for [`ObjectRef::NONE`].
    #[must_use]
    pub fn uuid(&self) -> Option<ObjectUuid> {
        (!self.is_none()).then(|| ObjectUuid::from_uuid(self.target.uuid()))
    }

    /// The object referred to, if it is alive in `scene`.
    #[must_use]
    pub fn resolve<S: Scene + ?Sized>(&self, scene: &S) -> Option<ObjectId> {
        scene.find_by_uuid(self.uuid()?)
    }
}

impl Default for ObjectRef {
    fn default() -> Self {
        Self::NONE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_refers_to_nothing() {
        assert_eq!(ObjectRef::default(), ObjectRef::NONE);
        assert_eq!(ObjectRef::new(ObjectUuid::nil()), ObjectRef::NONE);
        assert!(ObjectRef::NONE.is_none());
        assert_eq!(ObjectRef::NONE.uuid(), None);
    }

    #[test]
    fn a_reference_keeps_its_uuid() {
        let uuid = ObjectUuid::new();
        let reference = ObjectRef::new(uuid);
        assert!(!reference.is_none());
        assert_eq!(reference.uuid(), Some(uuid));
    }
}
