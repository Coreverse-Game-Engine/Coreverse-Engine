//! `World` as an `object-system` scene.

use event::EventBus;
use object_system::{
    Component, ComponentRegistrar, FrameContext, ObjectDesc, ObjectId, ObjectModel, ObjectUuid,
    Scene, SceneError, SceneResult,
};
use reflection::{Reflect, TypeKey};

use crate::entity::Entity;
use crate::world::World;

impl ComponentRegistrar for World {
    fn register_component<T: Component>(&mut self) -> SceneResult<()> {
        self.register::<T>().map(|_| ())
    }
}

impl Scene for World {
    fn model(&self) -> ObjectModel {
        ObjectModel::Ecs
    }

    fn event_bus(&self) -> Option<&EventBus> {
        self.bus.as_ref()
    }

    fn set_event_bus(&mut self, bus: Option<EventBus>) {
        self.bus = bus;
        self.attach_bridges();
    }

    fn object_count(&self) -> usize {
        self.len()
    }

    fn contains(&self, object: ObjectId) -> bool {
        World::contains(self, object.into())
    }

    fn objects(&self) -> Vec<ObjectId> {
        self.entities().into_iter().map(Into::into).collect()
    }

    fn create_object(&mut self, desc: ObjectDesc) -> SceneResult<ObjectId> {
        self.spawn_desc(desc).map(Into::into)
    }

    fn destroy_object(&mut self, object: ObjectId) -> SceneResult<()> {
        self.despawn(object.into())
    }

    fn uuid(&self, object: ObjectId) -> SceneResult<ObjectUuid> {
        Ok(self.record(object.into())?.uuid)
    }

    fn find_by_uuid(&self, uuid: ObjectUuid) -> Option<ObjectId> {
        self.by_uuid.get(&uuid).copied().map(Into::into)
    }

    fn name(&self, object: ObjectId) -> SceneResult<&str> {
        Ok(&self.record(object.into())?.name)
    }

    fn set_name(&mut self, object: ObjectId, name: &str) -> SceneResult<()> {
        self.rename(object.into(), name)
    }

    fn is_enabled(&self, object: ObjectId) -> SceneResult<bool> {
        Ok(self.record(object.into())?.enabled)
    }

    fn set_enabled(&mut self, object: ObjectId, enabled: bool) -> SceneResult<()> {
        self.set_enabled_flag(object.into(), enabled)
    }

    fn parent(&self, object: ObjectId) -> SceneResult<Option<ObjectId>> {
        Ok(self.record(object.into())?.parent.map(Into::into))
    }

    fn set_parent(&mut self, object: ObjectId, parent: Option<ObjectId>) -> SceneResult<()> {
        self.reparent(object.into(), parent.map(Entity::from))
    }

    fn children(&self, object: ObjectId) -> SceneResult<Vec<ObjectId>> {
        Ok(self
            .record(object.into())?
            .children
            .iter()
            .copied()
            .map(Into::into)
            .collect())
    }

    fn roots(&self) -> Vec<ObjectId> {
        self.roots.iter().copied().map(Into::into).collect()
    }

    fn component_types(&self, object: ObjectId) -> SceneResult<Vec<TypeKey>> {
        self.component_keys(object.into())
    }

    fn has_component(&self, object: ObjectId, component: TypeKey) -> SceneResult<bool> {
        self.has_by_key(object.into(), component)
    }

    fn component(&self, object: ObjectId, component: TypeKey) -> SceneResult<&dyn Reflect> {
        self.reflect_by_key(object.into(), component)
    }

    fn component_mut(
        &mut self,
        object: ObjectId,
        component: TypeKey,
    ) -> SceneResult<&mut dyn Reflect> {
        self.reflect_mut_by_key(object.into(), component)
    }

    fn add_component(&mut self, object: ObjectId, value: Box<dyn Reflect>) -> SceneResult<()> {
        let entity = Entity::from(object);
        self.record(entity)?;
        let Some(info) = value.represented_type_info() else {
            return Err(SceneError::ComponentNotRegistered {
                type_path: value.type_info().path().to_owned(),
            });
        };
        let key = info.key();
        let id =
            self.components
                .scene_id_of(key)
                .ok_or_else(|| SceneError::ComponentNotRegistered {
                    type_path: key.path().to_owned(),
                })?;
        self.insert_value(entity, id, value)
    }

    fn remove_component(&mut self, object: ObjectId, component: TypeKey) -> SceneResult<()> {
        self.remove_by_key(object.into(), component)
    }

    /// Runs the world's [`Schedule`](crate::Schedule): its stages in order, with the systems that cannot interfere
    /// at the same time if a thread pool was set. Commands that failed are in
    /// [`World::last_schedule_report`].
    fn update(&mut self, context: &FrameContext) -> SceneResult<()> {
        self.run_schedule(context);
        Ok(())
    }
}
