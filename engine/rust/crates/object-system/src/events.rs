//! What a scene announces on its event bus.
//!
//! Each change a scene accepts is announced once, after it has been made, with
//! [`EventBus::publish`](event::EventBus::publish) on the bus given by
//! [`Scene::set_event_bus`](crate::Scene::set_event_bus). A handler runs inside the call that made the change,
//! so it sees the ids and the data in the event but cannot reach the scene. A scene without a bus announces
//! nothing.

use reflection::TypeKey;

use crate::id::{ObjectId, ObjectUuid};

/// An object was created.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ObjectCreated {
    /// The new object.
    pub object: ObjectId,
    /// Its persistent id.
    pub uuid: ObjectUuid,
    /// Its parent, if it was created inside one.
    pub parent: Option<ObjectId>,
}

/// An object was destroyed.
///
/// Destroying an object destroys its descendants too; each one is announced, the descendants first, the
/// object itself last. When the event is published the object is already gone, so the id cannot be used to
/// ask the scene anything; the uuid names it for whoever kept track of it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ObjectDestroyed {
    /// The object that no longer exists.
    pub object: ObjectId,
    /// Its persistent id.
    pub uuid: ObjectUuid,
}

/// An object got another parent (or none).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ObjectReparented {
    /// The object that moved.
    pub object: ObjectId,
    /// Its parent before.
    pub old_parent: Option<ObjectId>,
    /// Its parent now.
    pub new_parent: Option<ObjectId>,
}

/// An object was given another name.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ObjectRenamed {
    /// The object.
    pub object: ObjectId,
}

/// An object was switched on or off.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ObjectEnabledChanged {
    /// The object.
    pub object: ObjectId,
    /// Whether it is enabled now.
    pub enabled: bool,
}

/// A component was added to an object.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ComponentAdded {
    /// The object.
    pub object: ObjectId,
    /// The type of the component.
    pub component: TypeKey,
}

/// A component was removed from an object with
/// [`remove_component`](crate::Scene::remove_component). Destroying the object does not announce this.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ComponentRemoved {
    /// The object.
    pub object: ObjectId,
    /// The type of the component.
    pub component: TypeKey,
}
