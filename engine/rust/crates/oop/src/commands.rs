//! Deferred changes to a scene.

use std::fmt;

use object_system::{Component, ObjectDesc, ObjectId, ObjectUuid, Scene, SceneError, SceneResult};
use reflection::{Reflect, TypeKey};

use crate::scene::OopScene;

/// The object a command is about: a live id, or the persistent id of an object that may not exist yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectTarget {
    /// An object that exists now.
    Id(ObjectId),
    /// An object by its persistent id, looked up when the command is applied.
    Uuid(ObjectUuid),
}

impl From<ObjectId> for ObjectTarget {
    fn from(id: ObjectId) -> Self {
        Self::Id(id)
    }
}

impl From<ObjectUuid> for ObjectTarget {
    fn from(uuid: ObjectUuid) -> Self {
        Self::Uuid(uuid)
    }
}

/// Why a command could not be applied.
#[derive(Clone, Debug, PartialEq)]
pub enum CommandError {
    /// The command names a persistent id that no object has.
    UnknownUuid(ObjectUuid),
    /// The scene refused the change.
    Scene(SceneError),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownUuid(uuid) => write!(f, "no object with the uuid {uuid}"),
            Self::Scene(error) => fmt::Display::fmt(error, f),
        }
    }
}

impl std::error::Error for CommandError {}

pub(crate) enum Command {
    Spawn(ObjectDesc),
    Destroy(ObjectTarget),
    Add(ObjectTarget, Box<dyn Reflect>),
    Remove(ObjectTarget, TypeKey),
    SetEnabled(ObjectTarget, bool),
    SetParent(ObjectTarget, Option<ObjectTarget>),
}

/// Records changes that the scene makes later, in the order they were recorded.
///
/// Recorded during an update, they are applied when every behaviour of it has run. Recorded by a method called
/// outside an update (the host destroyed or disabled something), they are applied before that call returns. A
/// command the scene refuses is skipped and kept for [`OopScene::take_command_errors`]. If a behaviour panics,
/// the commands that were not applied are dropped.
pub struct Commands<'a>(pub(crate) &'a mut Vec<Command>);

impl Commands<'_> {
    /// Creates an object. Returns its persistent id (the one in `desc`, or a new one), by which the later
    /// commands can name it. If `desc` asks for an id that is taken, this command fails and later commands with
    /// that id reach the object that has it.
    pub fn spawn(&mut self, mut desc: ObjectDesc) -> ObjectUuid {
        let uuid = *desc.uuid.get_or_insert_with(ObjectUuid::new);
        self.0.push(Command::Spawn(desc));
        uuid
    }

    /// Destroys an object and its descendants. An object that is already gone is not an error.
    pub fn destroy(&mut self, target: impl Into<ObjectTarget>) {
        self.0.push(Command::Destroy(target.into()));
    }

    /// Adds a component.
    pub fn add<T: Component>(&mut self, target: impl Into<ObjectTarget>, value: T) {
        self.0.push(Command::Add(target.into(), Box::new(value)));
    }

    /// Removes a component.
    pub fn remove<T: Component>(&mut self, target: impl Into<ObjectTarget>) {
        let key = T::static_type_info().key();
        self.0.push(Command::Remove(target.into(), key));
    }

    /// Enables or disables an object.
    pub fn set_enabled(&mut self, target: impl Into<ObjectTarget>, enabled: bool) {
        self.0.push(Command::SetEnabled(target.into(), enabled));
    }

    /// Moves an object under `parent`, or makes it a root.
    pub fn set_parent(&mut self, target: impl Into<ObjectTarget>, parent: Option<ObjectTarget>) {
        self.0.push(Command::SetParent(target.into(), parent));
    }
}

impl Command {
    pub(crate) fn apply(self, scene: &mut OopScene) -> Result<(), CommandError> {
        fn id(scene: &OopScene, target: ObjectTarget) -> Result<ObjectId, CommandError> {
            match target {
                ObjectTarget::Id(id) => Ok(id),
                ObjectTarget::Uuid(uuid) => scene
                    .find_by_uuid(uuid)
                    .ok_or(CommandError::UnknownUuid(uuid)),
            }
        }
        let result: SceneResult<()> = match self {
            Self::Spawn(desc) => scene.create_object(desc).map(drop),
            Self::Destroy(target) => match id(scene, target) {
                Ok(object) if scene.contains(object) => scene.destroy_object(object),
                _ => Ok(()),
            },
            Self::Add(target, value) => scene.add_component(id(scene, target)?, value),
            Self::Remove(target, key) => scene.remove_component(id(scene, target)?, key),
            Self::SetEnabled(target, enabled) => scene.set_enabled(id(scene, target)?, enabled),
            Self::SetParent(target, parent) => {
                let object = id(scene, target)?;
                let parent = parent.map(|parent| id(scene, parent)).transpose()?;
                scene.set_parent(object, parent)
            }
        };
        result.map_err(CommandError::Scene)
    }
}
