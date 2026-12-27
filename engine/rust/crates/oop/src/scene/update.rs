//! What `Scene::update` does.
//!
//! The behaviours to run are listed when the update starts. Whatever a behaviour does to the scene can take
//! entries away from that list (destroy, remove, disable) but never adds to it.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use object_system::{FrameContext, ObjectId, Scene, SceneError, SceneResult};
use reflection::{Reflect, TypeKey};

use super::OopScene;
use crate::behaviour::UpdateContext;

/// One behaviour that was there when the update started.
#[derive(Clone, Copy)]
struct Scheduled {
    object: ObjectId,
    key: TypeKey,
    /// Tells this component apart from one of the same type added later.
    serial: u64,
}

impl OopScene {
    pub(super) fn run_update(&mut self, frame: &FrameContext) -> SceneResult<()> {
        if self.updating {
            return Err(SceneError::Unsupported {
                what: "an update is already running".to_owned(),
            });
        }
        let schedule = self.schedule();
        self.updating = true;
        let outcome = self.run_scheduled(&schedule, frame);
        self.updating = false;
        if let Err(panic) = outcome {
            resume_unwind(panic);
        }
        Ok(())
    }

    /// The behaviours of the active objects, in hierarchy order.
    fn schedule(&self) -> Vec<Scheduled> {
        let mut schedule = Vec::new();
        let mut stack: Vec<ObjectId> = self.roots.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let Ok(object) = self.object(id) else {
                continue;
            };
            if !object.enabled {
                continue;
            }
            schedule.extend(
                object
                    .components
                    .iter()
                    .filter(|slot| {
                        self.registry
                            .get(slot.key)
                            .is_some_and(|entry| entry.update().is_some())
                    })
                    .map(|slot| Scheduled {
                        object: id,
                        key: slot.key,
                        serial: slot.serial,
                    }),
            );
            stack.extend(object.children.iter().rev().copied());
        }
        schedule
    }

    /// Runs the list; stops at the first behaviour that panics, after putting its component back.
    fn run_scheduled(
        &mut self,
        schedule: &[Scheduled],
        frame: &FrameContext,
    ) -> Result<(), Box<dyn Any + Send>> {
        for &entry in schedule {
            let Some(update) = self
                .registry
                .get(entry.key)
                .and_then(|registered| registered.update())
            else {
                continue;
            };
            if !self.is_active(entry.object).unwrap_or(false) {
                continue;
            }
            // Gone if an earlier behaviour removed or replaced the component.
            let Some(mut value) = self.take_component(entry) else {
                continue;
            };
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                update(
                    &mut *value,
                    &mut UpdateContext {
                        object: entry.object,
                        frame,
                        scene: self,
                    },
                );
            }));
            self.put_back(entry, value);
            outcome?;
        }
        Ok(())
    }

    /// Takes a component out of its slot for the time its behaviour runs.
    fn take_component(&mut self, entry: Scheduled) -> Option<Box<dyn Reflect>> {
        self.object_mut(entry.object)
            .ok()?
            .components
            .iter_mut()
            .find(|slot| slot.serial == entry.serial)?
            .value
            .take()
    }

    /// Puts it back; if the object or that component is gone, the value is dropped.
    fn put_back(&mut self, entry: Scheduled, value: Box<dyn Reflect>) {
        if let Ok(object) = self.object_mut(entry.object)
            && let Some(slot) = object
                .components
                .iter_mut()
                .find(|slot| slot.serial == entry.serial)
        {
            slot.value = Some(value);
        }
    }
}
