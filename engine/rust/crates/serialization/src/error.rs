//! The error types of the serialization crate.

use std::error::Error;
use std::fmt;

use ccore::CoreError;
use reflection::ReflectError;

use crate::value::ValueKind;

/// Which of the [`Limits`](crate::Limits) was exceeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LimitKind {
    /// [`Limits::max_depth`](crate::Limits::max_depth).
    Depth,
    /// [`Limits::max_collection_len`](crate::Limits::max_collection_len).
    CollectionLen,
    /// [`Limits::max_blob_len`](crate::Limits::max_blob_len).
    BlobLen,
    /// [`Limits::max_total_nodes`](crate::Limits::max_total_nodes).
    TotalNodes,
}

impl LimitKind {
    /// What the limit limits, as it appears in error messages.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Depth => "nesting depth",
            Self::CollectionLen => "collection length",
            Self::BlobLen => "string or byte length",
            Self::TotalNodes => "number of values",
        }
    }
}

impl fmt::Display for LimitKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Data went over one of the [`Limits`](crate::Limits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitError {
    /// Which limit.
    pub kind: LimitKind,
    /// The limit.
    pub max: usize,
    /// What the data has (for a depth, the depth at which the check failed).
    pub actual: usize,
}

impl LimitError {
    /// A limit error.
    pub const fn new(kind: LimitKind, max: usize, actual: usize) -> Self {
        Self { kind, max, actual }
    }
}

impl fmt::Display for LimitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} of {} exceeds the limit of {}",
            self.kind, self.actual, self.max
        )
    }
}

impl Error for LimitError {}

/// Why a value could not be written.
///
/// The enum is `#[non_exhaustive]`: later milestones add variants (formats, I/O).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SerializeError {
    /// A reflective operation failed.
    Reflect(ReflectError),
    /// The type of a value is not in the registry, so its description and codec are unknown.
    UnregisteredType {
        /// The path of the type.
        type_path: String,
    },
    /// The value cannot be saved because it only has meaning while the program runs: a runtime id,
    /// a `Handle`.
    NotPersistable {
        /// The path of the type.
        type_path: String,
    },
    /// The value or the format cannot express this.
    Unsupported {
        /// What could not be expressed.
        what: String,
    },
    /// The data went over a limit.
    Limit(LimitError),
    /// The error happened at a place in the data.
    At {
        /// Where, in the text form of a reflection path (`player.stats[2]`).
        path: String,
        /// What went wrong there.
        source: Box<SerializeError>,
    },
    /// Anything else.
    Other(String),
}

/// The result of writing.
pub type SerializeResult<T> = Result<T, SerializeError>;

impl SerializeError {
    /// An [`Unsupported`](SerializeError::Unsupported) error.
    pub fn unsupported(what: impl Into<String>) -> Self {
        Self::Unsupported { what: what.into() }
    }

    /// An [`Other`](SerializeError::Other) error.
    pub fn other(message: impl Into<String>) -> Self {
        Self::Other(message.into())
    }

    /// Says where in the data the error happened. Wrap an error once, with the complete path, not at every
    /// level of the walk.
    #[must_use]
    pub fn at(self, path: impl Into<String>) -> Self {
        Self::At {
            path: path.into(),
            source: Box::new(self),
        }
    }

    /// The path of the outermost [`At`](SerializeError::At), if there is one.
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::At { path, .. } => Some(path),
            _ => None,
        }
    }

    /// The error without its [`At`](SerializeError::At) wrappers.
    pub fn without_path(&self) -> &SerializeError {
        let mut current = self;
        while let Self::At { source, .. } = current {
            current = &**source;
        }
        current
    }
}

impl fmt::Display for SerializeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reflect(err) => write!(f, "reflection error: {err}"),
            Self::UnregisteredType { type_path } => {
                write!(f, "type `{type_path}` is not registered")
            }
            Self::NotPersistable { type_path } => {
                write!(f, "a value of type `{type_path}` cannot be saved")
            }
            Self::Unsupported { what } => write!(f, "cannot be serialized: {what}"),
            Self::Limit(err) => write!(f, "{err}"),
            Self::At { path, source } => write!(f, "{path}: {source}"),
            Self::Other(message) => write!(f, "{message}"),
        }
    }
}

impl Error for SerializeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Reflect(err) => Some(err),
            Self::Limit(err) => Some(err),
            Self::At { source, .. } => Some(&**source),
            _ => None,
        }
    }
}

impl From<ReflectError> for SerializeError {
    fn from(err: ReflectError) -> Self {
        Self::Reflect(err)
    }
}

impl From<LimitError> for SerializeError {
    fn from(err: LimitError) -> Self {
        Self::Limit(err)
    }
}

impl From<SerializeError> for CoreError {
    fn from(err: SerializeError) -> Self {
        match err.without_path() {
            SerializeError::Unsupported { .. } | SerializeError::NotPersistable { .. } => {
                CoreError::Unsupported(err.to_string())
            }
            SerializeError::Other(_) => CoreError::Other(err.to_string()),
            _ => CoreError::InvalidArgument(err.to_string()),
        }
    }
}

