//! A deliberately simple [`Scene`], the oracle the other models are compared with.
//!
//! [`ReferenceScene`] keeps objects in a table of slots with generations and every component as a boxed
//! reflected value. It is neither fast nor meant for games: its only job is to be obviously correct, so that
//! the [`conformance`](crate::conformance) suite has one implementation that passes it by construction and the
//! real models can be tested against both the suite and this scene (the same operations, the same results).
//! Available with the `testing` feature.

use std::any::TypeId;
use std::collections::HashMap;

use event::EventBus;
use reflection::{Reflect, ReflectError, TypeKey};

use crate::error::{SceneError, SceneResult};
use crate::events::{
    ComponentAdded, ComponentRemoved, ObjectCreated, ObjectDestroyed, ObjectEnabledChanged,
    ObjectRenamed, ObjectReparented,
};
use crate::frame::FrameContext;
use crate::id::{ObjectId, ObjectUuid};
use crate::model::ObjectModel;
use crate::scene::{Component, ComponentRegistrar, ObjectDesc, Scene};

/// Builds the stored value of a registered type from what `add_component` was given.
type Builder = fn(Box<dyn Reflect>) -> Result<Box<dyn Reflect>, ReflectError>;

fn build<T: Component>(value: Box<dyn Reflect>) -> Result<Box<dyn Reflect>, ReflectError> {
    let concrete = value.take_or_convert::<T>()?;
    Ok(Box::new(concrete))
}

struct Registered {
    key: TypeKey,
    type_id: TypeId,
    build: Builder,
}

struct Record {
    uuid: ObjectUuid,
    name: String,
    enabled: bool,
    parent: Option<ObjectId>,
    children: Vec<ObjectId>,
    components: Vec<(TypeKey, Box<dyn Reflect>)>,
}

struct Slot {
    generation: u32,
    record: Option<Record>,
}

/// The simple scene. See the [module documentation](self).
///
/// It reports [`ObjectModel::Ecs`] as its model, since it has to say something; it is neither.
pub struct ReferenceScene {
    slots: Vec<Slot>,
    free: Vec<u32>,
    roots: Vec<ObjectId>,
    by_uuid: HashMap<ObjectUuid, ObjectId>,
    registered: Vec<Registered>,
    bus: Option<EventBus>,
    live: usize,
    updates: u64,
    last_frame: Option<FrameContext>,
}

impl ReferenceScene {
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
            updates: 0,
            last_frame: None,
        }
    }

    /// How many times [`Scene::update`] ran.
    #[must_use]
    pub fn update_count(&self) -> u64 {
        self.updates
    }

    /// The context of the last [`Scene::update`], if there was one.
    #[must_use]
    pub fn last_frame(&self) -> Option<FrameContext> {
        self.last_frame
    }

    fn record(&self, object: ObjectId) -> SceneResult<&Record> {
        self.slots
            .get(object.index() as usize)
            .filter(|slot| slot.generation == object.generation())
            .and_then(|slot| slot.record.as_ref())
            .ok_or(SceneError::UnknownObject { object })
    }

    fn record_mut(&mut self, object: ObjectId) -> SceneResult<&mut Record> {
        self.slots
            .get_mut(object.index() as usize)
            .filter(|slot| slot.generation == object.generation())
            .and_then(|slot| slot.record.as_mut())
            .ok_or(SceneError::UnknownObject { object })
    }

    fn announce<E: 'static>(&self, event: &E) {
        if let Some(bus) = &self.bus {
            bus.publish(event);
        }
    }

    fn detach(&mut self, object: ObjectId, parent: Option<ObjectId>) {
        let list = match parent {
            Some(parent) => {
                &mut self
                    .record_mut(parent)
                    .expect("the parent of a live object is alive")
                    .children
            }
            None => &mut self.roots,
        };
        list.retain(|&other| other != object);
    }

    fn attach(&mut self, object: ObjectId, parent: Option<ObjectId>) {
        match parent {
            Some(parent) => self
                .record_mut(parent)
                .expect("the parent was checked")
                .children
                .push(object),
            None => self.roots.push(object),
        }
    }
}

