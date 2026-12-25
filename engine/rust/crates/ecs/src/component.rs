//! The component registry: which types the world stores, and what it needs to store them.

use std::any::TypeId;
use std::collections::HashMap;

use object_system::{Component, SceneError, SceneResult};
use reflection::{Reflect, ReflectError, TypeKey};

use crate::column::{Column, TypedColumn};

/// A component type of one [`World`](crate::World): a small number, handed out in the order types are registered.
///
/// It is the number the archetypes sort their components by, so it is the same for the life of the world and is
/// not meaningful in another world.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct ComponentId(u32);

impl ComponentId {
    /// The number, an index into the world's list of component types.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// Builds the stored value of a registered type from what was given: a value of the type, or a dynamic value
/// of its shape.
pub(crate) type Builder = fn(Box<dyn Reflect>) -> Result<Box<dyn Reflect>, ReflectError>;

fn build<T: Component>(value: Box<dyn Reflect>) -> Result<Box<dyn Reflect>, ReflectError> {
    Ok(Box::new(value.take_or_convert::<T>()?))
}

pub(crate) struct ComponentInfo {
    pub(crate) key: TypeKey,
    type_id: TypeId,
    pub(crate) build: Builder,
    pub(crate) new_column: fn() -> Box<dyn Column>,
    /// Derived data that the object-model side of the world cannot see (see [`World::register_transient`]).
    pub(crate) transient: bool,
}

#[derive(Default)]
pub(crate) struct Components {
    infos: Vec<ComponentInfo>,
    by_key: HashMap<TypeKey, ComponentId>,
}

impl Components {
    pub(crate) fn info(&self, id: ComponentId) -> &ComponentInfo {
        &self.infos[id.index()]
    }

    pub(crate) fn id_of(&self, key: TypeKey) -> Option<ComponentId> {
        self.by_key.get(&key).copied()
    }

    /// Whether the type registered under `key` is transient. An unknown key is not.
    pub(crate) fn is_transient(&self, key: TypeKey) -> bool {
        self.id_of(key).is_some_and(|id| self.info(id).transient)
    }

    /// The id for `key` as the object-model side sees it: none for a transient type.
    pub(crate) fn scene_id_of(&self, key: TypeKey) -> Option<ComponentId> {
        self.id_of(key).filter(|&id| !self.info(id).transient)
    }

    /// Registers `T` as transient, or turns a registered `T` into a transient one.
    pub(crate) fn register_transient<T: Component>(&mut self) -> SceneResult<ComponentId> {
        let id = self.register::<T>()?;
        self.infos[id.index()].transient = true;
        Ok(id)
    }

    pub(crate) fn len(&self) -> usize {
        self.infos.len()
    }

    /// Registers `T`, or finds it if it is registered.
    pub(crate) fn register<T: Component>(&mut self) -> SceneResult<ComponentId> {
        let key = T::static_type_info().key();
        if let Some(id) = self.id_of(key) {
            return if self.info(id).type_id == TypeId::of::<T>() {
                Ok(id)
            } else {
                Err(SceneError::Unsupported {
                    what: format!("another type is already registered as `{}`", key.path()),
                })
            };
        }
        let id =
            ComponentId(u32::try_from(self.infos.len()).expect("fewer than 2^32 component types"));
        self.infos.push(ComponentInfo {
            key,
            type_id: TypeId::of::<T>(),
            build: build::<T>,
            new_column: TypedColumn::<T>::boxed,
            transient: false,
        });
        self.by_key.insert(key, id);
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reflection::{Reflect, Typed};

    #[derive(Reflect)]
    #[reflect(name = "ecs_tests::component::A")]
    struct A;

    #[derive(Reflect)]
    #[reflect(name = "ecs_tests::component::B")]
    struct B;

    #[test]
    fn ids_are_handed_out_in_order_and_registering_again_finds_the_same() {
        let mut components = Components::default();
        let a = components.register::<A>().unwrap();
        let b = components.register::<B>().unwrap();
        assert_eq!((a.index(), b.index()), (0, 1));
        assert_eq!(components.register::<A>().unwrap(), a);
        assert_eq!(components.len(), 2);
        assert_eq!(components.id_of(A::static_type_info().key()), Some(a));
        assert_eq!(components.id_of(String::static_type_info().key()), None);
    }
}