/// Why data could not be read into a value.
///
/// The enum is `#[non_exhaustive]`: later milestones add variants (formats, migrations, I/O).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeserializeError {
    /// A reflective operation failed.
    Reflect(ReflectError),
    /// The data holds another kind of value than the type needs.
    WrongValueKind {
        /// What the type needs (`"string"`, `"sequence"`, a type path).
        expected: &'static str,
        /// What the data holds.
        found: ValueKind,
    },
    /// A field the type needs is not in the data and has no default.
    MissingField {
        /// The name of the field.
        field: String,
    },
    /// The data has a field the type does not know (an error only in strict mode).
    UnknownField {
        /// The name of the field.
        field: String,
    },
    /// The data names a variant the enum does not have.
    UnknownVariant {
        /// The name of the variant.
        variant: String,
    },
    /// The data names a type that is not in the registry.
    UnknownType {
        /// The path or alias of the type.
        type_path: String,
    },
    /// A number does not fit the type that is read.
    OutOfRange {
        /// The number, as text.
        value: String,
        /// The type it was meant for (`"u8"`).
        target: &'static str,
    },
    /// A sequence has another length than the type needs (a tuple, an array).
    LengthMismatch {
        /// The length the type needs.
        expected: usize,
        /// The length of the data.
        found: usize,
    },
    /// The data went over a limit.
    Limit(LimitError),
    /// The error happened at a place in the data.
    At {
        /// Where, in the text form of a reflection path (`player.stats[2]`).
        path: String,
        /// What went wrong there.
        source: Box<DeserializeError>,
    },
    /// Anything else.
    Other(String),
}

/// The result of reading.
pub type DeserializeResult<T> = Result<T, DeserializeError>;

impl DeserializeError {
    /// A [`WrongValueKind`](DeserializeError::WrongValueKind) error.
    pub const fn wrong_kind(expected: &'static str, found: ValueKind) -> Self {
        Self::WrongValueKind { expected, found }
    }

    /// A [`MissingField`](DeserializeError::MissingField) error.
    pub fn missing_field(field: impl Into<String>) -> Self {
        Self::MissingField {
            field: field.into(),
        }
    }

    /// An [`Other`](DeserializeError::Other) error.
    pub fn other(message: impl Into<String>) -> Self {
        Self::Other(message.into())
    }

    /// Says where in the data the error happened. Wrap an error once, with the complete path, not at every
    /// level of the walk.
    #[must_use]
    pub fn at(self, path: impl Into<String>) -> Self {
        Self::At {
            path: path.into(),
            source: Box::new(self),
        }
    }

    /// The path of the outermost [`At`](DeserializeError::At), if there is one.
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::At { path, .. } => Some(path),
            _ => None,
        }
    }

    /// The error without its [`At`](DeserializeError::At) wrappers.
    pub fn without_path(&self) -> &DeserializeError {
        let mut current = self;
        while let Self::At { source, .. } = current {
            current = &**source;
        }
        current
    }
}

impl fmt::Display for DeserializeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reflect(err) => write!(f, "reflection error: {err}"),
            Self::WrongValueKind { expected, found } => {
                write!(f, "expected {expected}, found {found}")
            }
            Self::MissingField { field } => write!(f, "missing field `{field}`"),
            Self::UnknownField { field } => write!(f, "unknown field `{field}`"),
            Self::UnknownVariant { variant } => write!(f, "unknown variant `{variant}`"),
            Self::UnknownType { type_path } => write!(f, "unknown type `{type_path}`"),
            Self::OutOfRange { value, target } => {
                write!(f, "{value} does not fit {target}")
            }
            Self::LengthMismatch { expected, found } => {
                write!(f, "expected {expected} items, found {found}")
            }
            Self::Limit(err) => write!(f, "{err}"),
            Self::At { path, source } => write!(f, "{path}: {source}"),
            Self::Other(message) => write!(f, "{message}"),
        }
    }
}

impl Error for DeserializeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Reflect(err) => Some(err),
            Self::Limit(err) => Some(err),
            Self::At { source, .. } => Some(&**source),
            _ => None,
        }
    }
}

impl From<ReflectError> for DeserializeError {
    fn from(err: ReflectError) -> Self {
        Self::Reflect(err)
    }
}

impl From<LimitError> for DeserializeError {
    fn from(err: LimitError) -> Self {
        Self::Limit(err)
    }
}

