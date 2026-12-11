//! Writing: a reflected value becomes a [`Value`].

use std::cmp::Ordering;
use std::fmt::Write as _;
use std::path::PathBuf;

use reflection::{
    Array, Enum, FieldInfo, List, Map, Reflect, ReflectRef, Set, Struct, Tuple, TupleStruct,
    TypeInfo, TypeRegistry, VariantKind,
};

use crate::encode::ReflectEncode;
use crate::envelope;
use crate::error::{LimitError, SerializeError, SerializeResult};
use crate::limits::Limits;
use crate::value::{EnumData, EnumValue, Value};

/// Options of [`to_value_with`] and [`to_tagged_value_with`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WriteOptions {
    /// The limits the written data must stay within. The default is [`Limits::DEFAULT`].
    pub limits: Limits,
}

impl WriteOptions {
    /// The same options with other [`limits`](WriteOptions::limits).
    #[must_use]
    pub const fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }
}

/// Writes a reflected value as a [`Value`], with the default [`WriteOptions`].
///
/// See [`to_value_with`] for the rules.
///
/// # Errors
///
/// See [`to_value_with`].
pub fn to_value(registry: &TypeRegistry, value: &dyn Reflect) -> SerializeResult<Value> {
    to_value_with(registry, value, &WriteOptions::default())
}

/// Writes a reflected value as a [`Value`].
///
/// How each kind is written:
///
/// * **Opaque values**: through the [`ReflectEncode`] in the registry, if the type has one; otherwise
///   through the built-in encoding of the standard types: integers as `Int`/`UInt`/`Int128`/`UInt128`,
///   floats as `F32`/`F64`, `bool`, `()` as `Null`, `char`, `String` and `Cow<str>` as `String`, `PathBuf`
///   as `String` (an error if it is not valid UTF-8), `ccore::UuidId` as its text, `ByteSize` as the number
///   of bytes, `FrameNumber` as the number, `Timestamp` as milliseconds and, with the `math` feature,
///   `F16` as an `F32`. `ccore::GenerationId`, `Handle<T>` and `WeakHandle<T>` mean nothing outside the
///   running program and give [`SerializeError::NotPersistable`]; any other opaque type without an encoder
///   gives [`SerializeError::Unsupported`].
/// * **Structs**: `Struct` with the fields in declaration order. A field is left out when it, or its type,
///   is `transient` (see `Metadata::is_transient`).
/// * **Tuples and tuple structs**: `Seq`. `Box<T>` and `Arc<T>` are transparent: the inner value is written.
///   A transient field of a tuple-like value is an error, because leaving it out would shift the others.
/// * **Enums**: `Enum` with the variant name and its data. `Option<T>` is `Null` for `None` and the value
///   itself for `Some`; a `Some` whose value is itself `Null` (`Some(None)`, `Some(())`) is written as
///   the variant `Some` with one `Null` item, so that it stays different from `None`.
/// * **Lists and arrays**: `Seq`, except `Vec<u8>` and `[u8; N]`, which are `Bytes`.
/// * **Maps and sets**: `Map` (pairs) and `Seq`. The entries are sorted by their written key, unless the
///   type is a `BTreeMap`/`BTreeSet` (already ordered), so the same data always gives the same output.
///
/// A [`Value`] has no shared references: a value that is shared (an `Arc` held twice) is written once
/// per use.
///
/// # Errors
///
/// * [`SerializeError::NotPersistable`] and [`SerializeError::Unsupported`], see above; also for a root
///   whose type is `transient`.
/// * [`SerializeError::Limit`] when the data goes over `options.limits`.
///
/// Errors that happen inside the value are wrapped in [`SerializeError::At`] with the path of the place
/// (`player.items[2]`).
pub fn to_value_with(
    registry: &TypeRegistry,
    value: &dyn Reflect,
    options: &WriteOptions,
) -> SerializeResult<Value> {
    let info = value.type_info();
    if info.metadata().is_transient() {
        return Err(SerializeError::NotPersistable {
            type_path: info.path().to_owned(),
        });
    }
    Writer::new(registry, options.limits).write(value)
}

