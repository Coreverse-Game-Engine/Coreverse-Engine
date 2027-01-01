//! The scene of the classic object model.

mod clock;
mod events;
mod integrity;
mod io;
mod lifecycle;
mod query;
mod registry;
mod resources;
mod transform;
mod update;

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use event::EventBus;
use object_system::events::{
    ComponentAdded, ObjectCreated, ObjectEnabledChanged, ObjectRenamed, ObjectReparented,
};
use object_system::{
    Component, ComponentRegistrar, FrameContext, GlobalTransform, ObjectDesc, ObjectId,
    ObjectModel, ObjectUuid, Scene, SceneError, SceneExt, SceneResult, Transform,
};
use reflection::{Reflect, TypeKey, Typed};

use self::clock::FixedClock;
use self::events::EventQueues;
use self::lifecycle::{Life, Runtime};
use self::registry::{Registered, Registry};
use self::resources::Resources;
use crate::behaviour::Behaviour;

/// A component of an object. `value` is `None` only while the component's own behaviour is running.
struct ComponentSlot {
    key: TypeKey,
    /// Unique in the scene: a component removed and added again gets a new one.
    serial: u64,
    value: Option<Box<dyn Reflect>>,
    life: Life,
    /// Set while the component is on its way out, so that removing it again does nothing.
    removing: bool,
}

struct GameObject {
    uuid: ObjectUuid,
    name: String,
    enabled: bool,
    /// Whether the object and every ancestor are enabled; kept up to date so that asking is cheap however deep
    /// the hierarchy is.
    active: bool,
    parent: Option<ObjectId>,
    children: Vec<ObjectId>,
    components: Vec<ComponentSlot>,
    /// The world transform, as of the last propagation.
    global: Option<GlobalTransform>,
}

struct Slot {
    generation: u32,
    object: Option<GameObject>,
}

/// The scene of the classic object model: a tree of objects with components, some of which are behaviours.
///
/// Implements [`Scene`] and [`ComponentRegistrar`]. Behaviour types are registered with
/// [`register_behaviour`](Self::register_behaviour). The host builds and fills the concrete scene first and
/// may then box it as a `dyn Scene`: registering is generic, so it is not available through the trait object.
pub struct OopScene {
    slots: Vec<Slot>,
    free: Vec<u32>,
    roots: Vec<ObjectId>,
    by_uuid: HashMap<ObjectUuid, ObjectId>,
    registry: Registry,
    bus: Option<EventBus>,
    live: usize,
    /// The serial the next component gets.
    serial: u64,
    /// What running behaviours need.
    run: Runtime,
    /// Whether the world transforms may be out of date.
    transforms_dirty: bool,
    clock: FixedClock,
    resources: Resources,
    events: EventQueues,
}

