//! The contract of a scene: the object-safe [`Scene`] trait and what goes with it.

use event::EventBus;
use reflection::{Reflect, TypeKey, Typed};

use crate::error::{SceneError, SceneResult};
use crate::frame::FrameContext;
use crate::id::{ObjectId, ObjectUuid};
use crate::model::ObjectModel;
use crate::transform::Transform;

/// A type that can be a component of an object: reflected, owned, and safe to move between threads.
///
/// Every [`Typed`] type that is `Send + Sync + 'static` is one, there is nothing to implement. A model may
/// ask for more where it needs more (the ECS may want an opt-in for storage choices); this is what the common
/// contract needs.
pub trait Component: Typed + Send + Sync + 'static {}

impl<T: Typed + Send + Sync + 'static> Component for T {}

/// What to create an object with. Start from [`ObjectDesc::new`] and add what differs from the defaults.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ObjectDesc {
    /// The name. Names are for people and tools: they need not be unique and may be empty.
    pub name: String,
    /// The parent, which must exist. `None` makes the object a root.
    pub parent: Option<ObjectId>,
    /// The persistent id to give the object. `None` makes a new one. A loaded scene passes the ids it was
    /// saved with.
    pub uuid: Option<ObjectUuid>,
    /// Whether the object starts enabled.
    pub enabled: bool,
}

impl ObjectDesc {
    /// A description of an enabled root object called `name`, with a new persistent id.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            parent: None,
            uuid: None,
            enabled: true,
        }
    }

    /// Creates the object inside `parent`.
    #[must_use]
    pub fn with_parent(mut self, parent: ObjectId) -> Self {
        self.parent = Some(parent);
        self
    }

    /// Gives the object this persistent id.
    #[must_use]
    pub fn with_uuid(mut self, uuid: ObjectUuid) -> Self {
        self.uuid = Some(uuid);
        self
    }

    /// Creates the object switched off.
    #[must_use]
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

impl Default for ObjectDesc {
    fn default() -> Self {
        Self::new("")
    }
}

/// The part of a scene that depends on a component's type at compile time, so it cannot be in the
/// object-safe [`Scene`] trait.
///
/// A scene stores only the components whose types it has been told about. Registering is idempotent.
///
/// Registering is generic, so it is not available through a `dyn Scene`: the host registers on the concrete
/// scene (one routine generic over `R: ComponentRegistrar` serves every model) and boxes the scene afterwards.
pub trait ComponentRegistrar {
    /// Teaches the scene the component type `T`.
    ///
    /// # Errors
    ///
    /// [`SceneError::Unsupported`] if the model cannot store this type, for example because another type
    /// already has the same [`TypeKey`].
    fn register_component<T: Component>(&mut self) -> SceneResult<()>;
}

/// Registers the components every model has to be able to hold: [`Transform`].
///
/// # Errors
///
/// The error of [`ComponentRegistrar::register_component`].
pub fn register_standard_components<R: ComponentRegistrar + ?Sized>(
    registrar: &mut R,
) -> SceneResult<()> {
    registrar.register_component::<Transform>()
}

/// A world of objects, seen the same way whatever model holds it.
///
/// This is the surface the editor, the scene files and the tools use. It is object-safe: a `&mut dyn Scene`
/// is enough to show a hierarchy, edit a component through reflection, save and load. It is **not** how a
/// game is meant to run: queries, systems and behaviours belong to the model and use the model's own types.
///
/// # Contract
///
/// Every model has to follow these rules; the `conformance` suite (feature `testing`) tests them.
///
/// * **Ids.** [`create_object`](Self::create_object) returns an [`ObjectId`]. It stays valid until the
///   object is destroyed; after that every operation with it fails with [`SceneError::UnknownObject`], even
///   if the slot was reused. Persistent [`ObjectUuid`]s are unique in the scene and never the nil uuid.
/// * **Hierarchy.** An object has at most one parent. [`children`](Self::children) and
///   [`roots`](Self::roots) are in the order the objects were attached: a new object goes last, and
///   [`set_parent`](Self::set_parent) puts a moved object last in its new place. Destroying an object
///   destroys its descendants.
/// * **Components.** An object has at most one component of each type. A type has to be registered (see
///   [`ComponentRegistrar`]) before a component of it can be added. [`component_types`](Self::component_types)
///   lists each type once, in no particular order.
/// * **Atomicity.** An operation that fails changes nothing.
/// * **Events.** With an event bus set, every accepted change is announced once, after it is made, with the
///   events of [`events`](crate::events).
pub trait Scene: Send {
    /// The model that holds this scene.
    fn model(&self) -> ObjectModel;

