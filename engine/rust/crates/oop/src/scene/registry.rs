//! The component types a scene knows.

use std::any::TypeId;
use std::collections::HashMap;

use object_system::{Component, SceneError, SceneResult};
use reflection::{Reflect, ReflectError, TypeKey};

use crate::behaviour::{Behaviour, UpdateContext};

/// Builds the stored value of a registered type from what `add_component` was given.
pub(super) type Builder = fn(Box<dyn Reflect>) -> Result<Box<dyn Reflect>, ReflectError>;
/// Calls the `update` of the behaviour stored in a component.
pub(super) type UpdateFn = fn(&mut dyn Reflect, &mut UpdateContext<'_>);

fn build<T: Component>(value: Box<dyn Reflect>) -> Result<Box<dyn Reflect>, ReflectError> {
    Ok(Box::new(value.take_or_convert::<T>()?))
}

fn run<T: Behaviour>(value: &mut dyn Reflect, cx: &mut UpdateContext<'_>) {
    if let Some(behaviour) = value.downcast_mut::<T>() {
        behaviour.update(cx);
    }
}

/// What the scene knows about one component type.
pub(super) struct Registered {
    type_id: TypeId,
    build: Builder,
    update: Option<UpdateFn>,
}

impl Registered {
    pub(super) fn build(&self) -> Builder {
        self.build
    }

    pub(super) fn update(&self) -> Option<UpdateFn> {
        self.update
    }
}

/// The registered types, by type key.
#[derive(Default)]
pub(super) struct Registry(HashMap<TypeKey, Registered>);

impl Registry {
    pub(super) fn get(&self, key: TypeKey) -> Option<&Registered> {
        self.0.get(&key)
    }

    pub(super) fn register_component<T: Component>(&mut self) -> SceneResult<()> {
        self.register::<T>(None)
    }

    pub(super) fn register_behaviour<T: Behaviour>(&mut self) -> SceneResult<()> {
        self.register::<T>(Some(run::<T>))
    }

    fn register<T: Component>(&mut self, update: Option<UpdateFn>) -> SceneResult<()> {
        let key = T::static_type_info().key();
        let type_id = TypeId::of::<T>();
        let entry = self.0.entry(key).or_insert(Registered {
            type_id,
            build: build::<T>,
            update: None,
        });
        if entry.type_id != type_id {
            return Err(SceneError::Unsupported {
                what: format!("another type is already registered as `{}`", key.path()),
            });
        }
        if update.is_some() {
            entry.update = update;
        }
        Ok(())
    }
}
