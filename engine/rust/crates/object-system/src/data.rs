//! The neutral form of a scene: what is saved, and what one model hands to another.
//!
//! [`SceneData`] describes a scene without naming any model's types: a list of objects with a name, a flag, a
//! parent and components, where each component is a type path and a [`Value`] of the
//! serialization crate. [`capture`] reads it out of any [`Scene`], [`apply`] builds objects from it in any
//! [`Scene`]. Because it is the same for both models, a scene saved from an ECS scene can be loaded into an
//! OOP one and back; the [`model`](SceneData::model) it carries only says what saved it.
//!
//! The text of the format is a document with the fields `format` (`"coreverse-scene"`), `version`, `model`
//! and `objects`; [`SceneData::to_value`] and [`SceneData::from_value`] turn it into and from a [`Value`],
//! [`SceneData::to_json_string`] and [`SceneData::from_json_str`] into and from JSON text. Saving it to a
//! file of a project is the business of the milestones that own projects and assets.

use std::collections::HashMap;

use reflection::TypeRegistry;
use serialization::json::{self, JsonOptions};
use serialization::{DeserializeError, SerializeError, Value};

use crate::error::SceneError;
use crate::id::{ObjectId, ObjectUuid};
use crate::model::{ObjectModel, UnknownObjectModel};
use crate::scene::{ObjectDesc, Scene};

/// The name of the format, the value of the `format` field.
pub const FORMAT_NAME: &str = "coreverse-scene";

/// The version of the format this crate writes and the newest it reads.
pub const FORMAT_VERSION: u32 = 1;

/// A whole scene in neutral form.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneData {
    /// The model that saved the scene. Information only: [`apply`] accepts data of either model.
    pub model: ObjectModel,
    /// The objects. [`capture`] writes every parent before its children, roots and children in their order;
    /// [`apply`] accepts any order.
    pub objects: Vec<ObjectData>,
}

/// One object of a [`SceneData`].
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectData {
    /// The persistent id of the object.
    pub uuid: ObjectUuid,
    /// The name.
    pub name: String,
    /// Whether the object is enabled.
    pub enabled: bool,
    /// The persistent id of the parent, `None` for a root. It must name another object of the same data.
    pub parent: Option<ObjectUuid>,
    /// The components, each type at most once.
    pub components: Vec<ComponentData>,
}

/// One component of an [`ObjectData`].
#[derive(Clone, Debug, PartialEq)]
pub struct ComponentData {
    /// The path of the component's type, as the type registry knows it (an alias or an old path is accepted
    /// when reading).
    pub type_path: String,
    /// The value, in the shape the serialization crate writes for the type.
    pub value: Value,
}

