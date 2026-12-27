//! The component types a scene knows.

use std::any::TypeId;
use std::collections::HashMap;

use object_system::{Component, SceneError, SceneResult};
use reflection::{Reflect, ReflectError, TypeKey};

use crate::behaviour::{Behaviour, Hook, UpdateContext};

/// Builds the stored value of a registered type from what `add_component` was given.
pub(super) type Builder = fn(Box<dyn Reflect>) -> Result<Box<dyn Reflect>, ReflectError>;
/// Calls a method of the behaviour stored in a component.
pub(super) type RunFn = fn(&mut dyn Reflect, Hook, &mut UpdateContext<'_>);

fn build<T: Component>(value: Box<dyn Reflect>) -> Result<Box<dyn Reflect>, ReflectError> {
    Ok(Box::new(value.take_or_convert::<T>()?))
}

fn run<T: Behaviour>(value: &mut dyn Reflect, hook: Hook, cx: &mut UpdateContext<'_>) {
    if let Some(behaviour) = value.downcast_mut::<T>() {
        match hook {
            Hook::Enable => behaviour.on_enable(cx),
            Hook::Start => behaviour.on_start(cx),
            Hook::FixedUpdate => behaviour.fixed_update(cx),
            Hook::Update => behaviour.update(cx),
            Hook::LateUpdate => behaviour.late_update(cx),
            Hook::Disable => behaviour.on_disable(cx),
            Hook::Destroy => behaviour.on_destroy(cx),
        }
    }
}

/// What the scene knows about one component type.
pub(super) struct Registered {
    type_id: TypeId,
    build: Builder,
    run: Option<RunFn>,
    priority: i32,
}

impl Registered {
    pub(super) fn build(&self) -> Builder {
        self.build
    }

    pub(super) fn run(&self) -> Option<RunFn> {
        self.run
    }

    pub(super) fn priority(&self) -> i32 {
        self.priority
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
        self.register::<T>(None, 0)
    }

    pub(super) fn register_behaviour<T: Behaviour>(&mut self) -> SceneResult<()> {
        self.register::<T>(Some(run::<T>), T::PRIORITY)
    }

    fn register<T: Component>(&mut self, run: Option<RunFn>, priority: i32) -> SceneResult<()> {
        let key = T::static_type_info().key();
        let type_id = TypeId::of::<T>();
        let entry = self.0.entry(key).or_insert(Registered {
            type_id,
            build: build::<T>,
            run: None,
            priority: 0,
        });
        if entry.type_id != type_id {
            return Err(SceneError::Unsupported {
                what: format!("another type is already registered as `{}`", key.path()),
            });
        }
        if run.is_some() {
            entry.run = run;
            entry.priority = priority;
        }
        Ok(())
    }
}
