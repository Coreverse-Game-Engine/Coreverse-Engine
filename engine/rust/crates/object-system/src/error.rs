//! The errors of the scene contract.

use ccore::CoreError;

use crate::id::{ObjectId, ObjectUuid};

/// Why an operation on a [`Scene`](crate::Scene) was refused.
///
/// A refused operation changes nothing: a scene is never left half-changed by an error.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum SceneError {
    /// The id names no live object: it was never made by this scene, or the object was destroyed.
    #[error("no object {object} in the scene")]
    UnknownObject {
        /// The id that was not found.
        object: ObjectId,
    },
    /// Another object already has this persistent id.
    #[error("an object with the uuid {uuid} already exists")]
    DuplicateUuid {
        /// The id that is taken.
        uuid: ObjectUuid,
    },
    /// The persistent id is the nil uuid, which names nothing.
    #[error("the nil uuid cannot name an object")]
    NilUuid,
    /// Making `parent` the parent of `object` would make an object its own ancestor.
    #[error(
        "object {parent} cannot be the parent of {object}: it is that object or one of its descendants"
    )]
    HierarchyCycle {
        /// The object that was to be moved.
        object: ObjectId,
        /// The parent that was refused.
        parent: ObjectId,
    },
    /// The type of a component is not known to this scene (see
    /// [`ComponentRegistrar`](crate::ComponentRegistrar)).
    #[error("the component type `{type_path}` is not registered in this scene")]
    ComponentNotRegistered {
        /// The path of the type.
        type_path: String,
    },
    /// The object already has a component of this type; an object has at most one of each type.
    #[error("object {object} already has a `{type_path}` component")]
    ComponentExists {
        /// The object.
        object: ObjectId,
        /// The path of the component type.
        type_path: String,
    },
    /// The object has no component of this type.
    #[error("object {object} has no `{type_path}` component")]
    ComponentMissing {
        /// The object.
        object: ObjectId,
        /// The path of the component type.
        type_path: String,
    },
    /// The component exists but is in use: it cannot be read or changed right now, for instance while its own
    /// behaviour is running. The same request can succeed later.
    #[error("the `{type_path}` component of object {object} is in use")]
    ComponentBusy {
        /// The object.
        object: ObjectId,
        /// The path of the component type.
        type_path: String,
    },
    /// The value given as a component is not a value of the registered type and cannot be built into one.
    #[error("the value is not a valid `{type_path}` component: {reason}")]
    InvalidComponent {
        /// The path of the type that was meant.
        type_path: String,
        /// What was wrong.
        reason: String,
    },
    /// The scene's model does not offer this operation.
    #[error("not supported by this scene: {what}")]
    Unsupported {
        /// What was asked for.
        what: String,
    },
}

/// The result of a scene operation.
pub type SceneResult<T> = Result<T, SceneError>;

impl From<SceneError> for CoreError {
    fn from(error: SceneError) -> Self {
        let text = error.to_string();
        match error {
            SceneError::UnknownObject { .. } | SceneError::ComponentMissing { .. } => {
                Self::NotFound(text)
            }
            SceneError::DuplicateUuid { .. } | SceneError::ComponentExists { .. } => {
                Self::AlreadyExists(text)
            }
            SceneError::Unsupported { .. } => Self::Unsupported(text),
            SceneError::ComponentBusy { .. } => Self::InvalidState(text),
            SceneError::NilUuid
            | SceneError::HierarchyCycle { .. }
            | SceneError::ComponentNotRegistered { .. }
            | SceneError::InvalidComponent { .. } => Self::InvalidArgument(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_onto_core_errors() {
        let object = ObjectId::new(1, 0);
        assert!(matches!(
            CoreError::from(SceneError::UnknownObject { object }),
            CoreError::NotFound(_)
        ));
        assert!(matches!(
            CoreError::from(SceneError::DuplicateUuid {
                uuid: ObjectUuid::nil()
            }),
            CoreError::AlreadyExists(_)
        ));
        assert!(matches!(
            CoreError::from(SceneError::HierarchyCycle {
                object,
                parent: object
            }),
            CoreError::InvalidArgument(_)
        ));
        assert!(matches!(
            CoreError::from(SceneError::ComponentBusy {
                object,
                type_path: "game::Health".into()
            }),
            CoreError::InvalidState(_)
        ));
    }

    #[test]
    fn messages_name_what_went_wrong() {
        let text = SceneError::ComponentMissing {
            object: ObjectId::new(4, 2),
            type_path: "game::Health".into(),
        }
        .to_string();
        assert!(text.contains("4#2") && text.contains("game::Health"));
    }
}