/// Why scene data could not be read, checked, captured or applied.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SceneDataError {
    /// The document is not a scene: its `format` is another text.
    #[error("not a scene document: the format is `{found}`, expected `{FORMAT_NAME}`")]
    WrongFormat {
        /// What the `format` field said.
        found: String,
    },
    /// The document was written by a newer version of the format.
    #[error("the scene document has version {found}, the newest this program reads is {supported}")]
    UnsupportedVersion {
        /// The version in the document.
        found: u64,
        /// The newest version this crate reads.
        supported: u32,
    },
    /// A part of the document has the wrong shape.
    #[error("invalid scene document at `{path}`: expected {expected}")]
    InvalidStructure {
        /// Where, as a path such as `objects[2].components[0].type`.
        path: String,
        /// What was expected there.
        expected: &'static str,
    },
    /// The `model` field names no model.
    #[error(transparent)]
    Model(#[from] UnknownObjectModel),
    /// An id is not a UUID.
    #[error("`{text}` is not a uuid")]
    InvalidUuid {
        /// The text.
        text: String,
    },
    /// The nil uuid names no object.
    #[error("an object has the nil uuid")]
    NilUuid,
    /// Two objects have the same uuid.
    #[error("two objects have the uuid {uuid}")]
    DuplicateUuid {
        /// The id.
        uuid: ObjectUuid,
    },
    /// An object names a parent that is not in the data.
    #[error("object {object} has the parent {parent}, which is not in the scene data")]
    UnknownParent {
        /// The object.
        object: ObjectUuid,
        /// The parent that is missing.
        parent: ObjectUuid,
    },
    /// The parents form a loop.
    #[error("object {object} is its own ancestor")]
    ParentCycle {
        /// An object on the loop.
        object: ObjectUuid,
    },
    /// An object has two components of one type.
    #[error("object {object} has two components of the type `{type_path}`")]
    DuplicateComponent {
        /// The object.
        object: ObjectUuid,
        /// The type.
        type_path: String,
    },
    /// The type registry does not know a component's type.
    #[error("the component type `{type_path}` is not in the type registry")]
    UnregisteredComponent {
        /// The path of the type.
        type_path: String,
    },
    /// A component could not be written.
    #[error("cannot write the `{type_path}` component: {source}")]
    ComponentWrite {
        /// The path of the type.
        type_path: String,
        /// Why.
        source: SerializeError,
    },
    /// A component could not be read.
    #[error("cannot read the `{type_path}` component: {source}")]
    ComponentRead {
        /// The path of the type.
        type_path: String,
        /// Why.
        source: DeserializeError,
    },
    /// The document could not be written as text.
    #[error("cannot write the scene document: {0}")]
    Write(#[source] SerializeError),
    /// The text is not a valid document.
    #[error("cannot read the scene document: {0}")]
    Read(#[source] DeserializeError),
    /// The scene refused an operation.
    #[error(transparent)]
    Scene(#[from] SceneError),
}

impl SceneData {
    /// Checks the data on its own, without a scene or a type registry: no nil or repeated uuid, every parent
    /// in the data, no loop of parents, no component type twice in an object.
    ///
    /// Takes time and memory proportional to the size of the data, also for a very deep hierarchy.
    ///
    /// # Errors
    ///
    /// The first problem found, as the matching variant.
    pub fn validate(&self) -> Result<(), SceneDataError> {
        let mut index: HashMap<ObjectUuid, usize> = HashMap::with_capacity(self.objects.len());
        for (position, object) in self.objects.iter().enumerate() {
            if object.uuid == ObjectUuid::nil() {
                return Err(SceneDataError::NilUuid);
            }
            if index.insert(object.uuid, position).is_some() {
                return Err(SceneDataError::DuplicateUuid { uuid: object.uuid });
            }
            let mut seen: Vec<&str> = Vec::with_capacity(object.components.len());
            for component in &object.components {
                if seen.contains(&component.type_path.as_str()) {
                    return Err(SceneDataError::DuplicateComponent {
                        object: object.uuid,
                        type_path: component.type_path.clone(),
                    });
                }
                seen.push(&component.type_path);
            }
        }
        for object in &self.objects {
            if let Some(parent) = object.parent
                && !index.contains_key(&parent)
            {
                return Err(SceneDataError::UnknownParent {
                    object: object.uuid,
                    parent,
                });
            }
        }
        // Follow every chain of parents once: 0 = not seen, 1 = on the chain being followed, 2 = done.
        let mut state = vec![0_u8; self.objects.len()];
        let mut chain: Vec<usize> = Vec::new();
        for start in 0..self.objects.len() {
            if state[start] != 0 {
                continue;
            }
            chain.clear();
            let mut current = Some(start);
            while let Some(position) = current {
                match state[position] {
                    2 => break,
                    1 => {
                        return Err(SceneDataError::ParentCycle {
                            object: self.objects[position].uuid,
                        });
                    }
                    _ => {}
                }
                state[position] = 1;
                chain.push(position);
                current = self.objects[position].parent.map(|parent| index[&parent]);
            }
            for &position in &chain {
                state[position] = 2;
            }
        }
        Ok(())
    }

    /// The data as a [`Value`]: a struct with `format`, `version`, `model` and `objects`.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let objects = self.objects.iter().map(object_to_value).collect();
        Value::Struct(vec![
            ("format".to_owned(), Value::String(FORMAT_NAME.to_owned())),
            ("version".to_owned(), Value::UInt(u64::from(FORMAT_VERSION))),
            (
                "model".to_owned(),
                Value::String(self.model.as_str().to_owned()),
            ),
            ("objects".to_owned(), Value::Seq(objects)),
        ])
    }

    /// Reads data from a [`Value`] written by [`to_value`](Self::to_value) (or read from its text), and
    /// [`validate`](Self::validate)s it.
    ///
    /// # Errors
    ///
    /// [`SceneDataError::WrongFormat`], [`SceneDataError::UnsupportedVersion`],
    /// [`SceneDataError::InvalidStructure`], [`SceneDataError::Model`], [`SceneDataError::InvalidUuid`], and
    /// the errors of [`validate`](Self::validate).
    pub fn from_value(value: &Value) -> Result<Self, SceneDataError> {
        let format = field(value, "format", "", "a struct with a `format` text")?
            .as_str()
            .ok_or_else(|| invalid("format", "text"))?;
        if format != FORMAT_NAME {
            return Err(SceneDataError::WrongFormat {
                found: format.to_owned(),
            });
        }
        let version = field(value, "version", "", "a `version` number")?
            .as_u64()
            .ok_or_else(|| invalid("version", "a whole number"))?;
        if version > u64::from(FORMAT_VERSION) {
            return Err(SceneDataError::UnsupportedVersion {
                found: version,
                supported: FORMAT_VERSION,
            });
        }
        let model: ObjectModel = field(value, "model", "", "a `model` text")?
            .as_str()
            .ok_or_else(|| invalid("model", "text"))?
            .parse()?;
        let items = field(value, "objects", "", "an `objects` list")?
            .as_seq()
            .ok_or_else(|| invalid("objects", "a list"))?;
        let mut objects = Vec::with_capacity(items.len());
        for (position, item) in items.iter().enumerate() {
            objects.push(object_from_value(item, position)?);
        }
        let data = Self { model, objects };
        data.validate()?;
        Ok(data)
    }

    /// The data as JSON text (pretty, as the default options of the JSON format write it).
    ///
    /// # Errors
    ///
    /// [`SceneDataError::Write`] if a value cannot be written, for example a float that has no JSON form.
    pub fn to_json_string(&self) -> Result<String, SceneDataError> {
        json::to_string(&self.to_value(), &JsonOptions::default()).map_err(SceneDataError::Write)
    }

    /// Reads data from JSON text. JSON has one kind of number, so a float comes back wider than it was written
    /// (`F64`) and is narrowed again when [`apply`] binds it to its type; compare scenes, not raw values.
    ///
    /// # Errors
    ///
    /// [`SceneDataError::Read`] if the text is not valid JSON (or exceeds the default limits), and the errors
    /// of [`from_value`](Self::from_value).
    pub fn from_json_str(text: &str) -> Result<Self, SceneDataError> {
        let value = json::from_str(text, &JsonOptions::default()).map_err(SceneDataError::Read)?;
        Self::from_value(&value)
    }
}

fn invalid(path: &str, expected: &'static str) -> SceneDataError {
    SceneDataError::InvalidStructure {
        path: path.to_owned(),
        expected,
    }
}

fn join(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_owned()
    } else {
        format!("{base}.{name}")
    }
}

fn field<'a>(
    value: &'a Value,
    name: &str,
    base: &str,
    expected: &'static str,
) -> Result<&'a Value, SceneDataError> {
    if value.as_struct().is_none() {
        return Err(invalid(base, "a struct"));
    }
    value
        .get(name)
        .ok_or_else(|| invalid(&join(base, name), expected))
}

