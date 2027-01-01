//! Calling behaviours, and the changes that have to call them: destroy, remove and disable.
//!
//! A method of a behaviour is called with the component taken out of its slot. While any method runs, the scene
//! is "inside a callback" (`depth > 0`); what cannot be done there is kept and done when the outermost one has
//! returned.

use std::any::Any;
use std::collections::{HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Mutex, PoisonError};

use object_system::events::{ComponentRemoved, ObjectDestroyed};
use object_system::{FrameContext, ObjectId, Scene, SceneError, SceneResult};
use reflection::{Reflect, TypeKey};

use super::{OopScene, busy_object};
use crate::behaviour::{Hook, UpdateContext};
use crate::commands::{Command, CommandError, Commands, ObjectTarget};

/// How deep callbacks may nest (an `on_destroy` that destroys an object whose `on_destroy` destroys another)
/// before a destroy, remove or `on_disable` is put off instead, so that a long chain cannot overflow the call stack.
const MAX_NESTING: u32 = 32;

/// Where a behaviour is in its life. All false for a plain component.
#[derive(Clone, Copy, Default)]
pub(super) struct Life {
    /// `on_enable` was called and `on_disable` not since.
    pub(super) enabled: bool,
    /// `on_enable` was called at least once, so `on_destroy` is due.
    pub(super) woken: bool,
    /// `on_start` was called.
    pub(super) started: bool,
}

/// A change that waits for the running callbacks to return.
pub(super) enum Pending {
    Destroy(ObjectId),
    Remove(ObjectId, u64),
    Deactivate(ObjectId),
}

type Panic = Box<dyn Any + Send>;

/// The state of running behaviours.
#[derive(Default)]
pub(super) struct Runtime {
    /// Operations and callbacks in progress.
    pub(super) depth: u32,
    /// Whether `update` is running its behaviours.
    pub(super) updating: bool,
    /// Whether commands are being applied.
    pub(super) applying: bool,
    /// The frame of the last update.
    pub(super) frame: FrameContext,
    /// Objects that are being destroyed; their structure is frozen.
    pub(super) dying: HashSet<ObjectId>,
    /// The objects of the methods that are running, outermost first.
    running: Vec<ObjectId>,
    pub(super) pending: VecDeque<Pending>,
    pub(super) commands: Vec<Command>,
    pub(super) errors: Vec<CommandError>,
    /// The first panic of a callback, to be passed on when the outermost operation ends. In a `Mutex` only so
    /// that the scene stays `Sync`.
    panic: Mutex<Option<Panic>>,
}

impl Runtime {
    pub(super) fn keep_panic(&self, panic: Panic) {
        self.panic
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(panic);
    }

