//! The scene of the classic object model.

use std::any::TypeId;
use std::collections::HashMap;

use event::EventBus;
use object_system::events::{
    ComponentAdded, ComponentRemoved, ObjectCreated, ObjectDestroyed, ObjectEnabledChanged,
    ObjectRenamed, ObjectReparented,
};
use object_system::{
    Component, ComponentRegistrar, FrameContext, ObjectDesc, ObjectId, ObjectModel, ObjectUuid,
    Scene, SceneError, SceneResult,
};
use reflection::{Reflect, ReflectError, TypeKey};

use crate::behaviour::{Behaviour, UpdateContext};

/// Builds the stored value of a registered type from what `add_component` was given.
type Builder = fn(Box<dyn Reflect>) -> Result<Box<dyn Reflect>, ReflectError>;
/// Calls the `update` of the behaviour stored in a component.
type UpdateFn = fn(&mut dyn Reflect, &mut UpdateContext<'_>);

fn build<T: Component>(value: Box<dyn Reflect>) -> Result<Box<dyn Reflect>, ReflectError> {
    Ok(Box::new(value.take_or_convert::<T>()?))
}

fn run_update<T: Behaviour>(value: &mut dyn Reflect, cx: &mut UpdateContext<'_>) {
    if let Some(behaviour) = value.downcast_mut::<T>() {
        behaviour.update(cx);
    }
}

struct Registered {
    key: TypeKey,
    type_id: TypeId,
    build: Builder,
    update: Option<UpdateFn>,
}

/// A component of an object. `value` is `None` only while the component's own behaviour is running.
struct ComponentSlot {
    key: TypeKey,
    value: Option<Box<dyn Reflect>>,
}

struct GameObject {
    uuid: ObjectUuid,
    name: String,
    enabled: bool,
    parent: Option<ObjectId>,
    children: Vec<ObjectId>,
    components: Vec<ComponentSlot>,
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
    registered: Vec<Registered>,
    bus: Option<EventBus>,
    live: usize,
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
            registered: Vec::new(),
            bus: None,
            live: 0,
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
        self.register::<T>(Some(run_update::<T>))
    }

    fn register<T: Component>(&mut self, update: Option<UpdateFn>) -> SceneResult<()> {
        let key = T::static_type_info().key();
        let type_id = TypeId::of::<T>();
        match self.registered.iter_mut().find(|entry| entry.key == key) {
            Some(entry) if entry.type_id == type_id => {
                if update.is_some() {
                    entry.update = update;
                }
                Ok(())
            }
            Some(_) => Err(SceneError::Unsupported {
                what: format!("another type is already registered as `{}`", key.path()),
            }),
            None => {
                self.registered.push(Registered {
                    key,
                    type_id,
                    build: build::<T>,
                    update,
                });
                Ok(())
            }
        }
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

    fn announce<E: 'static>(&self, event: &E) {
        if let Some(bus) = &self.bus {
            bus.publish(event);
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

    /// The objects to update, in hierarchy order, without the subtrees of disabled objects.
    fn update_order(&self) -> Vec<ObjectId> {
        let mut order = Vec::with_capacity(self.live);
        let mut stack: Vec<ObjectId> = self.roots.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let Ok(object) = self.object(id) else {
                continue;
            };
            if object.enabled {
                order.push(id);
                stack.extend(object.children.iter().rev().copied());
            }
        }
        order
    }

    /// The behaviours of `id` with their update functions, in the order they were added.
    fn behaviours_of(&self, id: ObjectId) -> Vec<(TypeKey, UpdateFn)> {
        let Ok(object) = self.object(id) else {
            return Vec::new();
        };
        object
            .components
            .iter()
            .filter_map(|slot| {
                let entry = self.registered.iter().find(|entry| entry.key == slot.key)?;
                Some((slot.key, entry.update?))
            })
            .collect()
    }

    /// Takes a component out of its slot for the time its behaviour runs.
    fn take_component(&mut self, id: ObjectId, key: TypeKey) -> Option<Box<dyn Reflect>> {
        self.object_mut(id)
            .ok()?
            .components
            .iter_mut()
            .find(|slot| slot.key == key)?
            .value
            .take()
    }

    /// Puts it back; if the object or the component is gone, or the behaviour put a new one there, it is dropped.
    fn put_back(&mut self, id: ObjectId, key: TypeKey, value: Box<dyn Reflect>) {
        if let Ok(object) = self.object_mut(id)
            && let Some(slot) = object.components.iter_mut().find(|slot| slot.key == key)
            && slot.value.is_none()
        {
            slot.value = Some(value);
        }
    }
}

impl Default for OopScene {
    fn default() -> Self {
        Self::new()
    }
}

impl ComponentRegistrar for OopScene {
    fn register_component<T: Component>(&mut self) -> SceneResult<()> {
        self.register::<T>(None)
    }
}

fn not_readable(key: TypeKey) -> SceneError {
    SceneError::Unsupported {
        what: format!(
            "the `{}` component cannot be read while its behaviour is updating",
            key.path()
        ),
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
        }
        let object = GameObject {
            uuid,
            name: desc.name,
            enabled: desc.enabled,
            parent: desc.parent,
            children: Vec::new(),
            components: Vec::new(),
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
        let parent = self.object(object)?.parent;
        // Preorder with an explicit stack; reversed, every object comes after its descendants.
        let mut order = Vec::new();
        let mut stack = vec![object];
        while let Some(id) = stack.pop() {
            order.push(id);
            stack.extend(self.object(id)?.children.iter().copied());
        }
        self.siblings_mut(parent).retain(|&other| other != object);
        for &id in order.iter().rev() {
            let slot = &mut self.slots[id.index() as usize];
            let removed = slot.object.take().expect("collected as alive");
            // A slot whose generation cannot grow any more is retired instead of reused.
            if let Some(next) = slot.generation.checked_add(1) {
                slot.generation = next;
                self.free.push(id.index());
            }
            self.by_uuid.remove(&removed.uuid);
            self.live -= 1;
            self.announce(&ObjectDestroyed {
                object: id,
                uuid: removed.uuid,
            });
        }
        Ok(())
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
        self.announce(&ObjectEnabledChanged { object, enabled });
        Ok(())
    }

    fn parent(&self, object: ObjectId) -> SceneResult<Option<ObjectId>> {
        Ok(self.object(object)?.parent)
    }

    fn set_parent(&mut self, object: ObjectId, parent: Option<ObjectId>) -> SceneResult<()> {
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
        self.siblings_mut(old_parent)
            .retain(|&other| other != object);
        self.siblings_mut(parent).push(object);
        self.object_mut(object)?.parent = parent;
        self.announce(&ObjectReparented {
            object,
            old_parent,
            new_parent: parent,
        });
        Ok(())
    }

    fn children(&self, object: ObjectId) -> SceneResult<Vec<ObjectId>> {
        Ok(self.object(object)?.children.clone())
    }

    fn roots(&self) -> Vec<ObjectId> {
        self.roots.clone()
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
        slot.value.as_deref().ok_or_else(|| not_readable(component))
    }

    fn component_mut(
        &mut self,
        object: ObjectId,
        component: TypeKey,
    ) -> SceneResult<&mut dyn Reflect> {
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
            .ok_or_else(|| not_readable(component))
    }

    fn add_component(&mut self, object: ObjectId, value: Box<dyn Reflect>) -> SceneResult<()> {
        self.object(object)?;
        let Some(info) = value.represented_type_info() else {
            return Err(SceneError::ComponentNotRegistered {
                type_path: value.type_info().path().to_owned(),
            });
        };
        let key = info.key();
        let build = self
            .registered
            .iter()
            .find(|entry| entry.key == key)
            .map(|entry| entry.build)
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
        self.object_mut(object)?.components.push(ComponentSlot {
            key,
            value: Some(stored),
        });
        self.announce(&ComponentAdded {
            object,
            component: key,
        });
        Ok(())
    }

    fn remove_component(&mut self, object: ObjectId, component: TypeKey) -> SceneResult<()> {
        let target = self.object_mut(object)?;
        let Some(position) = target
            .components
            .iter()
            .position(|slot| slot.key == component)
        else {
            return Err(SceneError::ComponentMissing {
                object,
                type_path: component.path().to_owned(),
            });
        };
        target.components.remove(position);
        self.announce(&ComponentRemoved { object, component });
        Ok(())
    }

    fn update(&mut self, frame: &FrameContext) -> SceneResult<()> {
        for id in self.update_order() {
            let behaviours = self.behaviours_of(id);
            if behaviours.is_empty() || !self.is_active(id).unwrap_or(false) {
                continue;
            }
            for (key, update) in behaviours {
                // Gone if an earlier behaviour destroyed the object or removed the component.
                let Some(mut value) = self.take_component(id, key) else {
                    continue;
                };
                update(
                    &mut *value,
                    &mut UpdateContext {
                        object: id,
                        frame,
                        scene: self,
                    },
                );
                self.put_back(id, key, value);
            }
        }
        Ok(())
    }
}