fn uuid_to_value(uuid: ObjectUuid) -> Value {
    Value::String(uuid.to_string())
}

fn uuid_from_text(text: &str) -> Result<ObjectUuid, SceneDataError> {
    ccore::__private::Uuid::parse_str(text)
        .map(ObjectUuid::from_uuid)
        .map_err(|_| SceneDataError::InvalidUuid {
            text: text.to_owned(),
        })
}

fn object_to_value(object: &ObjectData) -> Value {
    let components = object
        .components
        .iter()
        .map(|component| {
            Value::Struct(vec![
                (
                    "type".to_owned(),
                    Value::String(component.type_path.clone()),
                ),
                ("value".to_owned(), component.value.clone()),
            ])
        })
        .collect();
    Value::Struct(vec![
        ("uuid".to_owned(), uuid_to_value(object.uuid)),
        ("name".to_owned(), Value::String(object.name.clone())),
        ("enabled".to_owned(), Value::Bool(object.enabled)),
        (
            "parent".to_owned(),
            object.parent.map_or(Value::Null, uuid_to_value),
        ),
        ("components".to_owned(), Value::Seq(components)),
    ])
}

fn object_from_value(value: &Value, position: usize) -> Result<ObjectData, SceneDataError> {
    let base = format!("objects[{position}]");
    let uuid_text = field(value, "uuid", &base, "a `uuid` text")?
        .as_str()
        .ok_or_else(|| invalid(&join(&base, "uuid"), "text"))?;
    let name = field(value, "name", &base, "a `name` text")?
        .as_str()
        .ok_or_else(|| invalid(&join(&base, "name"), "text"))?;
    let enabled = field(value, "enabled", &base, "an `enabled` flag")?
        .as_bool()
        .ok_or_else(|| invalid(&join(&base, "enabled"), "true or false"))?;
    let parent = match field(value, "parent", &base, "a `parent` uuid or null")? {
        Value::Null => None,
        other => Some(uuid_from_text(other.as_str().ok_or_else(|| {
            invalid(&join(&base, "parent"), "a uuid text or null")
        })?)?),
    };
    let items = field(value, "components", &base, "a `components` list")?
        .as_seq()
        .ok_or_else(|| invalid(&join(&base, "components"), "a list"))?;
    let mut components = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let component_base = format!("{base}.components[{index}]");
        let type_path = field(item, "type", &component_base, "a `type` text")?
            .as_str()
            .ok_or_else(|| invalid(&join(&component_base, "type"), "text"))?;
        let value = field(item, "value", &component_base, "a `value`")?;
        components.push(ComponentData {
            type_path: type_path.to_owned(),
            value: value.clone(),
        });
    }
    Ok(ObjectData {
        uuid: uuid_from_text(uuid_text)?,
        name: name.to_owned(),
        enabled,
        parent,
        components,
    })
}