impl OopScene {
    /// An empty scene that knows no component types.
    #[must_use]
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            roots: Vec::new(),
            by_uuid: HashMap::new(),
            registry: Registry::default(),
            bus: None,
            live: 0,
            serial: 0,
            run: Runtime::default(),
            transforms_dirty: false,
            clock: FixedClock::default(),
            resources: Resources::default(),
            events: EventQueues::default(),
        }
    }

    /// Teaches the scene the component type `T` and makes it a behaviour: its
    /// [`update`](Behaviour::update) runs on every [`Scene::update`]. Registering a type again is fine, also
    /// first as a plain component with [`register_component`](ComponentRegistrar::register_component).
    ///
    /// # Errors
    ///
    /// [`SceneError::Unsupported`] if another type is already registered under the same type key.
    pub fn register_behaviour<T: Behaviour>(&mut self) -> SceneResult<()> {
        self.registry.register_behaviour::<T>()
    }

    fn next_serial(&mut self) -> u64 {
        let serial = self.serial;
        self.serial += 1;
        serial
    }

    fn object(&self, id: ObjectId) -> SceneResult<&GameObject> {
        self.slots
            .get(id.index() as usize)
            .filter(|slot| slot.generation == id.generation())
            .and_then(|slot| slot.object.as_ref())
            .ok_or(SceneError::UnknownObject { object: id })
    }

    fn object_mut(&mut self, id: ObjectId) -> SceneResult<&mut GameObject> {
        self.slots
            .get_mut(id.index() as usize)
            .filter(|slot| slot.generation == id.generation())
            .and_then(|slot| slot.object.as_mut())
            .ok_or(SceneError::UnknownObject { object: id })
    }

    /// Publishes an event. A panic of a handler during an operation that calls behaviours is kept, so that the
    /// operation can finish; otherwise it goes straight to the caller.
    fn announce<E: 'static>(&self, event: &E) {
        if let Some(bus) = &self.bus
            && let Err(panic) = catch_unwind(AssertUnwindSafe(|| bus.publish(event)))
        {
            if self.run.depth == 0 {
                resume_unwind(panic);
            }
            self.run.keep_panic(panic);
        }
    }

    fn slot_mut(&mut self, object: ObjectId, serial: u64) -> Option<&mut ComponentSlot> {
        self.object_mut(object)
            .ok()?
            .components
            .iter_mut()
            .find(|slot| slot.serial == serial)
    }

    /// Brings `active` up to date below `root`, after `root` was enabled, disabled or moved.
    fn refresh_active(&mut self, root: ObjectId) {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let Ok(object) = self.object(id) else {
                continue;
            };
            let parent_active = object
                .parent
                .is_none_or(|parent| self.object(parent).is_ok_and(|parent| parent.active));
            let active = parent_active && object.enabled;
            if active == object.active {
                // Then nothing below changes either.
                continue;
            }
            stack.extend(object.children.iter().copied());
            if let Ok(object) = self.object_mut(id) {
                object.active = active;
            }
        }
    }

    /// Notes that a `Transform` may be about to change.
    fn touched(&mut self, component: TypeKey) {
        if component == Transform::static_type_info().key() {
            self.transforms_dirty = true;
        }
    }

    fn siblings_mut(&mut self, parent: Option<ObjectId>) -> &mut Vec<ObjectId> {
        match parent {
            Some(parent) => {
                &mut self
                    .object_mut(parent)
                    .expect("the parent of a live object is alive")
                    .children
            }
            None => &mut self.roots,
        }
    }
}

impl OopScene {
    /// `set_parent`, giving a moved object the local transform `local` before anyone hears of the move.
    fn move_object(
        &mut self,
        object: ObjectId,
        parent: Option<ObjectId>,
        local: Option<Transform>,
    ) -> SceneResult<()> {
        let old_parent = self.object(object)?.parent;
        if let Some(parent) = parent {
            self.object(parent)?;
            let mut ancestor = Some(parent);
            while let Some(id) = ancestor {
                if id == object {
                    return Err(SceneError::HierarchyCycle { object, parent });
                }
                ancestor = self.object(id)?.parent;
            }
        }
        if old_parent == parent {
            return Ok(());
        }
        for moved in [Some(object), parent].into_iter().flatten() {
            if self.run.dying.contains(&moved) {
                return Err(busy_object(moved));
            }
        }
        self.operation(|scene| {
            scene
                .siblings_mut(old_parent)
                .retain(|&other| other != object);
            scene.siblings_mut(parent).push(object);
            scene.object_mut(object)?.parent = parent;
            scene.refresh_active(object);
            scene.transforms_dirty = true;
            if let Some(local) = local {
                *scene.get_mut::<Transform>(object)? = local;
            }
            scene.announce(&ObjectReparented {
                object,
                old_parent,
                new_parent: parent,
            });
            scene.deactivate(object);
            Ok(())
        })
    }
}

impl Default for OopScene {
    fn default() -> Self {
        Self::new()
    }
}