    pub(super) fn panicked(&self) -> bool {
        self.panic
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    fn take_panic(&mut self) -> Option<Panic> {
        self.panic
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl OopScene {
    /// Records changes that are made later: after the running update, or else before the next operation that
    /// calls behaviours returns.
    pub fn commands(&mut self) -> Commands<'_> {
        Commands(&mut self.run.commands)
    }

    /// The commands that were refused since the last update started, and empties the list.
    pub fn take_command_errors(&mut self) -> Vec<CommandError> {
        std::mem::take(&mut self.run.errors)
    }

    /// Runs a change that may call behaviours, then does what was put off.
    pub(super) fn operation<R>(&mut self, change: impl FnOnce(&mut Self) -> R) -> R {
        self.run.depth += 1;
        let result = change(self);
        self.run.depth -= 1;
        self.finish();
        result
    }

    /// Outside all callbacks: applies what was put off, then the commands, then passes a panic on.
    pub(super) fn finish(&mut self) {
        if self.run.depth != 0 {
            return;
        }
        self.run.depth = 1;
        while let Some(pending) = self.run.pending.pop_front() {
            match pending {
                Pending::Destroy(object) if self.contains(object) => self.teardown(&[object]),
                Pending::Destroy(_) => {}
                Pending::Remove(object, serial) => self.remove_now(object, serial),
                Pending::Deactivate(object) => self.deactivate(object),
            }
        }
        self.run.depth = 0;
        if self.run.updating || self.run.applying {
            return;
        }
        self.run.applying = true;
        while !self.run.commands.is_empty() && !self.run.panicked() {
            let mut commands = std::mem::take(&mut self.run.commands)
                .into_iter()
                .peekable();
            while let Some(command) = commands.next() {
                if self.run.panicked() {
                    break;
                }
                if let Command::Destroy(target) = command {
                    // Destroys that follow one another are done as one.
                    let mut targets = vec![target];
                    while let Some(Command::Destroy(target)) =
                        commands.next_if(|next| matches!(next, Command::Destroy(_)))
                    {
                        targets.push(target);
                    }
                    self.destroy_targets(&targets);
                } else if let Err(error) = command.apply(self) {
                    self.run.errors.push(error);
                }
            }
        }
        self.run.applying = false;
        if let Some(panic) = self.run.take_panic() {
            self.run.commands.clear();
            resume_unwind(panic);
        }
    }

    /// Destroys the targets that are there; one that is gone already is not an error.
    fn destroy_targets(&mut self, targets: &[ObjectTarget]) {
        let objects: Vec<ObjectId> = targets
            .iter()
            .filter_map(|&target| match target {
                ObjectTarget::Id(id) => Some(id),
                ObjectTarget::Uuid(uuid) => self.find_by_uuid(uuid),
            })
            .filter(|&id| self.contains(id))
            .collect();
        if let Err(error) = self.destroy_many(&objects) {
            self.run.errors.push(CommandError::Scene(error));
        }
    }

    /// Calls one method of the behaviour with this serial, if it is there and not already running.
    pub(super) fn call(&mut self, object: ObjectId, serial: u64, hook: Hook) {
        let Some(slot) = self.slot_mut(object, serial) else {
            return;
        };
        let (key, Some(mut value)) = (slot.key, slot.value.take()) else {
            return;
        };
        match hook {
            Hook::Enable => {
                slot.life.enabled = true;
                slot.life.woken = true;
            }
            Hook::Start => slot.life.started = true,
            Hook::FixedUpdate | Hook::Update | Hook::LateUpdate => {}
            Hook::Disable => slot.life.enabled = false,
            Hook::Destroy => slot.life.woken = false,
        }
        let life = slot.life;
        self.invoke(object, key, &mut *value, hook);

        if let Some(slot) = self.slot_mut(object, serial) {
            slot.value = Some(value);
            // The method disabled its own object: its `on_disable` could not be called while it ran.
            if slot.life.enabled && !self.is_active(object).unwrap_or(false) {
                self.call(object, serial, Hook::Disable);
            }
        } else {
            // The method removed its own component: the rest of its life happens now.
            if life.enabled {
                self.invoke(object, key, &mut *value, Hook::Disable);
            }
            if life.woken {
                self.invoke(object, key, &mut *value, Hook::Destroy);
            }
        }
    }

    fn invoke(&mut self, object: ObjectId, key: TypeKey, value: &mut dyn Reflect, hook: Hook) {
        let Some(run) = self.registry.get(key).and_then(|entry| entry.run()) else {
            return;
        };
        let frame = self.run.frame;
        self.run.depth += 1;
        self.run.running.push(object);
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            run(
                value,
                hook,
                &mut UpdateContext {
                    object,
                    frame: &frame,
                    scene: self,
                },
            );
        }));
        self.run.running.pop();
        self.run.depth -= 1;
        if let Err(panic) = outcome {
            self.run.keep_panic(panic);
        }
    }

    /// `root` and its descendants, parents before children.
    fn subtree(&self, root: ObjectId) -> Vec<ObjectId> {
        let mut order = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let Ok(object) = self.object(id) else {
                continue;
            };
            order.push(id);
            stack.extend(object.children.iter().rev().copied());
        }
        order
    }

    /// The serials of an object's components, last added first.
    fn serials_reversed(&self, object: ObjectId) -> Vec<u64> {
        self.object(object).map_or_else(
            |_| Vec::new(),
            |object| {
                object
                    .components
                    .iter()
                    .rev()
                    .map(|slot| slot.serial)
                    .collect()
            },
        )
    }

    /// Calls `on_disable` for the behaviours of the subtree that are enabled but no longer active, children
    /// before parents.
    pub(super) fn deactivate(&mut self, root: ObjectId) {
        if self.run.depth > MAX_NESTING {
            self.run.pending.push_back(Pending::Deactivate(root));
            return;
        }
        for object in self.subtree(root).into_iter().rev() {
            for serial in self.serials_reversed(object) {
                let due = self
                    .slot_mut(object, serial)
                    .is_some_and(|slot| slot.life.enabled);
                if due && !self.is_active(object).unwrap_or(true) {
                    self.call(object, serial, Hook::Disable);
                }
            }
        }
    }

    pub(super) fn destroy(&mut self, root: ObjectId) -> SceneResult<()> {
        self.object(root)?;
        if self.run.dying.contains(&root) {
            return Ok(());
        }
        let subtree = self.subtree(root);
        // A method that is running keeps its object alive until it returns.
        let running = subtree.iter().any(|id| self.run.running.contains(id));
        if running || self.run.depth > MAX_NESTING {
            self.run.dying.extend(subtree);
            self.run.pending.push_back(Pending::Destroy(root));
        } else {
            self.teardown(&[root]);
        }
        Ok(())
    }

    /// Ends the lives of the behaviours of some subtrees, then removes them. The roots must be alive.
    fn teardown(&mut self, roots: &[ObjectId]) {
        // Every object of the subtrees once, listed subtree by subtree, parents before children. A root below
        // another one is skipped when its ancestor is walked, or walked first: either way children come first
        // when a list is read backwards.
        let mut batch = HashSet::new();
        let mut tops = Vec::new();
        let mut groups = Vec::new();
        for &root in roots {
            let mut group = Vec::new();
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                let Ok(object) = self.object(id) else {
                    continue;
                };
                if batch.insert(id) {
                    group.push(id);
                    stack.extend(object.children.iter().rev().copied());
                }
            }
            if !group.is_empty() {
                tops.push(root);
                groups.push(group);
            }
        }
        self.run.dying.extend(batch.iter().copied());
        for group in &groups {
            for &object in group.iter().rev() {
                for serial in self.serials_reversed(object) {
                    self.end_life(object, serial);
                }
            }
        }

        // Each list of children is gone through once, however many of them go.
        let parents: HashSet<Option<ObjectId>> = tops
            .iter()
            .filter_map(|&top| self.object(top).ok())
            .map(|object| object.parent)
            .filter(|parent| parent.is_none_or(|parent| !batch.contains(&parent)))
            .collect();
        for parent in parents {
            let siblings = self.siblings_mut(parent);
            if let [only] = tops[..] {
                // The common case of one root: comparing is far cheaper than looking up every sibling.
                siblings.retain(|&other| other != only);
            } else {
                siblings.retain(|other| !batch.contains(other));
            }
        }
        for &id in groups.iter().flat_map(|group| group.iter().rev()) {
            let slot = &mut self.slots[id.index() as usize];
            let removed = slot.object.take().expect("a dying object stays until here");
            // A slot whose generation cannot grow any more is retired instead of reused.
            if let Some(next) = slot.generation.checked_add(1) {
                slot.generation = next;
                self.free.push(id.index());
            }
            self.by_uuid.remove(&removed.uuid);
            self.live -= 1;
            self.run.dying.remove(&id);
            self.announce(&ObjectDestroyed {
                object: id,
                uuid: removed.uuid,
            });
        }
    }

    /// Destroys many objects and their descendants at once: much faster than one call each when many are
    /// children of one object.
    ///
    /// The behaviours of all of them are told before any is removed. The ids may repeat and may lie below one
    /// another. Called from a behaviour or a handler of its callbacks, it destroys them one after the other.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`](object_system::SceneError::UnknownObject) if one of them is not alive;
    /// nothing is destroyed then.
    pub fn destroy_many(&mut self, objects: &[ObjectId]) -> SceneResult<()> {
        for &object in objects {
            self.object(object)?;
        }
        self.operation(|scene| {
            if scene.run.depth > 1 {
                for &object in objects {
                    // Gone already if it lay below an earlier one.
                    if scene.contains(object) {
                        scene.destroy(object)?;
                    }
                }
            } else {
                scene.teardown(objects);
            }
            Ok(())
        })
    }

    /// `on_disable` and `on_destroy`, as far as they are due.
    fn end_life(&mut self, object: ObjectId, serial: u64) {
        if self
            .slot_mut(object, serial)
            .is_some_and(|slot| slot.life.enabled)
        {
            self.call(object, serial, Hook::Disable);
        }
        if self
            .slot_mut(object, serial)
            .is_some_and(|slot| slot.life.woken)
        {
            self.call(object, serial, Hook::Destroy);
        }
    }

    pub(super) fn remove(&mut self, object: ObjectId, component: TypeKey) -> SceneResult<()> {
        self.object(object)?;
        if self.run.dying.contains(&object) {
            return Err(busy_object(object));
        }
        let put_off = self.run.depth > MAX_NESTING;
        let slot = self
            .object_mut(object)?
            .components
            .iter_mut()
            .find(|slot| slot.key == component)
            .ok_or_else(|| SceneError::ComponentMissing {
                object,
                type_path: component.path().to_owned(),
            })?;
        if slot.removing {
            return Ok(());
        }
        let serial = slot.serial;
        // A running behaviour is removed at once; `call` ends its life when its method returns.
        if put_off && slot.value.is_some() && slot.life.woken {
            slot.removing = true;
            self.run.pending.push_back(Pending::Remove(object, serial));
        } else {
            self.remove_now(object, serial);
        }
        Ok(())
    }

    fn remove_now(&mut self, object: ObjectId, serial: u64) {
        let Some(slot) = self.slot_mut(object, serial) else {
            return;
        };
        let key = slot.key;
        if slot.value.is_some() {
            slot.removing = true;
            self.end_life(object, serial);
        }
        let Ok(target) = self.object_mut(object) else {
            return;
        };
        target.components.retain(|slot| slot.serial != serial);
        self.touched(key);
        self.announce(&ComponentRemoved {
            object,
            component: key,
        });
    }
}