/// Reads the whole content of a scene into neutral form.
///
/// Objects come parents first (a walk down from each root, in order), and the components of an object are
/// sorted by type path, so the same scene always gives the same data. A component whose type is marked
/// `transient` in its reflection metadata is not written.
///
/// # Errors
///
/// [`SceneDataError::UnregisteredComponent`] if a component's type is not in `registry`,
/// [`SceneDataError::ComponentWrite`] if a component cannot be written, [`SceneDataError::Scene`] if the scene
/// contradicts itself.
pub fn capture(scene: &dyn Scene, registry: &TypeRegistry) -> Result<SceneData, SceneDataError> {
    let mut objects = Vec::with_capacity(scene.object_count());
    // Depth-first, children in order; the stack holds ids still to visit, so a deep hierarchy cannot overflow
    // the call stack.
    let mut stack: Vec<ObjectId> = scene.roots();
    stack.reverse();
    while let Some(id) = stack.pop() {
        let mut components = Vec::new();
        for key in scene.component_types(id)? {
            let registration =
                registry
                    .get_by_key(&key)
                    .ok_or_else(|| SceneDataError::UnregisteredComponent {
                        type_path: key.path().to_owned(),
                    })?;
            if registration.info().metadata().is_transient() {
                continue;
            }
            let value =
                serialization::to_value(registry, scene.component(id, key)?).map_err(|source| {
                    SceneDataError::ComponentWrite {
                        type_path: key.path().to_owned(),
                        source,
                    }
                })?;
            components.push(ComponentData {
                type_path: registration.path().to_owned(),
                value,
            });
        }
        if !scene.keeps_component_order() {
            components.sort_by(|a, b| a.type_path.cmp(&b.type_path));
        }
        let parent = match scene.parent(id)? {
            Some(parent) => Some(scene.uuid(parent)?),
            None => None,
        };
        objects.push(ObjectData {
            uuid: scene.uuid(id)?,
            name: scene.name(id)?.to_owned(),
            enabled: scene.is_enabled(id)?,
            parent,
            components,
        });
        let mut children = scene.children(id)?;
        children.reverse();
        stack.extend(children);
    }
    Ok(SceneData {
        model: scene.model(),
        objects,
    })
}