    /// The bus the scene announces changes on, if any.
    fn event_bus(&self) -> Option<&EventBus>;

    /// Sets the bus the scene announces changes on, or turns announcing off with `None`.
    fn set_event_bus(&mut self, bus: Option<EventBus>);

    /// The number of live objects.
    fn object_count(&self) -> usize;

    /// Whether `object` names a live object.
    fn contains(&self, object: ObjectId) -> bool;

    /// Every live object, in no particular order.
    fn objects(&self) -> Vec<ObjectId>;

    /// Creates an object.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`] if the parent does not exist, [`SceneError::NilUuid`] or
    /// [`SceneError::DuplicateUuid`] for a given uuid that is not usable.
    fn create_object(&mut self, desc: ObjectDesc) -> SceneResult<ObjectId>;

    /// Destroys `object` and all its descendants, descendants first.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    fn destroy_object(&mut self, object: ObjectId) -> SceneResult<()>;

    /// The persistent id of `object`.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    fn uuid(&self, object: ObjectId) -> SceneResult<ObjectUuid>;

    /// The object with this persistent id, if there is one.
    fn find_by_uuid(&self, uuid: ObjectUuid) -> Option<ObjectId>;

    /// The name of `object`.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    fn name(&self, object: ObjectId) -> SceneResult<&str>;

    /// Renames `object`. Setting the name it already has changes nothing and announces nothing.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    fn set_name(&mut self, object: ObjectId, name: &str) -> SceneResult<()>;

    /// Whether `object` itself is enabled (see [`is_active`](Self::is_active) for the effect of its
    /// ancestors).
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    fn is_enabled(&self, object: ObjectId) -> SceneResult<bool>;

    /// Switches `object` on or off. The flag is stored and reported; what a disabled object stops doing
    /// (updating, being drawn) is up to the model and the systems. Setting the value it already has changes
    /// nothing and announces nothing.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    fn set_enabled(&mut self, object: ObjectId, enabled: bool) -> SceneResult<()>;

    /// The parent of `object`, `None` for a root.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    fn parent(&self, object: ObjectId) -> SceneResult<Option<ObjectId>>;

    /// Moves `object` (with everything below it) under `parent`, or makes it a root with `None`. Giving it the
    /// parent it already has changes nothing, not even the order, and announces nothing.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`] for either id, [`SceneError::HierarchyCycle`] if `parent` is `object` or
    /// one of its descendants.
    fn set_parent(&mut self, object: ObjectId, parent: Option<ObjectId>) -> SceneResult<()>;

    /// The children of `object`, in the order they were attached.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    fn children(&self, object: ObjectId) -> SceneResult<Vec<ObjectId>>;

    /// The objects without a parent, in the order they were attached.
    fn roots(&self) -> Vec<ObjectId>;

    /// Whether the order of [`component_types`](Self::component_types) means something, such as the order in
    /// which behaviours run. [`capture`](crate::data::capture) then saves the components in that order instead of
    /// sorting them by type path.
    fn keeps_component_order(&self) -> bool {
        false
    }

    /// The types of the components `object` has.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    fn component_types(&self, object: ObjectId) -> SceneResult<Vec<TypeKey>>;

    /// Whether `object` has a component of the type `component`.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    fn has_component(&self, object: ObjectId, component: TypeKey) -> SceneResult<bool>;

    /// The component of the type `component`, for reading through reflection.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`], [`SceneError::ComponentMissing`].
    fn component(&self, object: ObjectId, component: TypeKey) -> SceneResult<&dyn Reflect>;

    /// The component of the type `component`, for changing through reflection. Changing it announces
    /// nothing.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`], [`SceneError::ComponentMissing`].
    fn component_mut(
        &mut self,
        object: ObjectId,
        component: TypeKey,
    ) -> SceneResult<&mut dyn Reflect>;

