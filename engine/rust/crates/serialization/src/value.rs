//! The format-neutral data model: [`Value`].

use std::fmt;

/// Any data the engine saves, independent of the file format.
///
/// Writing (S2) turns a reflected value into a `Value`, reading (S3) builds a reflected value from one, and
/// the formats (S4 JSON, S5 binary) turn a `Value` into bytes and back. Migrations (S6) change old data in
/// this form before it is bound to a type.
///
/// How the kinds of reflection map onto it (decided in S1, used from S2 on):
///
/// * integers: [`Value::Int`] or [`Value::UInt`] (up to 64 bits), [`Value::Int128`] / [`Value::UInt128`];
///   floats: [`Value::F32`] / [`Value::F64`]; `bool`: [`Value::Bool`]; `()` and `None`: [`Value::Null`];
/// * `String` and `char`: [`Value::String`]; `Vec<u8>` and `[u8; N]`: [`Value::Bytes`];
/// * lists, arrays, sets, tuples and tuple structs: [`Value::Seq`]; maps: [`Value::Map`];
/// * structs: [`Value::Struct`]; enums: [`Value::Enum`].
///
/// Comparison with `==` is structural; a `NaN` float is not equal to itself, as usual.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Value {
    /// No value: `()`, `None`. This is also the default value.
    #[default]
    Null,
    /// A boolean.
    Bool(bool),
    /// A signed integer of up to 64 bits.
    Int(i64),
    /// An unsigned integer of up to 64 bits.
    UInt(u64),
    /// A signed 128-bit integer.
    Int128(i128),
    /// An unsigned 128-bit integer.
    UInt128(u128),
    /// A 32-bit float.
    F32(f32),
    /// A 64-bit float.
    F64(f64),
    /// Text.
    String(String),
    /// Raw bytes.
    Bytes(Vec<u8>),
    /// An ordered sequence.
    Seq(Vec<Value>),
    /// Key-value pairs in order; the keys may be any value.
    Map(Vec<(Value, Value)>),
    /// Named fields in declaration order.
    Struct(Vec<(String, Value)>),
    /// One variant of an enum.
    Enum(Box<EnumValue>),
}

/// An enum value: the name of the variant and what it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct EnumValue {
    /// The name of the variant.
    pub variant: String,
    /// What the variant holds.
    pub data: EnumData,
}

/// What a variant of an enum holds.
#[derive(Debug, Clone, PartialEq)]
pub enum EnumData {
    /// Nothing: `Color::Red`.
    Unit,
    /// Unnamed fields: `Shape::Circle(1.0)`.
    Tuple(Vec<Value>),
    /// Named fields in order: `Shape::Rect { w: 1.0, h: 2.0 }`.
    Struct(Vec<(String, Value)>),
}

impl EnumValue {
    /// A variant without data.
    pub fn unit(variant: impl Into<String>) -> Self {
        Self {
            variant: variant.into(),
            data: EnumData::Unit,
        }
    }

    /// A variant with unnamed fields.
    pub fn tuple(variant: impl Into<String>, items: Vec<Value>) -> Self {
        Self {
            variant: variant.into(),
            data: EnumData::Tuple(items),
        }
    }

    /// A variant with named fields.
    pub fn structure(variant: impl Into<String>, fields: Vec<(String, Value)>) -> Self {
        Self {
            variant: variant.into(),
            data: EnumData::Struct(fields),
        }
    }
}

/// The kind of a [`Value`], without its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ValueKind {
    /// [`Value::Null`].
    Null,
    /// [`Value::Bool`].
    Bool,
    /// [`Value::Int`].
    Int,
    /// [`Value::UInt`].
    UInt,
    /// [`Value::Int128`].
    Int128,
    /// [`Value::UInt128`].
    UInt128,
    /// [`Value::F32`].
    F32,
    /// [`Value::F64`].
    F64,
    /// [`Value::String`].
    String,
    /// [`Value::Bytes`].
    Bytes,
    /// [`Value::Seq`].
    Seq,
    /// [`Value::Map`].
    Map,
    /// [`Value::Struct`].
    Struct,
    /// [`Value::Enum`].
    Enum,
}

impl ValueKind {
    /// The name of the kind as it appears in error messages (`"integer"`, `"string"`, ...).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool => "bool",
            Self::Int => "signed integer",
            Self::UInt => "unsigned integer",
            Self::Int128 => "signed 128-bit integer",
            Self::UInt128 => "unsigned 128-bit integer",
            Self::F32 => "32-bit float",
            Self::F64 => "64-bit float",
            Self::String => "string",
            Self::Bytes => "bytes",
            Self::Seq => "sequence",
            Self::Map => "map",
            Self::Struct => "struct",
            Self::Enum => "enum",
        }
    }
}