/// Builds the objects of `data` in `scene`, with the persistent ids, names, flags, hierarchy and components
/// the data holds. Returns the new objects in the order of the data.
///
/// The data is [validated](SceneData::validate) first. If the scene is not empty the objects are added to
/// what is there (so a uuid that is taken is an error). The order of roots and children follows the data;
/// when a child comes before its parent in the data it is attached after the siblings that do not, which
/// never happens for data written by [`capture`].
///
/// If anything fails, every object this call made is destroyed again before the error is returned (the scene
/// announces those creations and destructions on its event bus, if it has one).
///
/// # Errors
///
/// The errors of [`SceneData::validate`], [`SceneDataError::UnregisteredComponent`],
/// [`SceneDataError::ComponentRead`], and [`SceneDataError::Scene`] for what the scene refuses (a taken uuid,
/// a component type it does not know).
pub fn apply(
    scene: &mut dyn Scene,
    data: &SceneData,
    registry: &TypeRegistry,
) -> Result<Vec<ObjectId>, SceneDataError> {
    data.validate()?;
    let mut created: Vec<ObjectId> = Vec::with_capacity(data.objects.len());
    match build(scene, data, registry, &mut created) {
        Ok(()) => Ok(created),
        Err(error) => {
            for &object in created.iter().rev() {
                // A parent that was destroyed earlier took its children with it; that is fine.
                let _ = scene.destroy_object(object);
            }
            Err(error)
        }
    }
}

