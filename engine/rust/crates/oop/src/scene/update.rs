//! What `Scene::update` does.
//!
//! The behaviours to run are listed when the update starts. Whatever a behaviour does to the scene can take
//! entries away from that list (destroy, remove, disable) but never adds to it. The list is gone through three
//! times: `on_enable`, then `on_start`, then `update`.

use object_system::{FrameContext, ObjectId, Scene, SceneError, SceneResult};

use super::OopScene;
use crate::behaviour::Hook;

/// One behaviour that was there when the update started.
#[derive(Clone, Copy)]
struct Scheduled {
    object: ObjectId,
    /// Tells this component apart from one of the same type added later.
    serial: u64,
}

impl OopScene {
    pub(super) fn run_update(&mut self, frame: &FrameContext) -> SceneResult<()> {
        if self.run.updating || self.run.applying || self.run.depth > 0 {
            return Err(SceneError::Unsupported {
                what: "an update cannot start while behaviours are running".to_owned(),
            });
        }
        self.run.errors.clear();
        self.run.frame = *frame;
        let schedule = self.schedule();
        self.run.updating = true;
        for hook in [Hook::Enable, Hook::Start, Hook::Update] {
            for &entry in &schedule {
                if self.run.panicked() {
                    break;
                }
                self.operation(|scene| scene.step(entry, hook));
            }
        }
        self.run.updating = false;
        if self.run.panicked() {
            self.run.commands.clear();
        }
        self.finish();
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
                            .is_some_and(|entry| entry.run().is_some())
                    })
                    .map(|slot| Scheduled {
                        object: id,
                        serial: slot.serial,
                    }),
            );
            stack.extend(object.children.iter().rev().copied());
        }
        schedule
    }

    /// Calls `hook` for one entry of the list if it is still due.
    fn step(&mut self, entry: Scheduled, hook: Hook) {
        let active = self.is_active(entry.object).unwrap_or(false);
        let Some(slot) = self.slot_mut(entry.object, entry.serial) else {
            return;
        };
        let life = slot.life;
        let due = match hook {
            Hook::Enable => !life.enabled && active,
            Hook::Start => life.enabled && !life.started,
            Hook::Update => life.enabled && life.started,
            Hook::Disable | Hook::Destroy => false,
        };
        if due {
            self.call(entry.object, entry.serial, hook);
        }
    }
}