impl From<DeserializeError> for CoreError {
    fn from(err: DeserializeError) -> Self {
        match err.without_path() {
            DeserializeError::Other(_) => CoreError::Other(err.to_string()),
            _ => CoreError::InvalidArgument(err.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reflect_error() -> ReflectError {
        ReflectError::UnknownType {
            name: "game::Missing".to_string(),
        }
    }

    #[test]
    fn limit_errors_say_what_and_how_much() {
        let err = LimitError::new(LimitKind::Depth, 128, 129);
        assert_eq!(
            err.to_string(),
            "nesting depth of 129 exceeds the limit of 128"
        );
        assert_eq!(LimitKind::BlobLen.to_string(), "string or byte length");
        assert_eq!(LimitKind::CollectionLen.name(), "collection length");
        assert_eq!(LimitKind::TotalNodes.name(), "number of values");
    }

    #[test]
    fn serialize_errors_have_readable_messages() {
        let unregistered = SerializeError::UnregisteredType {
            type_path: "game::Player".to_string(),
        };
        assert_eq!(
            unregistered.to_string(),
            "type `game::Player` is not registered"
        );
        let runtime = SerializeError::NotPersistable {
            type_path: "GenerationId".to_string(),
        };
        assert!(runtime.to_string().contains("cannot be saved"));
        assert!(
            SerializeError::unsupported("NaN")
                .to_string()
                .contains("NaN")
        );
        assert_eq!(SerializeError::other("boom").to_string(), "boom");
        let wrapped = SerializeError::from(reflect_error());
        assert!(wrapped.to_string().starts_with("reflection error: "));
    }

    #[test]
    fn deserialize_errors_have_readable_messages() {
        let kind = DeserializeError::wrong_kind("string", ValueKind::Int);
        assert_eq!(kind.to_string(), "expected string, found signed integer");
        assert_eq!(
            DeserializeError::missing_field("hp").to_string(),
            "missing field `hp`"
        );
        let range = DeserializeError::OutOfRange {
            value: "300".to_string(),
            target: "u8",
        };
        assert_eq!(range.to_string(), "300 does not fit u8");
        let length = DeserializeError::LengthMismatch {
            expected: 3,
            found: 2,
        };
        assert_eq!(length.to_string(), "expected 3 items, found 2");
        assert_eq!(
            DeserializeError::UnknownVariant {
                variant: "Blue".to_string()
            }
            .to_string(),
            "unknown variant `Blue`"
        );
    }

    #[test]
    fn errors_carry_a_path() {
        let err = SerializeError::unsupported("NaN").at("player.stats[2]");
        assert_eq!(err.path(), Some("player.stats[2]"));
        assert_eq!(
            err.to_string(),
            "player.stats[2]: cannot be serialized: NaN"
        );
        assert_eq!(err.without_path(), &SerializeError::unsupported("NaN"));
        assert!(SerializeError::other("x").path().is_none());

        let err = DeserializeError::missing_field("hp").at("player");
        assert_eq!(err.path(), Some("player"));
        assert_eq!(err.to_string(), "player: missing field `hp`");
        assert_eq!(err.without_path(), &DeserializeError::missing_field("hp"));

        let twice = DeserializeError::missing_field("hp").at("b").at("a");
        assert_eq!(twice.path(), Some("a"));
        assert_eq!(twice.without_path(), &DeserializeError::missing_field("hp"));
    }

    #[test]
    fn the_source_chain_leads_to_the_cause() {
        let err = SerializeError::from(reflect_error()).at("x");
        let inner = err.source().expect("At has a source");
        assert!(inner.to_string().starts_with("reflection error: "));
        assert!(inner.source().is_some());
        assert!(SerializeError::other("x").source().is_none());

        let limit = DeserializeError::from(LimitError::new(LimitKind::Depth, 1, 2));
        assert!(limit.source().is_some());
        assert!(DeserializeError::missing_field("x").source().is_none());
    }

    #[test]
    fn conversions_from_the_parts() {
        let limit = LimitError::new(LimitKind::BlobLen, 1, 2);
        assert_eq!(SerializeError::from(limit), SerializeError::Limit(limit));
        assert_eq!(
            DeserializeError::from(limit),
            DeserializeError::Limit(limit)
        );
        assert_eq!(
            DeserializeError::from(reflect_error()),
            DeserializeError::Reflect(reflect_error())
        );
    }

    #[test]
    fn errors_convert_into_core_errors() {
        let unsupported: CoreError = SerializeError::unsupported("x").at("p").into();
        assert!(matches!(unsupported, CoreError::Unsupported(_)));
        let runtime: CoreError = SerializeError::NotPersistable {
            type_path: "Handle<Mesh>".to_string(),
        }
        .into();
        assert!(matches!(runtime, CoreError::Unsupported(_)));
        let other: CoreError = SerializeError::other("x").into();
        assert!(matches!(other, CoreError::Other(_)));
        let invalid: CoreError = SerializeError::from(reflect_error()).into();
        assert!(matches!(invalid, CoreError::InvalidArgument(_)));

        let missing: CoreError = DeserializeError::missing_field("hp").at("p").into();
        assert!(matches!(missing, CoreError::InvalidArgument(_)));
        let other: CoreError = DeserializeError::other("x").into();
        assert!(matches!(other, CoreError::Other(_)));
    }
}