    /// Adds a component. The type is the one `value` stands for
    /// ([`Reflect::represented_type_info`]): `value` is either a value of that type or a dynamic value of
    /// its shape (what the serialization crate reads from a file), which the scene builds the real value
    /// from.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`], [`SceneError::ComponentNotRegistered`] (also for a dynamic value that
    /// stands for no type), [`SceneError::ComponentExists`], [`SceneError::InvalidComponent`] if the value
    /// cannot be built into the registered type.
    fn add_component(&mut self, object: ObjectId, value: Box<dyn Reflect>) -> SceneResult<()>;

    /// Removes the component of the type `component`.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`], [`SceneError::ComponentMissing`].
    fn remove_component(&mut self, object: ObjectId, component: TypeKey) -> SceneResult<()>;

    /// Runs one update of the scene: what the model does each frame (the ECS runs its systems, the OOP model
    /// calls the behaviours of its objects).
    ///
    /// # Errors
    ///
    /// [`SceneError::Unsupported`] if the scene cannot update in its present state; a scene that has nothing
    /// to run returns `Ok(())`.
    fn update(&mut self, context: &FrameContext) -> SceneResult<()>;

    /// Whether `object` takes part in the world: it and all its ancestors are enabled.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    fn is_active(&self, object: ObjectId) -> SceneResult<bool> {
        let mut current = Some(object);
        while let Some(id) = current {
            if !self.is_enabled(id)? {
                return Ok(false);
            }
            current = self.parent(id)?;
        }
        Ok(true)
    }
}

/// Typed shortcuts over the by-key methods of [`Scene`], for code that knows the component type.
///
/// Implemented for every scene, `dyn Scene` included.
pub trait SceneExt: Scene {
    /// Whether `object` has a `T` component.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`].
    fn has<T: Component>(&self, object: ObjectId) -> SceneResult<bool> {
        self.has_component(object, T::static_type_info().key())
    }

    /// The `T` component of `object`.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`], [`SceneError::ComponentMissing`].
    fn get<T: Component>(&self, object: ObjectId) -> SceneResult<&T> {
        let key = T::static_type_info().key();
        self.component(object, key)?
            .downcast_ref::<T>()
            .ok_or_else(|| SceneError::ComponentMissing {
                object,
                type_path: key.path().to_owned(),
            })
    }

    /// The `T` component of `object`, for changing.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`], [`SceneError::ComponentMissing`].
    fn get_mut<T: Component>(&mut self, object: ObjectId) -> SceneResult<&mut T> {
        let key = T::static_type_info().key();
        self.component_mut(object, key)?
            .downcast_mut::<T>()
            .ok_or_else(|| SceneError::ComponentMissing {
                object,
                type_path: key.path().to_owned(),
            })
    }

    /// Adds `value` as a component of `object`.
    ///
    /// # Errors
    ///
    /// The errors of [`Scene::add_component`].
    fn add<T: Component>(&mut self, object: ObjectId, value: T) -> SceneResult<()> {
        self.add_component(object, Box::new(value))
    }

    /// Removes the `T` component of `object`.
    ///
    /// # Errors
    ///
    /// [`SceneError::UnknownObject`], [`SceneError::ComponentMissing`].
    fn remove<T: Component>(&mut self, object: ObjectId) -> SceneResult<()> {
        self.remove_component(object, T::static_type_info().key())
    }
}

impl<S: Scene + ?Sized> SceneExt for S {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desc_builders_set_only_what_they_name() {
        let parent = ObjectId::new(1, 0);
        let uuid = ObjectUuid::new();
        let desc = ObjectDesc::new("Lamp")
            .with_parent(parent)
            .with_uuid(uuid)
            .disabled();
        assert_eq!(desc.name, "Lamp");
        assert_eq!(desc.parent, Some(parent));
        assert_eq!(desc.uuid, Some(uuid));
        assert!(!desc.enabled);

        let plain = ObjectDesc::new("Plain");
        assert!(plain.parent.is_none() && plain.uuid.is_none() && plain.enabled);
        assert_eq!(ObjectDesc::default().name, "");
    }

    #[test]
    fn scene_is_object_safe() {
        fn takes(_: &mut dyn Scene) {}
        let _ = takes;
    }
}