impl ComponentRegistrar for OopScene {
    fn register_component<T: Component>(&mut self) -> SceneResult<()> {
        self.registry.register_component::<T>()
    }
}

fn busy(object: ObjectId, key: TypeKey) -> SceneError {
    SceneError::ComponentBusy {
        object,
        type_path: key.path().to_owned(),
    }
}

impl Scene for OopScene {
    fn model(&self) -> ObjectModel {
        ObjectModel::Oop
    }

    fn event_bus(&self) -> Option<&EventBus> {
        self.bus.as_ref()
    }

    fn set_event_bus(&mut self, bus: Option<EventBus>) {
        self.bus = bus;
    }

    fn object_count(&self) -> usize {
        self.live
    }

    fn contains(&self, object: ObjectId) -> bool {
        self.object(object).is_ok()
    }

    fn objects(&self) -> Vec<ObjectId> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.object.is_some())
            .map(|(index, slot)| ObjectId::new(index as u32, slot.generation))
            .collect()
    }

    fn create_object(&mut self, desc: ObjectDesc) -> SceneResult<ObjectId> {
        let parent_active = match desc.parent {
            Some(parent) => self.object(parent)?.active,
            None => true,
        };
        let active = parent_active && desc.enabled;
        let uuid = match desc.uuid {
            Some(uuid) if uuid == ObjectUuid::nil() => return Err(SceneError::NilUuid),
            Some(uuid) if self.by_uuid.contains_key(&uuid) => {
                return Err(SceneError::DuplicateUuid { uuid });
            }
            Some(uuid) => uuid,
            None => ObjectUuid::new(),
        };
        if let Some(parent) = desc.parent {
            self.object(parent)?;
            if self.run.dying.contains(&parent) {
                return Err(busy_object(parent));
            }
        }
        let object = GameObject {
            uuid,
            name: desc.name,
            enabled: desc.enabled,
            active,
            parent: desc.parent,
            children: Vec::new(),
            components: Vec::new(),
            global: None,
        };
        let id = if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            slot.object = Some(object);
            ObjectId::new(index, slot.generation)
        } else {
            let index = self.slots.len() as u32;
            self.slots.push(Slot {
                generation: 0,
                object: Some(object),
            });
            ObjectId::new(index, 0)
        };
        self.siblings_mut(desc.parent).push(id);
        self.by_uuid.insert(uuid, id);
        self.live += 1;
        self.announce(&ObjectCreated {
            object: id,
            uuid,
            parent: desc.parent,
        });
        Ok(id)
    }

    fn destroy_object(&mut self, object: ObjectId) -> SceneResult<()> {
        self.operation(|scene| scene.destroy(object))
    }

    fn uuid(&self, object: ObjectId) -> SceneResult<ObjectUuid> {
        Ok(self.object(object)?.uuid)
    }

    fn find_by_uuid(&self, uuid: ObjectUuid) -> Option<ObjectId> {
        self.by_uuid.get(&uuid).copied()
    }

    fn name(&self, object: ObjectId) -> SceneResult<&str> {
        Ok(&self.object(object)?.name)
    }

    fn set_name(&mut self, object: ObjectId, name: &str) -> SceneResult<()> {
        let target = self.object_mut(object)?;
        if target.name == name {
            return Ok(());
        }
        name.clone_into(&mut target.name);
        self.announce(&ObjectRenamed { object });
        Ok(())
    }

    fn is_enabled(&self, object: ObjectId) -> SceneResult<bool> {
        Ok(self.object(object)?.enabled)
    }

    fn set_enabled(&mut self, object: ObjectId, enabled: bool) -> SceneResult<()> {
        let target = self.object_mut(object)?;
        if target.enabled == enabled {
            return Ok(());
        }
        target.enabled = enabled;
        self.refresh_active(object);
        self.operation(|scene| {
            scene.announce(&ObjectEnabledChanged { object, enabled });
            if !enabled {
                scene.deactivate(object);
            }
        });
        Ok(())
    }

    fn parent(&self, object: ObjectId) -> SceneResult<Option<ObjectId>> {
        Ok(self.object(object)?.parent)
    }

    fn set_parent(&mut self, object: ObjectId, parent: Option<ObjectId>) -> SceneResult<()> {
        self.move_object(object, parent, None)
    }

    fn children(&self, object: ObjectId) -> SceneResult<Vec<ObjectId>> {
        Ok(self.object(object)?.children.clone())
    }

    fn roots(&self) -> Vec<ObjectId> {
        self.roots.clone()
    }

    fn is_active(&self, object: ObjectId) -> SceneResult<bool> {
        Ok(self.object(object)?.active)
    }

    fn keeps_component_order(&self) -> bool {
        true
    }

    fn component_types(&self, object: ObjectId) -> SceneResult<Vec<TypeKey>> {
        Ok(self
            .object(object)?
            .components
            .iter()
            .map(|slot| slot.key)
            .collect())
    }

    fn has_component(&self, object: ObjectId, component: TypeKey) -> SceneResult<bool> {
        Ok(self
            .object(object)?
            .components
            .iter()
            .any(|slot| slot.key == component))
    }

    fn component(&self, object: ObjectId, component: TypeKey) -> SceneResult<&dyn Reflect> {
        let slot = self
            .object(object)?
            .components
            .iter()
            .find(|slot| slot.key == component)
            .ok_or_else(|| SceneError::ComponentMissing {
                object,
                type_path: component.path().to_owned(),
            })?;
        slot.value.as_deref().ok_or_else(|| busy(object, component))
    }

    fn component_mut(
        &mut self,
        object: ObjectId,
        component: TypeKey,
    ) -> SceneResult<&mut dyn Reflect> {
        self.touched(component);
        let slot = self
            .object_mut(object)?
            .components
            .iter_mut()
            .find(|slot| slot.key == component)
            .ok_or_else(|| SceneError::ComponentMissing {
                object,
                type_path: component.path().to_owned(),
            })?;
        slot.value
            .as_deref_mut()
            .ok_or_else(|| busy(object, component))
    }

    fn add_component(&mut self, object: ObjectId, value: Box<dyn Reflect>) -> SceneResult<()> {
        self.object(object)?;
        if self.run.dying.contains(&object) {
            return Err(busy_object(object));
        }
        let Some(info) = value.represented_type_info() else {
            return Err(SceneError::ComponentNotRegistered {
                type_path: value.type_info().path().to_owned(),
            });
        };
        let key = info.key();
        let build = self
            .registry
            .get(key)
            .map(Registered::build)
            .ok_or_else(|| SceneError::ComponentNotRegistered {
                type_path: key.path().to_owned(),
            })?;
        if self.has_component(object, key)? {
            return Err(SceneError::ComponentExists {
                object,
                type_path: key.path().to_owned(),
            });
        }
        let stored = build(value).map_err(|error| SceneError::InvalidComponent {
            type_path: key.path().to_owned(),
            reason: error.to_string(),
        })?;
        let serial = self.next_serial();
        self.object_mut(object)?.components.push(ComponentSlot {
            key,
            serial,
            value: Some(stored),
            life: Life::default(),
            removing: false,
        });
        self.touched(key);
        self.announce(&ComponentAdded {
            object,
            component: key,
        });
        Ok(())
    }

    fn remove_component(&mut self, object: ObjectId, component: TypeKey) -> SceneResult<()> {
        self.operation(|scene| scene.remove(object, component))
    }

    fn update(&mut self, frame: &FrameContext) -> SceneResult<()> {
        self.run_update(frame)
    }
}

/// The refusal to change the structure of an object that is being destroyed.
fn busy_object(object: ObjectId) -> SceneError {
    SceneError::Unsupported {
        what: format!("object {object} is being destroyed"),
    }
}