impl Default for ReferenceScene {
    fn default() -> Self {
        Self::new()
    }
}

impl ComponentRegistrar for ReferenceScene {
    fn register_component<T: Component>(&mut self) -> SceneResult<()> {
        let key = T::static_type_info().key();
        let type_id = TypeId::of::<T>();
        match self.registered.iter().find(|entry| entry.key == key) {
            Some(entry) if entry.type_id == type_id => Ok(()),
            Some(_) => Err(SceneError::Unsupported {
                what: format!("another type is already registered as `{}`", key.path()),
            }),
            None => {
                self.registered.push(Registered {
                    key,
                    type_id,
                    build: build::<T>,
                });
                Ok(())
            }
        }
    }
}

impl Scene for ReferenceScene {
    fn model(&self) -> ObjectModel {
        ObjectModel::Ecs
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
        self.record(object).is_ok()
    }

    fn objects(&self) -> Vec<ObjectId> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.record.is_some())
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
            self.record(parent)?;
        }
        let record = Record {
            uuid,
            name: desc.name,
            enabled: desc.enabled,
            parent: desc.parent,
            children: Vec::new(),
            components: Vec::new(),
        };
        let object = match self.free.pop() {
            Some(index) => {
                let slot = &mut self.slots[index as usize];
                slot.record = Some(record);
                ObjectId::new(index, slot.generation)
            }
            None => {
                let index = self.slots.len() as u32;
                self.slots.push(Slot {
                    generation: 0,
                    record: Some(record),
                });
                ObjectId::new(index, 0)
            }
        };
        self.attach(object, desc.parent);
        self.by_uuid.insert(uuid, object);
        self.live += 1;
        self.announce(&ObjectCreated {
            object,
            uuid,
            parent: desc.parent,
        });
        Ok(object)
    }

    fn destroy_object(&mut self, object: ObjectId) -> SceneResult<()> {
        let parent = self.record(object)?.parent;
        // Preorder with an explicit stack; reversed, every object comes after its descendants.
        let mut order = Vec::new();
        let mut stack = vec![object];
        while let Some(id) = stack.pop() {
            order.push(id);
            stack.extend(self.record(id)?.children.iter().copied());
        }
        self.detach(object, parent);
        for &id in order.iter().rev() {
            let index = id.index() as usize;
            let slot = &mut self.slots[index];
            let record = slot.record.take().expect("collected as alive");
            // A slot whose generation cannot grow any more is retired instead of reused.
            if let Some(next) = slot.generation.checked_add(1) {
                slot.generation = next;
                self.free.push(id.index());
            }
            self.by_uuid.remove(&record.uuid);
            self.live -= 1;
            self.announce(&ObjectDestroyed {
                object: id,
                uuid: record.uuid,
            });
        }
        Ok(())
    }

    fn uuid(&self, object: ObjectId) -> SceneResult<ObjectUuid> {
        Ok(self.record(object)?.uuid)
    }

    fn find_by_uuid(&self, uuid: ObjectUuid) -> Option<ObjectId> {
        self.by_uuid.get(&uuid).copied()
    }

    fn name(&self, object: ObjectId) -> SceneResult<&str> {
        Ok(&self.record(object)?.name)
    }

    fn set_name(&mut self, object: ObjectId, name: &str) -> SceneResult<()> {
        let record = self.record_mut(object)?;
        if record.name == name {
            return Ok(());
        }
        name.clone_into(&mut record.name);
        self.announce(&ObjectRenamed { object });
        Ok(())
    }

    fn is_enabled(&self, object: ObjectId) -> SceneResult<bool> {
        Ok(self.record(object)?.enabled)
    }

    fn set_enabled(&mut self, object: ObjectId, enabled: bool) -> SceneResult<()> {
        let record = self.record_mut(object)?;
        if record.enabled == enabled {
            return Ok(());
        }
        record.enabled = enabled;
        self.announce(&ObjectEnabledChanged { object, enabled });
        Ok(())
    }

    fn parent(&self, object: ObjectId) -> SceneResult<Option<ObjectId>> {
        Ok(self.record(object)?.parent)
    }

    fn set_parent(&mut self, object: ObjectId, parent: Option<ObjectId>) -> SceneResult<()> {
        let old_parent = self.record(object)?.parent;
        if let Some(parent) = parent {
            self.record(parent)?;
            let mut ancestor = Some(parent);
            while let Some(id) = ancestor {
                if id == object {
                    return Err(SceneError::HierarchyCycle { object, parent });
                }
                ancestor = self.record(id)?.parent;
            }
        }
        if old_parent == parent {
            return Ok(());
        }
        self.detach(object, old_parent);
        self.attach(object, parent);
        self.record_mut(object)?.parent = parent;
        self.announce(&ObjectReparented {
            object,
            old_parent,
            new_parent: parent,
        });
        Ok(())
    }

    fn children(&self, object: ObjectId) -> SceneResult<Vec<ObjectId>> {
        Ok(self.record(object)?.children.clone())
    }

    fn roots(&self) -> Vec<ObjectId> {
        self.roots.clone()
    }

    fn component_types(&self, object: ObjectId) -> SceneResult<Vec<TypeKey>> {
        Ok(self
            .record(object)?
            .components
            .iter()
            .map(|(key, _)| *key)
            .collect())
    }

    fn has_component(&self, object: ObjectId, component: TypeKey) -> SceneResult<bool> {
        Ok(self
            .record(object)?
            .components
            .iter()
            .any(|(key, _)| *key == component))
    }

    fn component(&self, object: ObjectId, component: TypeKey) -> SceneResult<&dyn Reflect> {
        self.record(object)?
            .components
            .iter()
            .find(|(key, _)| *key == component)
            .map(|(_, value)| &**value)
            .ok_or_else(|| SceneError::ComponentMissing {
                object,
                type_path: component.path().to_owned(),
            })
    }

    fn component_mut(
        &mut self,
        object: ObjectId,
        component: TypeKey,
    ) -> SceneResult<&mut dyn Reflect> {
        self.record_mut(object)?
            .components
            .iter_mut()
            .find(|(key, _)| *key == component)
            .map(|(_, value)| &mut **value)
            .ok_or_else(|| SceneError::ComponentMissing {
                object,
                type_path: component.path().to_owned(),
            })
    }

    fn add_component(&mut self, object: ObjectId, value: Box<dyn Reflect>) -> SceneResult<()> {
        self.record(object)?;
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
        self.record_mut(object)?.components.push((key, stored));
        self.announce(&ComponentAdded {
            object,
            component: key,
        });
        Ok(())
    }

    fn remove_component(&mut self, object: ObjectId, component: TypeKey) -> SceneResult<()> {
        let record = self.record_mut(object)?;
        let Some(position) = record
            .components
            .iter()
            .position(|(key, _)| *key == component)
        else {
            return Err(SceneError::ComponentMissing {
                object,
                type_path: component.path().to_owned(),
            });
        };
        record.components.remove(position);
        self.announce(&ComponentRemoved { object, component });
        Ok(())
    }

    fn update(&mut self, context: &FrameContext) -> SceneResult<()> {
        self.updates += 1;
        self.last_frame = Some(*context);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conformance;

    #[test]
    fn passes_the_conformance_suite() {
        conformance::run_all(ReferenceScene::new);
    }

    #[test]
    fn counts_updates() {
        let mut scene = ReferenceScene::new();
        let context = FrameContext::default().next(0.016);
        scene.update(&context).unwrap();
        scene.update(&context.next(0.016)).unwrap();
        assert_eq!(scene.update_count(), 2);
        assert_eq!(scene.last_frame().unwrap().frame, context.frame.next());
    }

    #[test]
    fn a_retired_slot_is_not_reused() {
        let mut scene = ReferenceScene::new();
        let object = scene.create_object(ObjectDesc::new("a")).unwrap();
        scene.slots[object.index() as usize].generation = u32::MAX;
        let object = ObjectId::new(object.index(), u32::MAX);
        scene.destroy_object(object).unwrap();
        assert!(scene.free.is_empty());
        let next = scene.create_object(ObjectDesc::new("b")).unwrap();
        assert_ne!(next.index(), object.index());
    }
}