/// Writes a reflected value as a [`Value`] inside an [envelope](crate::envelope) that names its type, with
/// the default [`WriteOptions`].
///
/// # Errors
///
/// See [`to_tagged_value_with`].
pub fn to_tagged_value(registry: &TypeRegistry, value: &dyn Reflect) -> SerializeResult<Value> {
    to_tagged_value_with(registry, value, &WriteOptions::default())
}

/// Writes a reflected value as a [`Value`] inside an [envelope](crate::envelope) that names its type, so a
/// reader can find the type without being told.
///
/// # Errors
///
/// [`SerializeError::UnregisteredType`] if the type of `value` is not in `registry` (a reader could not
/// find it), and the errors of [`to_value_with`].
pub fn to_tagged_value_with(
    registry: &TypeRegistry,
    value: &dyn Reflect,
    options: &WriteOptions,
) -> SerializeResult<Value> {
    let path = value.type_info().path();
    if registry.get_by_path(path).is_none() {
        return Err(SerializeError::UnregisteredType {
            type_path: path.to_owned(),
        });
    }
    let data = to_value_with(registry, value, options)?;
    Ok(envelope::tag(path, data))
}

/// One step of the path to the value being written.
#[derive(Clone, Copy)]
enum Segment {
    Field(&'static str),
    Position(usize),
    Index(usize),
    Key(usize),
    MapValue(usize),
    Item(usize),
}

struct Writer<'a> {
    registry: &'a TypeRegistry,
    limits: Limits,
    nodes: usize,
    path: Vec<Segment>,
}

impl<'a> Writer<'a> {
    fn new(registry: &'a TypeRegistry, limits: Limits) -> Self {
        Self {
            registry,
            limits,
            nodes: 0,
            path: Vec::new(),
        }
    }