fn build(
    scene: &mut dyn Scene,
    data: &SceneData,
    registry: &TypeRegistry,
    created: &mut Vec<ObjectId>,
) -> Result<(), SceneDataError> {
    let mut ids: HashMap<ObjectUuid, ObjectId> = HashMap::with_capacity(data.objects.len());
    let mut later: Vec<(ObjectId, ObjectUuid)> = Vec::new();
    for item in &data.objects {
        let mut desc = ObjectDesc::new(item.name.clone()).with_uuid(item.uuid);
        desc.enabled = item.enabled;
        if let Some(parent_id) = item.parent.and_then(|parent| ids.get(&parent).copied()) {
            desc.parent = Some(parent_id);
        }
        let id = scene.create_object(desc)?;
        created.push(id);
        ids.insert(item.uuid, id);
        if let Some(parent) = item.parent
            && !ids.contains_key(&parent)
        {
            later.push((id, parent));
        }
        for component in &item.components {
            let registration = registry.get_by_path(&component.type_path).ok_or_else(|| {
                SceneDataError::UnregisteredComponent {
                    type_path: component.type_path.clone(),
                }
            })?;
            let value =
                serialization::from_value_dyn(registry, registration.path(), &component.value)
                    .map_err(|source| SceneDataError::ComponentRead {
                        type_path: component.type_path.clone(),
                        source,
                    })?;
            scene.add_component(id, value)?;
        }
    }
    for (id, parent) in later {
        scene.set_parent(id, Some(ids[&parent]))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(name: &str, parent: Option<ObjectUuid>) -> ObjectData {
        ObjectData {
            uuid: ObjectUuid::new(),
            name: name.into(),
            enabled: true,
            parent,
            components: Vec::new(),
        }
    }

    fn data(objects: Vec<ObjectData>) -> SceneData {
        SceneData {
            model: ObjectModel::Oop,
            objects,
        }
    }

    #[test]
    fn empty_data_is_valid_and_round_trips() {
        let empty = data(Vec::new());
        empty.validate().unwrap();
        assert_eq!(SceneData::from_value(&empty.to_value()).unwrap(), empty);
        assert_eq!(
            SceneData::from_json_str(&empty.to_json_string().unwrap()).unwrap(),
            empty
        );
    }

    #[test]
    fn validate_finds_each_kind_of_problem() {
        let root = object("root", None);
        let mut nil = object("nil", None);
        nil.uuid = ObjectUuid::nil();
        assert!(matches!(
            data(vec![nil]).validate(),
            Err(SceneDataError::NilUuid)
        ));

        let mut copy = root.clone();
        copy.name = "copy".into();
        assert!(matches!(
            data(vec![root.clone(), copy]).validate(),
            Err(SceneDataError::DuplicateUuid { uuid }) if uuid == root.uuid
        ));

        let orphan = object("orphan", Some(ObjectUuid::new()));
        assert!(matches!(
            data(vec![orphan]).validate(),
            Err(SceneDataError::UnknownParent { .. })
        ));

        let mut twice = root.clone();
        let component = ComponentData {
            type_path: "a::B".into(),
            value: Value::Null,
        };
        twice.components = vec![component.clone(), component];
        assert!(matches!(
            data(vec![twice]).validate(),
            Err(SceneDataError::DuplicateComponent { .. })
        ));

        let mut a = object("a", None);
        let mut b = object("b", Some(a.uuid));
        a.parent = Some(b.uuid);
        assert!(matches!(
            data(vec![a.clone(), b.clone()]).validate(),
            Err(SceneDataError::ParentCycle { .. })
        ));
        b.parent = Some(b.uuid);
        assert!(matches!(
            data(vec![b]).validate(),
            Err(SceneDataError::ParentCycle { .. })
        ));
    }

    #[test]
    fn a_long_chain_of_parents_validates_quickly() {
        let mut objects = vec![object("0", None)];
        let depth = if cfg!(miri) { 500 } else { 50_000 };
        for level in 1..depth {
            let parent = objects[level - 1].uuid;
            objects.push(object("n", Some(parent)));
        }
        data(objects).validate().unwrap();
    }

    fn valid_value() -> Value {
        data(vec![object("only", None)]).to_value()
    }

    fn replace(value: &Value, name: &str, new: Value) -> Value {
        let Value::Struct(fields) = value else {
            panic!("not a struct");
        };
        Value::Struct(
            fields
                .iter()
                .map(|(key, old)| {
                    (
                        key.clone(),
                        if key == name {
                            new.clone()
                        } else {
                            old.clone()
                        },
                    )
                })
                .collect(),
        )
    }

    #[test]
    fn documents_of_another_format_or_a_newer_version_are_refused() {
        let value = valid_value();
        assert!(matches!(
            SceneData::from_value(&replace(&value, "format", Value::String("other".into()))),
            Err(SceneDataError::WrongFormat { found }) if found == "other"
        ));
        assert!(matches!(
            SceneData::from_value(&replace(&value, "version", Value::UInt(99))),
            Err(SceneDataError::UnsupportedVersion { found: 99, .. })
        ));
        assert!(matches!(
            SceneData::from_value(&replace(&value, "model", Value::String("unity".into()))),
            Err(SceneDataError::Model(_))
        ));
    }

    #[test]
    fn wrong_shapes_are_reported_with_their_path() {
        let value = valid_value();
        for (broken, path) in [
            (Value::Bool(true), ""),
            (replace(&value, "objects", Value::Null), "objects"),
            (
                replace(&value, "objects", Value::Seq(vec![Value::Null])),
                "objects[0]",
            ),
            (
                replace(&value, "version", Value::String("1".into())),
                "version",
            ),
        ] {
            match SceneData::from_value(&broken) {
                Err(SceneDataError::InvalidStructure { path: found, .. }) => {
                    assert_eq!(found, path);
                }
                other => panic!("expected InvalidStructure at `{path}`, got {other:?}"),
            }
        }
        let missing = Value::Struct(Vec::new());
        assert!(matches!(
            SceneData::from_value(&missing),
            Err(SceneDataError::InvalidStructure { .. })
        ));
    }

    #[test]
    fn a_bad_uuid_text_is_refused() {
        let mut value = valid_value();
        let Value::Struct(fields) = &mut value else {
            unreachable!()
        };
        let objects = fields.iter_mut().find(|(key, _)| key == "objects").unwrap();
        let Value::Seq(items) = &mut objects.1 else {
            unreachable!()
        };
        items[0] = replace(&items[0], "uuid", Value::String("not-a-uuid".into()));
        assert!(matches!(
            SceneData::from_value(&value),
            Err(SceneDataError::InvalidUuid { text }) if text == "not-a-uuid"
        ));
    }

    #[test]
    fn invalid_json_is_a_read_error() {
        assert!(matches!(
            SceneData::from_json_str("{ not json"),
            Err(SceneDataError::Read(_))
        ));
    }
}
