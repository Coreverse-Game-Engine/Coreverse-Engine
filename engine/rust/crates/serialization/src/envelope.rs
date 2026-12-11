//! The type-tagged envelope: a value together with the path of its type.
//!
//! A saved file usually knows what it holds (a scene file holds a scene). Where it does not (a list of
//! components of different types, a file that can hold any asset), each value is wrapped in an envelope, a
//! struct with two fields: `$type`, the path of the type, and `$value`, the data. The reader (S3) looks the
//! path up in the registry (a path, an alias or an old name) and reads the data as that type.

use crate::value::Value;

/// The name of the field that holds the path of the type.
pub const TYPE_FIELD: &str = "$type";

/// The name of the field that holds the data.
pub const VALUE_FIELD: &str = "$value";

/// Wraps `value` in an envelope for the type `type_path`.
pub fn tag(type_path: &str, value: Value) -> Value {
    Value::Struct(vec![
        (TYPE_FIELD.to_owned(), Value::String(type_path.to_owned())),
        (VALUE_FIELD.to_owned(), value),
    ])
}

/// The type path and the data of an envelope, or `None` if `value` is not an envelope: a struct of exactly
/// the fields `$type` (a string) and `$value`, in that order.
pub fn untag(value: &Value) -> Option<(&str, &Value)> {
    match value.as_struct()? {
        [(type_name, Value::String(path)), (value_name, data)]
            if type_name.as_str() == TYPE_FIELD && value_name.as_str() == VALUE_FIELD =>
        {
            Some((path.as_str(), data))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_and_untag_round_trip() {
        let envelope = tag("game::Player", Value::from(5_u8));
        assert_eq!(envelope.get(TYPE_FIELD), Some(&Value::from("game::Player")));
        let (path, data) = untag(&envelope).expect("an envelope");
        assert_eq!(path, "game::Player");
        assert_eq!(data, &Value::UInt(5));
    }

    #[test]
    fn other_values_are_not_envelopes() {
        assert!(untag(&Value::Null).is_none());
        assert!(untag(&Value::Struct(Vec::new())).is_none());
        let swapped = Value::Struct(vec![
            (VALUE_FIELD.to_owned(), Value::Null),
            (TYPE_FIELD.to_owned(), Value::from("x")),
        ]);
        assert!(untag(&swapped).is_none());
        let not_text = Value::Struct(vec![
            (TYPE_FIELD.to_owned(), Value::Null),
            (VALUE_FIELD.to_owned(), Value::Null),
        ]);
        assert!(untag(&not_text).is_none());
        let extra = Value::Struct(vec![
            (TYPE_FIELD.to_owned(), Value::from("x")),
            (VALUE_FIELD.to_owned(), Value::Null),
            ("more".to_owned(), Value::Null),
        ]);
        assert!(untag(&extra).is_none());
    }
}