    /// The path of the value being written, in the text form of a reflection path.
    fn path_string(&self) -> String {
        let mut out = String::new();
        for segment in &self.path {
            match segment {
                Segment::Field(name) => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(name);
                }
                Segment::Position(index) => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    let _ = write!(out, "{index}");
                }
                Segment::Index(index) => {
                    let _ = write!(out, "[{index}]");
                }
                Segment::Key(index) => {
                    let _ = write!(out, "[key {index}]");
                }
                Segment::MapValue(index) => {
                    let _ = write!(out, "[value {index}]");
                }
                Segment::Item(index) => {
                    let _ = write!(out, "[item {index}]");
                }
            }
        }
        out
    }

    /// Says where an error that starts here happened (nothing for the root).
    fn fail(&self, err: SerializeError) -> SerializeError {
        if self.path.is_empty() {
            err
        } else {
            err.at(self.path_string())
        }
    }

    fn check(&self, result: Result<(), LimitError>) -> SerializeResult<()> {
        result.map_err(|err| self.fail(SerializeError::Limit(err)))
    }

    fn child(&mut self, segment: Segment, value: &dyn Reflect) -> SerializeResult<Value> {
        self.path.push(segment);
        let result = self.write(value);
        self.path.pop();
        result
    }

    fn write(&mut self, value: &dyn Reflect) -> SerializeResult<Value> {
        self.nodes += 1;
        self.check(self.limits.check_total_nodes(self.nodes))?;
        self.check(self.limits.check_depth(self.path.len() + 1))?;
        match value.reflect_ref() {
            ReflectRef::Opaque(inner) => self.write_opaque(inner),
            ReflectRef::Struct(inner) => self.write_struct(inner),
            ReflectRef::TupleStruct(inner) => self.write_tuple_struct(inner),
            ReflectRef::Tuple(inner) => self.write_tuple(inner),
            ReflectRef::Enum(inner) => self.write_enum(inner),
            ReflectRef::List(inner) => self.write_list(inner),
            ReflectRef::Array(inner) => self.write_array(inner),
            ReflectRef::Map(inner) => self.write_map(inner),
            ReflectRef::Set(inner) => self.write_set(inner),
        }
    }

    fn write_opaque(&mut self, value: &dyn Reflect) -> SerializeResult<Value> {
        let info = value.type_info();
        let registered = self
            .registry
            .get(info.std_type_id())
            .and_then(|registration| registration.data::<ReflectEncode>());
        if let Some(encode) = registered {
            let written = encode.encode(value).map_err(|err| self.fail(err))?;
            return self.check_blob(written);
        }
        let path = info.path();
        if is_runtime_handle(path) {
            return Err(self.fail(SerializeError::NotPersistable {
                type_path: path.to_owned(),
            }));
        }
        match encode_builtin(value) {
            Some(Ok(written)) => self.check_blob(written),
            Some(Err(err)) => Err(self.fail(err)),
            None => Err(self.fail(SerializeError::unsupported(format!(
                "no encoder is registered for the opaque type `{path}`"
            )))),
        }
    }

    fn check_blob(&self, written: Value) -> SerializeResult<Value> {
        if let Some(len) = written.blob_len() {
            self.check(self.limits.check_blob_len(len))?;
        }
        Ok(written)
    }

    fn write_struct(&mut self, value: &dyn Struct) -> SerializeResult<Value> {
        let info = value.as_reflect().type_info().as_struct();
        let len = value.field_len();
        self.check(self.limits.check_collection_len(len))?;
        let fields: Vec<(&'static str, &dyn Reflect)> = (0..len)
            .filter_map(|index| Some((value.name_at(index)?, value.field_at(index)?)))
            .collect();
        let written = self.write_named(&fields, |name| info.and_then(|i| i.field(name)))?;
        Ok(Value::Struct(written))
    }

    fn write_tuple_struct(&mut self, value: &dyn TupleStruct) -> SerializeResult<Value> {
        let info = value.as_reflect().type_info();
        let transparent = if is_transparent(info) && value.field_len() == 1 {
            value.field(0)
        } else {
            None
        };
        if let Some(inner) = transparent {
            return self.write(inner);
        }
        let len = value.field_len();
        self.check(self.limits.check_collection_len(len))?;
        let fields: Vec<&dyn Reflect> = (0..len).filter_map(|index| value.field(index)).collect();
        let items = self.write_positional(&fields, info.as_tuple_struct().map(|i| i.fields()))?;
        Ok(Value::Seq(items))
    }

    fn write_tuple(&mut self, value: &dyn Tuple) -> SerializeResult<Value> {
        let info = value.as_reflect().type_info();
        let len = value.field_len();
        self.check(self.limits.check_collection_len(len))?;
        let fields: Vec<&dyn Reflect> = (0..len).filter_map(|index| value.field(index)).collect();
        let items = self.write_positional(&fields, info.as_tuple().map(|i| i.fields()))?;
        Ok(Value::Seq(items))
    }

    fn write_enum(&mut self, value: &dyn Enum) -> SerializeResult<Value> {
        let info = value.as_reflect().type_info();
        let variant = value.variant_name();
        if is_option(info) {
            return self.write_option(value, variant);
        }
        let variant_info = info.as_enum().and_then(|e| e.variant(variant));
        let len = value.field_len();
        self.check(self.limits.check_collection_len(len))?;
        match value.variant_kind() {
            VariantKind::Unit => Ok(EnumValue::unit(variant).into()),
            VariantKind::Tuple => {
                let fields: Vec<&dyn Reflect> =
                    (0..len).filter_map(|index| value.field_at(index)).collect();
                let items = self.write_positional(&fields, variant_info.map(|v| v.fields()))?;
                Ok(EnumValue::tuple(variant, items).into())
            }
            VariantKind::Struct => {
                let fields: Vec<(&'static str, &dyn Reflect)> = (0..len)
                    .filter_map(|index| Some((value.name_at(index)?, value.field_at(index)?)))
                    .collect();
                let written =
                    self.write_named(&fields, |name| variant_info.and_then(|v| v.field(name)))?;
                Ok(EnumValue::structure(variant, written).into())
            }
        }
    }

    /// `None` is `Null`, `Some(x)` is `x`, except that a `Some` of a `Null` keeps its variant.
    fn write_option(&mut self, value: &dyn Enum, variant: &str) -> SerializeResult<Value> {
        match variant {
            "None" => Ok(Value::Null),
            "Some" => {
                let Some(inner) = value.field_at(0) else {
                    return Err(self.fail(SerializeError::unsupported("`Some` without a value")));
                };
                let written = self.write(inner)?;
                if written.is_null() {
                    Ok(EnumValue::tuple("Some", vec![Value::Null]).into())
                } else {
                    Ok(written)
                }
            }
            other => Err(self.fail(SerializeError::unsupported(format!(
                "the variant `{other}` of an `Option`"
            )))),
        }
    }

    fn write_list(&mut self, value: &dyn List) -> SerializeResult<Value> {
        let reflect = value.as_reflect();
        if items_are_bytes(reflect.type_info()) {
            self.check(self.limits.check_blob_len(value.len()))?;
            let bytes = match reflect.downcast_ref::<Vec<u8>>() {
                Some(bytes) => Some(bytes.clone()),
                None => value
                    .iter()
                    .map(|item| item.downcast_ref::<u8>().copied())
                    .collect::<Option<Vec<u8>>>(),
            };
            return self.bytes_or_error(bytes);
        }
        let len = value.len();
        self.check(self.limits.check_collection_len(len))?;
        let items: Vec<&dyn Reflect> = (0..len).filter_map(|index| value.get(index)).collect();
        Ok(Value::Seq(self.write_indexed(&items)?))
    }

    fn write_array(&mut self, value: &dyn Array) -> SerializeResult<Value> {
        let reflect = value.as_reflect();
        if items_are_bytes(reflect.type_info()) {
            self.check(self.limits.check_blob_len(value.len()))?;
            let bytes = value
                .iter()
                .map(|item| item.downcast_ref::<u8>().copied())
                .collect::<Option<Vec<u8>>>();
            return self.bytes_or_error(bytes);
        }
        let len = value.len();
        self.check(self.limits.check_collection_len(len))?;
        let items: Vec<&dyn Reflect> = (0..len).filter_map(|index| value.get(index)).collect();
        Ok(Value::Seq(self.write_indexed(&items)?))
    }

    fn bytes_or_error(&self, bytes: Option<Vec<u8>>) -> SerializeResult<Value> {
        match bytes {
            Some(bytes) => Ok(Value::Bytes(bytes)),
            None => Err(self.fail(SerializeError::unsupported(
                "a byte sequence holds an item that is not a `u8`",
            ))),
        }
    }

    fn write_map(&mut self, value: &dyn Map) -> SerializeResult<Value> {
        let len = value.len();
        self.check(self.limits.check_collection_len(len))?;
        let mut entries = Vec::with_capacity(len);
        for (index, (key, item)) in value.iter().enumerate() {
            let written_key = self.child(Segment::Key(index), key)?;
            let written_value = self.child(Segment::MapValue(index), item)?;
            entries.push((written_key, written_value));
        }
        if !is_ordered(value.as_reflect().type_info()) {
            entries.sort_by(|a, b| compare_values(&a.0, &b.0));
        }
        Ok(Value::Map(entries))
    }

    fn write_set(&mut self, value: &dyn Set) -> SerializeResult<Value> {
        let len = value.len();
        self.check(self.limits.check_collection_len(len))?;
        let mut items = Vec::with_capacity(len);
        for (index, item) in value.iter().enumerate() {
            items.push(self.child(Segment::Item(index), item)?);
        }
        if !is_ordered(value.as_reflect().type_info()) {
            items.sort_by(compare_values);
        }
        Ok(Value::Seq(items))
    }

    /// Named fields in order; fields that are transient are left out.
    fn write_named(
        &mut self,
        fields: &[(&'static str, &dyn Reflect)],
        lookup: impl Fn(&str) -> Option<&'static FieldInfo>,
    ) -> SerializeResult<Vec<(String, Value)>> {
        let mut written = Vec::with_capacity(fields.len());
        for &(name, field) in fields {
            if is_transient(lookup(name), field) {
                continue;
            }
            let value = self.child(Segment::Field(name), field)?;
            written.push((name.to_owned(), value));
        }
        Ok(written)
    }

    /// Unnamed fields in order; a transient one is an error, because it would shift the others.
    fn write_positional(
        &mut self,
        fields: &[&dyn Reflect],
        infos: Option<&'static [FieldInfo]>,
    ) -> SerializeResult<Vec<Value>> {
        let mut written = Vec::with_capacity(fields.len());
        for (index, field) in fields.iter().enumerate() {
            let info = infos.and_then(|infos| infos.get(index));
            if is_transient(info, *field) {
                return Err(self.fail(SerializeError::unsupported(format!(
                    "field {index} is transient, but leaving it out would shift the fields after it"
                ))));
            }
            written.push(self.child(Segment::Position(index), *field)?);
        }
        Ok(written)
    }

    fn write_indexed(&mut self, items: &[&dyn Reflect]) -> SerializeResult<Vec<Value>> {
        let mut written = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            written.push(self.child(Segment::Index(index), *item)?);
        }
        Ok(written)
    }
}

/// Whether a field is left out: the field or its type is `transient`.
fn is_transient(info: Option<&FieldInfo>, value: &dyn Reflect) -> bool {
    info.is_some_and(|field| field.metadata().is_transient())
        || value.type_info().metadata().is_transient()
}

/// `Option<T>`: written as `Null` or the value.
fn is_option(info: &TypeInfo) -> bool {
    info.as_enum().is_some() && info.path().starts_with("Option<")
}

/// `Box<T>` and `Arc<T>`: the inner value is written.
fn is_transparent(info: &TypeInfo) -> bool {
    let path = info.path();
    path.starts_with("Box<") || path.starts_with("Arc<")
}

/// `ccore::Handle<T>` and `WeakHandle<T>`: runtime plumbing.
fn is_runtime_handle(path: &str) -> bool {
    path.starts_with("ccore::Handle<") || path.starts_with("ccore::WeakHandle<")
}

/// `BTreeMap` and `BTreeSet`: already in order.
fn is_ordered(info: &TypeInfo) -> bool {
    info.path().starts_with("BTree")
}

/// Whether a list or an array holds `u8`s (it is then written as bytes).
fn items_are_bytes(info: &TypeInfo) -> bool {
    let item = if let Some(list) = info.as_list() {
        list.item()
    } else if let Some(array) = info.as_array() {
        array.item()
    } else {
        return false;
    };
    item.info().path() == "u8"
}

/// Writes `$ty` values as `Value::from(*v)`.
macro_rules! scalars {
    ($value:expr; $($ty:ty),+ $(,)?) => {
        $(
            if let Some(v) = $value.downcast_ref::<$ty>() {
                return Some(Ok(Value::from(*v)));
            }
        )+
    };
}

/// The built-in encoding of the opaque standard types; `None` if the type is not one of them.
fn encode_builtin(value: &dyn Reflect) -> Option<SerializeResult<Value>> {
    scalars!(value; bool, u8, u16, u32, u64, u128, i8, i16, i32, i64, i128, f32, f64);
    if let Some(v) = value.downcast_ref::<usize>() {
        return Some(Ok(Value::UInt(*v as u64)));
    }
    if let Some(v) = value.downcast_ref::<isize>() {
        return Some(Ok(Value::Int(*v as i64)));
    }
    if value.downcast_ref::<()>().is_some() {
        return Some(Ok(Value::Null));
    }
    if let Some(v) = value.downcast_ref::<char>() {
        return Some(Ok(Value::String(v.to_string())));
    }
    if let Some(v) = value.downcast_ref::<String>() {
        return Some(Ok(Value::String(v.clone())));
    }
    if let Some(v) = value.downcast_ref::<std::borrow::Cow<'static, str>>() {
        return Some(Ok(Value::String(v.to_string())));
    }
    if let Some(v) = value.downcast_ref::<PathBuf>() {
        return Some(match v.to_str() {
            Some(text) => Ok(Value::String(text.to_owned())),
            None => Err(SerializeError::unsupported(
                "a path that is not valid UTF-8 cannot be written",
            )),
        });
    }
    if let Some(v) = value.downcast_ref::<ccore::id::UuidId>() {
        return Some(Ok(Value::String(v.to_string())));
    }
    if let Some(v) = value.downcast_ref::<ccore::types::ByteSize>() {
        return Some(Ok(Value::UInt(v.as_bytes())));
    }
    if let Some(v) = value.downcast_ref::<ccore::types::FrameNumber>() {
        return Some(Ok(Value::UInt(v.value())));
    }
    if let Some(v) = value.downcast_ref::<ccore::types::Timestamp>() {
        return Some(Ok(Value::UInt(v.as_millis())));
    }
    if value.downcast_ref::<ccore::id::GenerationId>().is_some() {
        return Some(Err(SerializeError::NotPersistable {
            type_path: value.type_info().path().to_owned(),
        }));
    }
    #[cfg(feature = "math")]
    {
        if let Some(v) = value.downcast_ref::<math::F16>() {
            return Some(Ok(Value::F32(v.to_f32())));
        }
    }
    None
}

/// A total order on values, used to write maps and sets in a fixed order. Integers compare by number
/// whatever their kind, floats by `total_cmp`; values of different kinds by kind.
pub(crate) fn compare_values(a: &Value, b: &Value) -> Ordering {
    let (rank_a, rank_b) = (rank(a), rank(b));
    if rank_a != rank_b {
        return rank_a.cmp(&rank_b);
    }
    match (a, b) {
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::F32(_) | Value::F64(_), _) => match (a.as_f64(), b.as_f64()) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            _ => Ordering::Equal,
        },
        (Value::String(x), Value::String(y)) => x.cmp(y),
        (Value::Bytes(x), Value::Bytes(y)) => x.cmp(y),
        (Value::Seq(x), Value::Seq(y)) => compare_seq(x, y),
        (Value::Map(x), Value::Map(y)) => {
            for ((key_x, value_x), (key_y, value_y)) in x.iter().zip(y) {
                let order =
                    compare_values(key_x, key_y).then_with(|| compare_values(value_x, value_y));
                if order != Ordering::Equal {
                    return order;
                }
            }
            x.len().cmp(&y.len())
        }
        (Value::Struct(x), Value::Struct(y)) => compare_fields(x, y),
        (Value::Enum(x), Value::Enum(y)) => x
            .variant
            .cmp(&y.variant)
            .then_with(|| compare_enum_data(&x.data, &y.data)),
        (Value::Null, _) | (Value::Bool(_), _) => Ordering::Equal,
        _ => compare_integers(a, b),
    }
}

