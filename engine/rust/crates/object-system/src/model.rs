//! The two object models of the engine.

use std::fmt;
use std::str::FromStr;

use reflection::Reflect;

/// How a project organises the things in its world.
///
/// A project picks one model when it is created and keeps it. The editor can open projects of either model,
/// which is why everything that has to work for both goes through the [`Scene`](crate::Scene) trait.
///
/// The text form ([`as_str`](Self::as_str), [`Display`](fmt::Display), [`FromStr`]) is what a project
/// manifest stores: `"ecs"` or `"oop"`.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Reflect)]
#[reflect(name = "object_system::ObjectModel")]
pub enum ObjectModel {
    /// Entities, components and systems: data in plain components, behaviour in systems that run over them.
    Ecs,
    /// Classic objects: an object owns components and behaviours that are called by the object's update.
    Oop,
}

impl ObjectModel {
    /// Every model, in a fixed order.
    pub const ALL: [Self; 2] = [Self::Ecs, Self::Oop];

    /// The lowercase text of the model, the form stored in files: `"ecs"` or `"oop"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ecs => "ecs",
            Self::Oop => "oop",
        }
    }
}

impl fmt::Display for ObjectModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The text is not the name of an [`ObjectModel`].
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("unknown object model `{text}` (expected `ecs` or `oop`)")]
pub struct UnknownObjectModel {
    /// The text that was not understood, as it was given.
    pub text: String,
}

impl FromStr for ObjectModel {
    type Err = UnknownObjectModel;

    /// Reads `"ecs"` or `"oop"`, without regard to case. Nothing else is accepted, not even spaces around it.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|model| model.as_str().eq_ignore_ascii_case(text))
            .ok_or_else(|| UnknownObjectModel {
                text: text.to_owned(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trips() {
        for model in ObjectModel::ALL {
            assert_eq!(model.as_str().parse::<ObjectModel>(), Ok(model));
            assert_eq!(model.to_string(), model.as_str());
        }
    }

    #[test]
    fn parsing_ignores_case_but_not_spaces() {
        assert_eq!("ECS".parse::<ObjectModel>(), Ok(ObjectModel::Ecs));
        assert_eq!("Oop".parse::<ObjectModel>(), Ok(ObjectModel::Oop));
        assert!(" ecs".parse::<ObjectModel>().is_err());
        assert!("".parse::<ObjectModel>().is_err());
    }

    #[test]
    fn unknown_text_is_reported_as_given() {
        let error = "Unity".parse::<ObjectModel>().unwrap_err();
        assert_eq!(error.text, "Unity");
        assert!(error.to_string().contains("`Unity`"));
    }
}
