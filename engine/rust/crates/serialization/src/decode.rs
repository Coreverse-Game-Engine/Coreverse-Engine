//! `ReflectDecode`: how an opaque value is read.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use reflection::{Reflect, Typed};

use crate::error::{DeserializeError, DeserializeResult};
use crate::value::Value;

type DecodeFn = dyn Fn(&Value) -> DeserializeResult<Box<dyn Reflect>> + Send + Sync;

/// Type data that tells the reader how to build an opaque value from a [`Value`]. It is the counterpart of
/// [`ReflectEncode`](crate::ReflectEncode).
///
/// Reflection does not look inside opaque types (`u32`, `String`, an id with private fields, ...), so the
/// reader needs a function for each. The reader knows the standard ones itself (see [`crate::from_value`]);
/// `ReflectDecode` is how you teach it your own, or override one. The registry is consulted first.
///
/// ```
/// use reflection::TypeRegistry;
/// use serialization::{DeserializeError, ReflectDecode};
///
/// let mut registry = TypeRegistry::new();
/// // Read every `u8` from a string like "0x07".
/// let data = ReflectDecode::new::<u8>(|value| {
///     let text = value
///         .as_str()
///         .ok_or_else(|| DeserializeError::wrong_kind("string", value.kind()))?;
///     u8::from_str_radix(text.trim_start_matches("0x"), 16)
///         .map_err(|err| DeserializeError::other(err.to_string()))
/// });
/// registry.add_type_data::<u8, ReflectDecode>(data).unwrap();
/// assert!(registry.data::<u8, ReflectDecode>().is_some());
/// ```
#[derive(Clone)]
pub struct ReflectDecode {
    type_path: &'static str,
    decode: Arc<DecodeFn>,
}

impl ReflectDecode {
    /// Decodes values of type `T` with `decode`.
    pub fn new<T: Typed>(
        decode: impl Fn(&Value) -> DeserializeResult<T> + Send + Sync + 'static,
    ) -> Self {
        Self {
            type_path: T::static_type_info().path(),
            decode: Arc::new(move |value: &Value| {
                decode(value).map(|built| Box::new(built) as Box<dyn Reflect>)
            }),
        }
    }

    /// Reads values of type `T` from a string with `T::from_str`.
    pub fn from_text<T: Typed + FromStr>() -> Self
    where
        T::Err: fmt::Display,
    {
        Self::new::<T>(|value| {
            let text = value
                .as_str()
                .ok_or_else(|| DeserializeError::wrong_kind("string", value.kind()))?;
            text.parse::<T>()
                .map_err(|err| DeserializeError::other(format!("invalid value `{text}`: {err}")))
        })
    }

    /// The path of the type this decodes.
    pub fn type_path(&self) -> &'static str {
        self.type_path
    }

    /// Reads a value of the type from `value`.
    ///
    /// # Errors
    ///
    /// The error of the decoding function.
    pub fn decode(&self, value: &Value) -> DeserializeResult<Box<dyn Reflect>> {
        (self.decode)(value)
    }
}

impl fmt::Debug for ReflectDecode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReflectDecode")
            .field("type_path", &self.type_path)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_values_of_its_type() {
        let decode = ReflectDecode::new::<u32>(|value| {
            value
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .map(|n| n + 1)
                .ok_or_else(|| DeserializeError::other("not a u32"))
        });
        assert_eq!(decode.type_path(), "u32");
        let built = decode.decode(&Value::UInt(41)).unwrap();
        assert_eq!(built.downcast_ref::<u32>(), Some(&42));
        assert!(decode.decode(&Value::Null).is_err());
    }

    #[test]
    fn from_text_parses_text() {
        let decode = ReflectDecode::from_text::<u16>();
        let built = decode.decode(&Value::from("7")).unwrap();
        assert_eq!(built.downcast_ref::<u16>(), Some(&7));
        let err = decode.decode(&Value::from("seven")).err().unwrap();
        assert!(err.to_string().contains("seven"));
        let err = decode.decode(&Value::Int(7)).err().unwrap();
        assert!(matches!(err, DeserializeError::WrongValueKind { .. }));
    }

    #[test]
    fn debug_names_the_type() {
        let text = format!("{:?}", ReflectDecode::from_text::<u8>());
        assert!(text.contains("ReflectDecode"));
        assert!(text.contains("u8"));
    }
}