fn rank(value: &Value) -> u8 {
    match value {
        Value::Null => 0,
        Value::Bool(_) => 1,
        Value::Int(_) | Value::UInt(_) | Value::Int128(_) | Value::UInt128(_) => 2,
        Value::F32(_) | Value::F64(_) => 3,
        Value::String(_) => 4,
        Value::Bytes(_) => 5,
        Value::Seq(_) => 6,
        Value::Map(_) => 7,
        Value::Struct(_) => 8,
        Value::Enum(_) => 9,
    }
}

/// Compares two integers of any kind by number.
fn compare_integers(a: &Value, b: &Value) -> Ordering {
    match (a.as_i128(), b.as_i128()) {
        (Some(x), Some(y)) => x.cmp(&y),
        // Only a `UInt128` above `i128::MAX` has no `i128`: it is greater than every other integer.
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (None, None) => a.as_u128().cmp(&b.as_u128()),
    }
}

fn compare_seq(x: &[Value], y: &[Value]) -> Ordering {
    for (left, right) in x.iter().zip(y) {
        let order = compare_values(left, right);
        if order != Ordering::Equal {
            return order;
        }
    }
    x.len().cmp(&y.len())
}

fn compare_fields(x: &[(String, Value)], y: &[(String, Value)]) -> Ordering {
    for ((name_x, value_x), (name_y, value_y)) in x.iter().zip(y) {
        let order = name_x
            .cmp(name_y)
            .then_with(|| compare_values(value_x, value_y));
        if order != Ordering::Equal {
            return order;
        }
    }
    x.len().cmp(&y.len())
}