impl fmt::Display for ValueKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl Value {
    /// The kind of the value.
    pub const fn kind(&self) -> ValueKind {
        match self {
            Self::Null => ValueKind::Null,
            Self::Bool(_) => ValueKind::Bool,
            Self::Int(_) => ValueKind::Int,
            Self::UInt(_) => ValueKind::UInt,
            Self::Int128(_) => ValueKind::Int128,
            Self::UInt128(_) => ValueKind::UInt128,
            Self::F32(_) => ValueKind::F32,
            Self::F64(_) => ValueKind::F64,
            Self::String(_) => ValueKind::String,
            Self::Bytes(_) => ValueKind::Bytes,
            Self::Seq(_) => ValueKind::Seq,
            Self::Map(_) => ValueKind::Map,
            Self::Struct(_) => ValueKind::Struct,
            Self::Enum(_) => ValueKind::Enum,
        }
    }

    /// Whether the value is [`Value::Null`].
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// The boolean, if this is a [`Value::Bool`].
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            _ => None,
        }
    }

    /// Any of the four integer kinds as an `i128`; `None` for other kinds and for a `UInt128` above
    /// `i128::MAX`.
    pub fn as_i128(&self) -> Option<i128> {
        match self {
            Self::Int(v) => Some(i128::from(*v)),
            Self::UInt(v) => Some(i128::from(*v)),
            Self::Int128(v) => Some(*v),
            Self::UInt128(v) => i128::try_from(*v).ok(),
            _ => None,
        }
    }

    /// An integer of any kind as an `i64`, if it fits.
    pub fn as_i64(&self) -> Option<i64> {
        self.as_i128().and_then(|v| i64::try_from(v).ok())
    }

    /// An integer of any kind as a `u64`, if it fits (negative numbers do not).
    pub fn as_u64(&self) -> Option<u64> {
        self.as_i128().and_then(|v| u64::try_from(v).ok())
    }

    /// An integer of any kind as a `u128`, if it fits (negative numbers do not).
    pub fn as_u128(&self) -> Option<u128> {
        match self {
            Self::UInt128(v) => Some(*v),
            other => other.as_i128().and_then(|v| u128::try_from(v).ok()),
        }
    }

    /// A float of either kind as an `f64` (an `F32` is widened exactly); integers are not converted.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::F32(v) => Some(f64::from(*v)),
            Self::F64(v) => Some(*v),
            _ => None,
        }
    }

    /// The text, if this is a [`Value::String`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(v) => Some(v),
            _ => None,
        }
    }

    /// The bytes, if this is a [`Value::Bytes`].
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(v) => Some(v),
            _ => None,
        }
    }

    /// The items, if this is a [`Value::Seq`].
    pub fn as_seq(&self) -> Option<&[Value]> {
        match self {
            Self::Seq(v) => Some(v),
            _ => None,
        }
    }

    /// The entries, if this is a [`Value::Map`].
    pub fn as_map(&self) -> Option<&[(Value, Value)]> {
        match self {
            Self::Map(v) => Some(v),
            _ => None,
        }
    }

    /// The fields, if this is a [`Value::Struct`].
    pub fn as_struct(&self) -> Option<&[(String, Value)]> {
        match self {
            Self::Struct(v) => Some(v),
            _ => None,
        }
    }

    /// The enum value, if this is a [`Value::Enum`].
    pub fn as_enum(&self) -> Option<&EnumValue> {
        match self {
            Self::Enum(v) => Some(v),
            _ => None,
        }
    }

    /// The field called `name`, if this is a [`Value::Struct`] that has one (the first, if the name
    /// occurs twice).
    pub fn get(&self, name: &str) -> Option<&Value> {
        match self {
            Self::Struct(fields) => fields
                .iter()
                .find(|(field, _)| field.as_str() == name)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// How deeply the value is nested: 1 for a scalar or an empty container, 2 for a sequence of scalars,
    /// and so on. Iterative, so it is safe on any value that exists.
    pub fn depth(&self) -> usize {
        let mut deepest = 0;
        let mut stack = vec![(self, 1_usize)];
        while let Some((node, depth)) = stack.pop() {
            deepest = deepest.max(depth);
            node.extend_children(depth, &mut stack);
        }
        deepest
    }

    /// How many values the tree holds, this one and every value inside it (map keys included).
    pub fn node_count(&self) -> usize {
        let mut count = 0;
        let mut stack = vec![(self, 1_usize)];
        while let Some((node, depth)) = stack.pop() {
            count += 1;
            node.extend_children(depth, &mut stack);
        }
        count
    }

    /// The number of items of a container (fields, entries or items), `None` for scalars, strings and bytes.
    pub(crate) fn collection_len(&self) -> Option<usize> {
        match self {
            Self::Seq(v) => Some(v.len()),
            Self::Map(v) => Some(v.len()),
            Self::Struct(v) => Some(v.len()),
            Self::Enum(e) => match &e.data {
                EnumData::Unit => None,
                EnumData::Tuple(v) => Some(v.len()),
                EnumData::Struct(v) => Some(v.len()),
            },
            _ => None,
        }
    }

    /// The length in bytes of a string or of bytes, `None` for every other kind.
    pub(crate) fn blob_len(&self) -> Option<usize> {
        match self {
            Self::String(v) => Some(v.len()),
            Self::Bytes(v) => Some(v.len()),
            _ => None,
        }
    }

    /// Pushes the direct children of the value, each with `depth + 1`.
    pub(crate) fn extend_children<'a>(&'a self, depth: usize, stack: &mut Vec<(&'a Value, usize)>) {
        match self {
            Self::Seq(items) => stack.extend(items.iter().map(|item| (item, depth + 1))),
            Self::Map(entries) => {
                for (key, value) in entries {
                    stack.push((key, depth + 1));
                    stack.push((value, depth + 1));
                }
            }
            Self::Struct(fields) => {
                stack.extend(fields.iter().map(|(_, value)| (value, depth + 1)));
            }
            Self::Enum(e) => match &e.data {
                EnumData::Unit => {}
                EnumData::Tuple(items) => {
                    stack.extend(items.iter().map(|item| (item, depth + 1)));
                }
                EnumData::Struct(fields) => {
                    stack.extend(fields.iter().map(|(_, value)| (value, depth + 1)));
                }
            },
            _ => {}
        }
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<u64> for Value {
    fn from(value: u64) -> Self {
        Self::UInt(value)
    }
}

impl From<i128> for Value {
    fn from(value: i128) -> Self {
        Self::Int128(value)
    }
}

impl From<u128> for Value {
    fn from(value: u128) -> Self {
        Self::UInt128(value)
    }
}

impl From<f32> for Value {
    fn from(value: f32) -> Self {
        Self::F32(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::F64(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<Vec<Value>> for Value {
    /// A [`Value::Seq`].
    fn from(items: Vec<Value>) -> Self {
        Self::Seq(items)
    }
}

impl From<EnumValue> for Value {
    fn from(value: EnumValue) -> Self {
        Self::Enum(Box::new(value))
    }
}

macro_rules! impl_from_small_int {
    ($variant:ident, $wide:ty: $($small:ty),+) => {
        $(
            impl From<$small> for Value {
                fn from(value: $small) -> Self {
                    Self::$variant(<$wide>::from(value))
                }
            }
        )+
    };
}

impl_from_small_int!(Int, i64: i8, i16, i32);
impl_from_small_int!(UInt, u64: u8, u16, u32);

#[cfg(test)]
mod tests {
    use super::*;

    fn nested(levels: usize) -> Value {
        let mut value = Value::Null;
        for _ in 0..levels {
            value = Value::Seq(vec![value]);
        }
        value
    }

    #[test]
    fn kinds_and_names() {
        assert_eq!(Value::Null.kind(), ValueKind::Null);
        assert_eq!(Value::from(true).kind(), ValueKind::Bool);
        assert_eq!(Value::from(-1_i32).kind(), ValueKind::Int);
        assert_eq!(Value::from(1_u8).kind(), ValueKind::UInt);
        assert_eq!(Value::from(1.5_f32).kind(), ValueKind::F32);
        assert_eq!(Value::from(1.5_f64).kind(), ValueKind::F64);
        assert_eq!(Value::from("a").kind(), ValueKind::String);
        assert_eq!(Value::Bytes(vec![1]).kind(), ValueKind::Bytes);
        assert_eq!(Value::from(vec![Value::Null]).kind(), ValueKind::Seq);
        assert_eq!(Value::Map(Vec::new()).kind(), ValueKind::Map);
        assert_eq!(Value::Struct(Vec::new()).kind(), ValueKind::Struct);
        assert_eq!(Value::from(EnumValue::unit("Red")).kind(), ValueKind::Enum);
        assert_eq!(ValueKind::String.to_string(), "string");
        assert_eq!(ValueKind::UInt.name(), "unsigned integer");
    }

    #[test]
    fn integers_convert_when_they_fit() {
        assert_eq!(Value::Int(-5).as_i64(), Some(-5));
        assert_eq!(Value::Int(-5).as_u64(), None);
        assert_eq!(Value::UInt(u64::MAX).as_i64(), None);
        assert_eq!(Value::UInt(7).as_i64(), Some(7));
        assert_eq!(Value::Int128(9).as_u64(), Some(9));
        assert_eq!(Value::UInt128(u128::MAX).as_i128(), None);
        assert_eq!(Value::UInt128(u128::MAX).as_u128(), Some(u128::MAX));
        assert_eq!(Value::Int(-1).as_u128(), None);
        assert_eq!(Value::UInt(3).as_u128(), Some(3));
        assert_eq!(Value::Bool(true).as_i64(), None);
        assert_eq!(Value::F64(1.0).as_i64(), None);
    }

    #[test]
    fn floats_are_not_integers() {
        assert_eq!(Value::F32(0.5).as_f64(), Some(0.5));
        assert_eq!(Value::F64(0.25).as_f64(), Some(0.25));
        assert_eq!(Value::Int(1).as_f64(), None);
        assert_ne!(Value::F32(1.0), Value::F64(1.0));
        assert_ne!(Value::F64(f64::NAN), Value::F64(f64::NAN));
    }

    #[test]
    fn typed_readers() {
        assert!(Value::default().is_null());
        assert_eq!(Value::Bool(true).as_bool(), Some(true));
        assert_eq!(Value::from("hi").as_str(), Some("hi"));
        assert_eq!(Value::Int(1).as_str(), None);
        assert_eq!(Value::Bytes(vec![1, 2]).as_bytes(), Some(&[1_u8, 2][..]));
        assert_eq!(
            Value::from(vec![Value::Null]).as_seq().map(<[Value]>::len),
            Some(1)
        );
        assert!(Value::Null.as_seq().is_none());
        assert!(Value::Null.as_map().is_none());
        assert!(Value::Null.as_struct().is_none());
        assert!(Value::Null.as_enum().is_none());
    }

    #[test]
    fn struct_fields_are_found_by_name() {
        let value = Value::Struct(vec![
            ("x".to_string(), Value::from(1_u32)),
            ("y".to_string(), Value::from(2_u32)),
            ("x".to_string(), Value::from(3_u32)),
        ]);
        assert_eq!(value.get("x"), Some(&Value::UInt(1)));
        assert_eq!(value.get("y").and_then(Value::as_u64), Some(2));
        assert_eq!(value.get("z"), None);
        assert_eq!(Value::Null.get("x"), None);
        assert_eq!(value.as_struct().map(<[(String, Value)]>::len), Some(3));
    }

    #[test]
    fn enum_values_are_built_by_constructors() {
        let unit = EnumValue::unit("Red");
        assert_eq!(unit.variant, "Red");
        assert_eq!(unit.data, EnumData::Unit);

        let tuple = EnumValue::tuple("Circle", vec![Value::from(1.0_f32)]);
        assert_eq!(tuple.data, EnumData::Tuple(vec![Value::F32(1.0)]));

        let record = EnumValue::structure("Rect", vec![("w".to_string(), Value::from(2_u8))]);
        let value = Value::from(record.clone());
        assert_eq!(value.as_enum(), Some(&record));
    }

    #[test]
    fn depth_and_node_count() {
        assert_eq!(Value::Null.depth(), 1);
        assert_eq!(Value::Null.node_count(), 1);
        assert_eq!(Value::Seq(Vec::new()).depth(), 1);
        assert_eq!(nested(4).depth(), 5);
        assert_eq!(nested(4).node_count(), 5);

        let value = Value::Map(vec![(
            Value::from("k"),
            Value::Struct(vec![("a".to_string(), Value::from(vec![Value::Null]))]),
        )]);
        // map, key, struct, seq, null
        assert_eq!(value.node_count(), 5);
        assert_eq!(value.depth(), 4);

        let variant = Value::from(EnumValue::tuple("T", vec![Value::Null, Value::Null]));
        assert_eq!(variant.node_count(), 3);
        assert_eq!(variant.depth(), 2);
    }

    #[test]
    fn conversions_pick_the_widest_kind_of_their_family() {
        assert_eq!(Value::from(-3_i8), Value::Int(-3));
        assert_eq!(Value::from(-3_i16), Value::Int(-3));
        assert_eq!(Value::from(5_u16), Value::UInt(5));
        assert_eq!(Value::from(5_u32), Value::UInt(5));
        assert_eq!(Value::from(i64::MIN), Value::Int(i64::MIN));
        assert_eq!(Value::from(u64::MAX), Value::UInt(u64::MAX));
        assert_eq!(Value::from(i128::MIN), Value::Int128(i128::MIN));
        assert_eq!(Value::from(u128::MAX), Value::UInt128(u128::MAX));
        assert_eq!(Value::from(String::from("s")), Value::String("s".into()));
    }

    #[test]
    fn collection_and_blob_lengths() {
        assert_eq!(Value::from(vec![Value::Null]).collection_len(), Some(1));
        assert_eq!(Value::Map(Vec::new()).collection_len(), Some(0));
        assert_eq!(Value::from(EnumValue::unit("A")).collection_len(), None);
        assert_eq!(Value::from("abc").blob_len(), Some(3));
        assert_eq!(Value::Bytes(vec![0; 4]).blob_len(), Some(4));
        assert_eq!(Value::Null.blob_len(), None);
        assert_eq!(Value::from("abc").collection_len(), None);
    }
}
