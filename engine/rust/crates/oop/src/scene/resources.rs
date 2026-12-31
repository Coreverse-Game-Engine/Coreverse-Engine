//! Resources: the values a scene has one of, such as the score or the state of the input.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use super::OopScene;

type Stored = Box<dyn Any + Send + Sync>;

#[derive(Default)]
pub(super) struct Resources(HashMap<TypeId, Stored>);

fn unbox<T: 'static>(value: Stored) -> Option<T> {
    value.downcast().ok().map(|value| *value)
}

impl OopScene {
    /// Puts a resource into the scene and returns the one of this type it replaces.
    ///
    /// Resources are how behaviours share what belongs to no object (a score, the input, a service). They are
    /// not saved with the scene.
    pub fn insert_resource<T: Send + Sync + 'static>(&mut self, value: T) -> Option<T> {
        self.resources
            .0
            .insert(TypeId::of::<T>(), Box::new(value))
            .and_then(unbox)
    }

    /// Takes a resource out of the scene.
    pub fn remove_resource<T: Send + Sync + 'static>(&mut self) -> Option<T> {
        self.resources.0.remove(&TypeId::of::<T>()).and_then(unbox)
    }

    /// The resource of this type.
    #[must_use]
    pub fn resource<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.resources.0.get(&TypeId::of::<T>())?.downcast_ref()
    }

    /// The resource of this type, to change.
    pub fn resource_mut<T: Send + Sync + 'static>(&mut self) -> Option<&mut T> {
        self.resources.0.get_mut(&TypeId::of::<T>())?.downcast_mut()
    }

    /// Whether the scene has a resource of this type.
    #[must_use]
    pub fn contains_resource<T: Send + Sync + 'static>(&self) -> bool {
        self.resources.0.contains_key(&TypeId::of::<T>())
    }

    /// Lends out a resource together with the scene, to use both at once. `None`, without calling `use_it`, if
    /// there is no such resource.
    ///
    /// While `use_it` runs the scene does not have the resource. It comes back afterwards, also after a panic,
    /// unless `use_it` inserted another of the same type, which then stays.
    pub fn resource_scope<T: Send + Sync + 'static, R>(
        &mut self,
        use_it: impl FnOnce(&mut Self, &mut T) -> R,
    ) -> Option<R> {
        let mut value = self.remove_resource::<T>()?;
        let outcome = catch_unwind(AssertUnwindSafe(|| use_it(self, &mut value)));
        self.resources
            .0
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(value));
        match outcome {
            Ok(result) => Some(result),
            Err(panic) => resume_unwind(panic),
        }
    }
}