fn compare_enum_data(x: &EnumData, y: &EnumData) -> Ordering {
    match (x, y) {
        (EnumData::Tuple(a), EnumData::Tuple(b)) => compare_seq(a, b),
        (EnumData::Struct(a), EnumData::Struct(b)) => compare_fields(a, b),
        _ => data_rank(x).cmp(&data_rank(y)),
    }
}

fn data_rank(data: &EnumData) -> u8 {
    match data {
        EnumData::Unit => 0,
        EnumData::Tuple(_) => 1,
        EnumData::Struct(_) => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(a: &Value, b: &Value) -> Ordering {
        compare_values(a, b)
    }

    #[test]
    fn integers_compare_by_number_whatever_their_kind() {
        assert_eq!(order(&Value::Int(-1), &Value::UInt(0)), Ordering::Less);
        assert_eq!(order(&Value::UInt(5), &Value::Int(5)), Ordering::Equal);
        assert_eq!(order(&Value::Int128(-3), &Value::Int(-2)), Ordering::Less);
        assert_eq!(
            order(&Value::UInt128(u128::MAX), &Value::Int128(i128::MAX)),
            Ordering::Greater
        );
        assert_eq!(
            order(&Value::Int128(i128::MAX), &Value::UInt128(u128::MAX)),
            Ordering::Less
        );
        assert_eq!(
            order(&Value::UInt128(u128::MAX - 1), &Value::UInt128(u128::MAX)),
            Ordering::Less
        );
    }

    #[test]
    fn floats_compare_by_total_order() {
        assert_eq!(order(&Value::F32(1.0), &Value::F64(2.0)), Ordering::Less);
        assert_eq!(
            order(&Value::F64(f64::NAN), &Value::F64(f64::NAN)),
            Ordering::Equal
        );
        assert_eq!(order(&Value::F64(-0.0), &Value::F64(0.0)), Ordering::Less);
    }

    #[test]
    fn different_kinds_compare_by_kind() {
        assert_eq!(order(&Value::Null, &Value::Bool(false)), Ordering::Less);
        assert_eq!(order(&Value::Int(9), &Value::F32(0.0)), Ordering::Less);
        assert_eq!(
            order(&Value::from("a"), &Value::Bytes(vec![0])),
            Ordering::Less
        );
        assert_eq!(
            order(&Value::Seq(Vec::new()), &Value::Map(Vec::new())),
            Ordering::Less
        );
    }

    #[test]
    fn strings_and_sequences_compare_in_order() {
        assert_eq!(order(&Value::from("a"), &Value::from("b")), Ordering::Less);
        let short = Value::from(vec![Value::Int(1)]);
        let long = Value::from(vec![Value::Int(1), Value::Int(2)]);
        assert_eq!(order(&short, &long), Ordering::Less);
        assert_eq!(order(&long, &short), Ordering::Greater);
    }

    #[test]
    fn structs_and_enums_compare_by_name_then_content() {
        let a = Value::Struct(vec![("x".to_string(), Value::Int(1))]);
        let b = Value::Struct(vec![("x".to_string(), Value::Int(2))]);
        assert_eq!(order(&a, &b), Ordering::Less);
        let red = Value::from(EnumValue::unit("Red"));
        let blue = Value::from(EnumValue::unit("Blue"));
        assert_eq!(order(&blue, &red), Ordering::Less);
        let tuple = Value::from(EnumValue::tuple("A", vec![Value::Null]));
        let unit = Value::from(EnumValue::unit("A"));
        assert_eq!(order(&unit, &tuple), Ordering::Less);
    }

    #[test]
    fn options_with_limits_are_chainable() {
        let options = WriteOptions::default().with_limits(Limits::DEFAULT.with_max_depth(4));
        assert_eq!(options.limits.max_depth, 4);
    }
}
