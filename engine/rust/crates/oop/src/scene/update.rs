//! What `Scene::update` does.
//!
//! The behaviours to run are listed when the update starts. Whatever a behaviour does to the scene can take
//! entries away from that list (destroy, remove, disable) but never adds to it. The list is ordered by priority,
//! then hierarchy, and gone through once per phase: `on_enable`, `on_start`, `fixed_update` (once per due step),
//! `update`, `late_update`.

use std::cmp::Reverse;
use std::num::NonZeroU32;
use std::time::Duration;

use object_system::{FrameContext, ObjectId, Scene, SceneError, SceneResult};

use super::OopScene;
use crate::behaviour::Hook;

/// One behaviour that was there when the update started.
#[derive(Clone, Copy)]
struct Scheduled {
    object: ObjectId,
    /// Tells this component apart from one of the same type added later.
    serial: u64,
    priority: i32,
}

impl OopScene {
    /// The length of the steps of `fixed_update`; one sixtieth of a second unless changed.
    #[must_use]
    pub fn fixed_timestep(&self) -> Duration {
        self.clock.step()
    }

    /// Changes the length of the steps of `fixed_update`, from the next update on.
    ///
    /// # Errors
    ///
    /// [`SceneError::Unsupported`] for a length of zero.
    pub fn set_fixed_timestep(&mut self, step: Duration) -> SceneResult<()> {
        if self.clock.set_step(step) {
            Ok(())
        } else {
            Err(SceneError::Unsupported {
                what: "a fixed timestep of zero".to_owned(),
            })
        }
    }

    /// The most fixed steps one update runs (8 unless changed). Time beyond that is dropped.
    pub fn set_max_fixed_steps(&mut self, steps: NonZeroU32) {
        self.clock.max_steps = steps;
    }

    /// How far into the next fixed step the scene is, from 0 to 1: for drawing between two states of the fixed
    /// steps.
    #[must_use]
    pub fn fixed_alpha(&self) -> f32 {
        self.clock.alpha()
    }

    pub(super) fn run_update(&mut self, frame: &FrameContext) -> SceneResult<()> {
        if self.run.updating || self.run.applying || self.run.depth > 0 {
            return Err(SceneError::Unsupported {
                what: "an update cannot start while behaviours are running".to_owned(),
            });
        }
        self.run.errors.clear();
        self.events.advance();
        self.run.frame = *frame;
        let schedule = self.schedule();
        let steps = self.clock.advance(frame.delta_seconds);
        let step_seconds = self.clock.step().as_secs_f32();
        self.run.updating = true;
        self.phase(&schedule, Hook::Enable);
        self.phase(&schedule, Hook::Start);
        for _ in 0..steps {
            let elapsed = self.clock.count_step();
            self.run.frame = FrameContext::new(frame.frame, step_seconds, elapsed);
            self.phase(&schedule, Hook::FixedUpdate);
        }
        self.run.frame = *frame;
        self.phase(&schedule, Hook::Update);
        self.phase(&schedule, Hook::LateUpdate);
        self.run.updating = false;
        if self.run.panicked() {
            self.run.commands.clear();
        }
        self.finish();
        self.propagate_transforms();
        Ok(())
    }

    /// Calls `hook` for every entry of the list that is still due, until one panics.
    fn phase(&mut self, schedule: &[Scheduled], hook: Hook) {
        for &entry in schedule {
            if self.run.panicked() {
                break;
            }
            self.operation(|scene| scene.step(entry, hook));
        }
    }

    /// The behaviours of the active objects, by priority, then in hierarchy order.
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
            schedule.extend(object.components.iter().filter_map(|slot| {
                let registered = self.registry.get(slot.key)?;
                registered.run()?;
                Some(Scheduled {
                    object: id,
                    serial: slot.serial,
                    priority: registered.priority(),
                })
            }));
            stack.extend(object.children.iter().rev().copied());
        }
        // Stable, so equal priorities keep the hierarchy order.
        schedule.sort_by_key(|entry| Reverse(entry.priority));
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
            Hook::FixedUpdate | Hook::Update | Hook::LateUpdate => life.enabled && life.started,
            Hook::Disable | Hook::Destroy => false,
        };
        if due {
            self.call(entry.object, entry.serial, hook);
        }
    }
}
