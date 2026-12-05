//! `ReflectEncode`: how an opaque value is written.

use std::fmt;
use std::sync::Arc;

use reflection::{Reflect, ReflectError, Typed};

use crate::error::{SerializeError, SerializeResult};
use crate::value::Value;

type EncodeFn = dyn Fn(&dyn Reflect) -> SerializeResult<Value> + Send + Sync;

/// Type data that tells the writer how to turn an opaque value into a [`Value`].
///
/// Reflection does not look inside opaque types (`u32`, `String`, an id with private fields, ...), so the
/// writer needs a function for each. The writer knows the standard ones itself (see [`crate::to_value`]);
/// `ReflectEncode` is how you teach it your own, or override one. Store it in the registry next to the type:
///
/// ```
/// use reflection::TypeRegistry;
/// use serialization::{ReflectEncode, Value};
///
/// let mut registry = TypeRegistry::new();
/// // Write every `u8` as a string, whatever the built-in encoding does.
/// let data = ReflectEncode::new::<u8>(|v| Ok(Value::from(v.to_string())));
/// registry.add_type_data::<u8, ReflectEncode>(data).unwrap();
/// assert!(registry.data::<u8, ReflectEncode>().is_some());
/// ```
///
/// The registry is consulted first, so a registered `ReflectEncode` wins over the built-in encoding.
#[derive(Clone)]
pub struct ReflectEncode {
    type_path: &'static str,
    encode: Arc<EncodeFn>,
}

impl ReflectEncode {
    /// Encodes values of type `T` with `encode`.
    pub fn new<T: Typed>(
        encode: impl Fn(&T) -> SerializeResult<Value> + Send + Sync + 'static,
    ) -> Self {
        Self {
            type_path: T::static_type_info().path(),
            encode: Arc::new(move |value: &dyn Reflect| match value.downcast_ref::<T>() {
                Some(inner) => encode(inner),
                None => Err(SerializeError::Reflect(ReflectError::TypeMismatch {
                    expected: T::static_type_info().path(),
                    actual: value.type_info().path(),
                })),
            }),
        }
    }

    /// Writes values of type `T` as the text of their `Display`.
    pub fn display<T: Typed + fmt::Display>() -> Self {
        Self::new::<T>(|value| Ok(Value::String(value.to_string())))
    }

    /// Refuses to write values of type `T`: they only mean something while the program runs. The error is
    /// [`SerializeError::NotPersistable`].
    pub fn not_persistable<T: Typed>() -> Self {
        Self::new::<T>(|_| {
            Err(SerializeError::NotPersistable {
                type_path: T::static_type_info().path().to_owned(),
            })
        })
    }

    /// The path of the type this encodes.
    pub fn type_path(&self) -> &'static str {
        self.type_path
    }

    /// Writes `value`.
    ///
    /// # Errors
    ///
    /// A [`SerializeError::Reflect`] if `value` is not of the type this was made for, or the error of the
    /// encoding function.
    pub fn encode(&self, value: &dyn Reflect) -> SerializeResult<Value> {
        (self.encode)(value)
    }
}

impl fmt::Debug for ReflectEncode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReflectEncode")
            .field("type_path", &self.type_path)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_values_of_its_type() {
        let encode = ReflectEncode::new::<u32>(|v| Ok(Value::from(*v + 1)));
        assert_eq!(encode.type_path(), "u32");
        assert_eq!(encode.encode(&41_u32).unwrap(), Value::UInt(42));
    }

    #[test]
    fn refuses_values_of_another_type() {
        let encode = ReflectEncode::new::<u32>(|v| Ok(Value::from(*v)));
        let err = encode.encode(&1_u8).unwrap_err();
        assert!(matches!(
            err,
            SerializeError::Reflect(ReflectError::TypeMismatch { .. })
        ));
    }

    #[test]
    fn display_writes_text() {
        let encode = ReflectEncode::display::<u16>();
        assert_eq!(encode.encode(&7_u16).unwrap(), Value::String("7".into()));
    }

    #[test]
    fn not_persistable_refuses() {
        let encode = ReflectEncode::not_persistable::<u8>();
        let err = encode.encode(&1_u8).unwrap_err();
        assert_eq!(
            err,
            SerializeError::NotPersistable {
                type_path: "u8".to_string()
            }
        );
    }

    #[test]
    fn debug_names_the_type() {
        let text = format!("{:?}", ReflectEncode::display::<u8>());
        assert!(text.contains("ReflectEncode"));
        assert!(text.contains("u8"));
    }
}
