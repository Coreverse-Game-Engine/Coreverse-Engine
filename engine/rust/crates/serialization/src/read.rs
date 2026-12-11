//! Reading: a [`Value`] becomes a reflected value.

use std::any::TypeId;
use std::borrow::Cow;
use std::fmt;
use std::fmt::Write as _;
use std::path::PathBuf;

use reflection::{
    DynamicArray, DynamicEnum, DynamicList, DynamicMap, DynamicSet, DynamicStruct, DynamicTuple,
    DynamicTupleStruct, DynamicVariant, EnumInfo, FieldInfo, ListInfo, MapInfo, Reflect,
    ReflectDefault, TypeInfo, TypeRegistry, Typed, VariantInfo, VariantKind,
};

use crate::decode::ReflectDecode;
use crate::envelope;
use crate::error::{DeserializeError, DeserializeResult};
use crate::limits::Limits;
use crate::value::{EnumData, Value};

/// Options of the `from_*_with` functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReadOptions {
    /// The limits the data must stay within. The default is [`Limits::DEFAULT`]. They are checked for the
    /// whole [`Value`] before anything is built.
    pub limits: Limits,
    /// Whether a field the type does not know is an error ([`DeserializeError::UnknownField`]). By default
    /// it is ignored and reported in the [`LoadReport`].
    pub strict: bool,
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self {
            limits: Limits::DEFAULT,
            strict: false,
        }
    }
}

impl ReadOptions {
    /// The same options with other [`limits`](ReadOptions::limits).
    #[must_use]
    pub const fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// The same options with another [`strict`](ReadOptions::strict).
    #[must_use]
    pub const fn with_strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }
}

/// Something the reader had to work around. The data was still read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoadWarning {
    /// The data has a field the type does not know; it was ignored.
    UnknownField {
        /// Where, in the text form of a reflection path (empty for the root).
        path: String,
        /// The name of the field.
        field: String,
    },
    /// The data has a field the type marks `transient`; it was ignored and the field was filled from its
    /// default.
    IgnoredTransientField {
        /// Where, in the text form of a reflection path (empty for the root).
        path: String,
        /// The name of the field.
        field: String,
    },
}

fn write_located(
    f: &mut fmt::Formatter<'_>,
    path: &str,
    message: fmt::Arguments<'_>,
) -> fmt::Result {
    if path.is_empty() {
        write!(f, "{message}")
    } else {
        write!(f, "{path}: {message}")
    }
}

impl fmt::Display for LoadWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownField { path, field } => {
                write_located(f, path, format_args!("unknown field `{field}` was ignored"))
            }
            Self::IgnoredTransientField { path, field } => write_located(
                f,
                path,
                format_args!("transient field `{field}` was in the data and was ignored"),
            ),
        }
    }
}

/// What the reader had to work around while it read a value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LoadReport {
    /// The warnings, in the order the reader found them.
    pub warnings: Vec<LoadWarning>,
}

impl LoadReport {
    /// Whether the data was read without any workaround.
    pub fn is_clean(&self) -> bool {
        self.warnings.is_empty()
    }
}

/// A value that was read, with the report of the reading.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded<T> {
    /// The value.
    pub value: T,
    /// What the reader had to work around.
    pub report: LoadReport,
}

/// Reads a value of type `T` from `value`, with the default [`ReadOptions`], without the report.
///
/// See [`from_value_with`] for the rules.
///
/// # Errors
///
/// See [`from_value_with`].
pub fn from_value<T: Typed>(registry: &TypeRegistry, value: &Value) -> DeserializeResult<T> {
    from_value_with::<T>(registry, value, &ReadOptions::default()).map(|loaded| loaded.value)
}

/// Reads a value of type `T` from `value`.
///
/// The reader walks the description of `T` and the data together:
///
/// * **Opaque values** are read through the [`ReflectDecode`] in the registry, if the type has one,
///   otherwise through the built-in decoding of the standard types, the counterpart of what
///   [`to_value`](crate::to_value) writes. Integers are checked against the range of the type
///   ([`DeserializeError::OutOfRange`]); a float may also be read from an integer; a `char` from a string
///   of one character.
/// * **Structs** are read from a `Struct`. A field is looked up by its name or one of its aliases. A field
///   that is missing is filled from its default if it has `#[reflect(default)]` (the type's own
///   `from_reflect` does that), or, if it is `transient`, from the [`ReflectDefault`] of its type in the
///   registry; otherwise it is [`DeserializeError::MissingField`]. A field the type does not know is
///   ignored and reported, or an error with [`ReadOptions::strict`]. A `transient` field that is in the
///   data is ignored too.
/// * **Enums** are read from an `Enum`; also from a `String` (a unit variant) and from a `Struct` of one
///   field named like the variant (`{"Circle": 0.5}`: the payload of a variant with one field is that
///   field, of a variant with more fields a `Seq`, of a struct variant a `Struct`, of a unit variant
///   `Null`), which is how text formats write enums. The variant is found by name or alias.
///   `Option<T>` is read from `Null` or from the value; a `Some` whose value is `Null` is the variant `Some`
///   with one `Null` item, as [`to_value`](crate::to_value) writes it.
/// * **Tuples and tuple structs** are read from a `Seq` of exactly their length (`Box<T>` and `Arc<T>` from
///   the inner value). **Lists, arrays and sets** are read from a `Seq`, a list or array of `u8` also from
///   `Bytes`. **Maps** are read from a `Map`, from a `Seq` of two-item sequences, or from a `Struct` whose
///   field names are the keys.
///
/// The limits are checked on the whole value before anything is built, so hostile data cannot make the
/// reader allocate or recurse beyond them.
///
/// # Errors
///
/// A [`DeserializeError`]; one that happens inside the value is wrapped in [`DeserializeError::At`] with
/// the path of the place (`player.items[2]`). [`DeserializeError::Limit`] if the data is over the limits.
pub fn from_value_with<T: Typed>(
    registry: &TypeRegistry,
    value: &Value,
    options: &ReadOptions,
) -> DeserializeResult<Loaded<T>> {
    let info = T::static_type_info();
    let (dynamic, report) = run(registry, info, value, options)?;
    let built = T::from_reflect(&*dynamic).ok_or_else(|| unbuildable(info))?;
    Ok(Loaded {
        value: built,
        report,
    })
}

/// Reads a value of the registered type `type_path` (a path or an alias) from `value`, with the default
/// [`ReadOptions`], without the report.
///
/// # Errors
///
/// See [`from_value_dyn_with`].
pub fn from_value_dyn(
    registry: &TypeRegistry,
    type_path: &str,
    value: &Value,
) -> DeserializeResult<Box<dyn Reflect>> {
    from_value_dyn_with(registry, type_path, value, &ReadOptions::default())
        .map(|loaded| loaded.value)
}

/// Reads a value of the registered type `type_path` (a path, an alias or an old name) from `value`, for code
/// that only knows the type by name. The rules are those of [`from_value_with`].
///
/// # Errors
///
/// [`DeserializeError::UnknownType`] if no such type is registered, and the errors of [`from_value_with`].
pub fn from_value_dyn_with(
    registry: &TypeRegistry,
    type_path: &str,
    value: &Value,
    options: &ReadOptions,
) -> DeserializeResult<Loaded<Box<dyn Reflect>>> {
    let registration =
        registry
            .get_by_path(type_path)
            .ok_or_else(|| DeserializeError::UnknownType {
                type_path: type_path.to_owned(),
            })?;
    let (dynamic, report) = run(registry, registration.info(), value, options)?;
    let built = registry.from_reflect(registration.path(), &*dynamic)?;
    Ok(Loaded {
        value: built,
        report,
    })
}

/// Reads a value from an [envelope](crate::envelope) (what [`to_tagged_value`](crate::to_tagged_value)
/// writes) with the default [`ReadOptions`], without the report.
///
/// # Errors
///
/// See [`from_tagged_value_with`].
pub fn from_tagged_value(
    registry: &TypeRegistry,
    value: &Value,
) -> DeserializeResult<Box<dyn Reflect>> {
    from_tagged_value_with(registry, value, &ReadOptions::default()).map(|loaded| loaded.value)
}

/// Reads a value from an [envelope](crate::envelope): the type is the one named by `$type`, found in the
/// registry by path, alias or old name.
///
/// # Errors
///
/// [`DeserializeError::WrongValueKind`] if `value` is not an envelope, and the errors of
/// [`from_value_dyn_with`].
pub fn from_tagged_value_with(
    registry: &TypeRegistry,
    value: &Value,
    options: &ReadOptions,
) -> DeserializeResult<Loaded<Box<dyn Reflect>>> {
    let Some((type_path, data)) = envelope::untag(value) else {
        return Err(DeserializeError::wrong_kind(
            "type-tagged envelope",
            value.kind(),
        ));
    };
    from_value_dyn_with(registry, type_path, data, options)
}

fn unbuildable(info: &TypeInfo) -> DeserializeError {
    DeserializeError::other(format!(
        "a value of type `{}` could not be built from the data",
        info.path()
    ))
}

/// Checks the limits, then builds the dynamic form of the value.
fn run(
    registry: &TypeRegistry,
    info: &'static TypeInfo,
    value: &Value,
    options: &ReadOptions,
) -> DeserializeResult<(Box<dyn Reflect>, LoadReport)> {
    options.limits.check_value(value)?;
    let mut reader = Reader {
        registry,
        strict: options.strict,
        path: Vec::new(),
        report: LoadReport::default(),
    };
    let built = reader.read(value, info)?;
    Ok((built, reader.report))
}

/// One step of the path to the value being read.
#[derive(Clone, Copy)]
enum Segment {
    Field(&'static str),
    Position(usize),
    Index(usize),
    Key(usize),
    MapValue(usize),
    Item(usize),
}

/// The data of a variant, as the value gives it.
#[derive(Clone, Copy)]
enum Payload<'v> {
    Unit,
    Tuple(&'v [Value]),
    Fields(&'v [(String, Value)]),
    /// The payload of the text form `{"Variant": payload}`.
    Tagged(&'v Value),
}

/// The key of a map entry.
enum MapKey<'v> {
    Value(&'v Value),
    Name(&'v str),
}

struct Reader<'a> {
    registry: &'a TypeRegistry,
    strict: bool,
    path: Vec<Segment>,
    report: LoadReport,
}

impl Reader<'_> {
    /// The path of the value being read, in the text form of a reflection path.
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
    fn fail(&self, err: DeserializeError) -> DeserializeError {
        if self.path.is_empty() {
            err
        } else {
            err.at(self.path_string())
        }
    }

    fn wrong_kind(&self, expected: &'static str, value: &Value) -> DeserializeError {
        self.fail(DeserializeError::wrong_kind(expected, value.kind()))
    }

    fn child(
        &mut self,
        segment: Segment,
        value: &Value,
        info: &'static TypeInfo,
    ) -> DeserializeResult<Box<dyn Reflect>> {
        self.path.push(segment);
        let result = self.read(value, info);
        self.path.pop();
        result
    }

    fn read(
        &mut self,
        value: &Value,
        info: &'static TypeInfo,
    ) -> DeserializeResult<Box<dyn Reflect>> {
        match info {
            TypeInfo::Opaque(_) => self.read_opaque(value, info),
            TypeInfo::Struct(struct_info) => {
                let Some(data) = value.as_struct() else {
                    return Err(self.wrong_kind("struct", value));
                };
                let fields = self.read_fields(struct_info.fields(), data)?;
                let mut dynamic = DynamicStruct::new();
                dynamic.set_represented_type(Some(info));
                for (name, field) in fields {
                    dynamic.insert_boxed(name, field);
                }
                Ok(Box::new(dynamic))
            }
            TypeInfo::TupleStruct(tuple) => {
                let transparent = if is_transparent(info) && tuple.field_len() == 1 {
                    tuple.field_at(0)
                } else {
                    None
                };
                let mut dynamic = DynamicTupleStruct::new();
                dynamic.set_represented_type(Some(info));
                if let Some(field) = transparent {
                    let inner = self.read(value, field.ty().info())?;
                    dynamic.push_boxed(inner);
                } else {
                    let Some(items) = value.as_seq() else {
                        return Err(self.wrong_kind("sequence", value));
                    };
                    for item in self.read_items(items, tuple.fields())? {
                        dynamic.push_boxed(item);
                    }
                }
                Ok(Box::new(dynamic))
            }
            TypeInfo::Tuple(tuple) => {
                let Some(items) = value.as_seq() else {
                    return Err(self.wrong_kind("sequence", value));
                };
                let mut dynamic = DynamicTuple::new();
                dynamic.set_represented_type(Some(info));
                for item in self.read_items(items, tuple.fields())? {
                    dynamic.push_boxed(item);
                }
                Ok(Box::new(dynamic))
            }
            TypeInfo::Enum(enum_info) => self.read_enum(info, enum_info, value),
            TypeInfo::List(list) => self.read_list(info, list, value),
            TypeInfo::Array(array) => {
                let item_info = array.item().info();
                let items = self.read_sequence(value, item_info, Some(array.len()))?;
                let mut dynamic = DynamicArray::from_items(items);
                dynamic.set_represented_type(Some(info));
                Ok(Box::new(dynamic))
            }
            TypeInfo::Map(map) => self.read_map(info, map, value),
            TypeInfo::Set(set) => {
                let Some(items) = value.as_seq() else {
                    return Err(self.wrong_kind("sequence", value));
                };
                let item_info = set.item().info();
                let mut built = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    built.push(self.child(Segment::Item(index), item, item_info)?);
                }
                let mut dynamic = DynamicSet::from_items(built);
                dynamic.set_represented_type(Some(info));
                Ok(Box::new(dynamic))
            }
        }
    }

    fn read_opaque(
        &mut self,
        value: &Value,
        info: &'static TypeInfo,
    ) -> DeserializeResult<Box<dyn Reflect>> {
        let registered = self
            .registry
            .get(info.std_type_id())
            .and_then(|registration| registration.data::<ReflectDecode>());
        if let Some(decode) = registered {
            return decode.decode(value).map_err(|err| self.fail(err));
        }
        match read_builtin(info, value) {
            Some(Ok(built)) => Ok(built),
            Some(Err(err)) => Err(self.fail(err)),
            None => Err(self.fail(DeserializeError::other(format!(
                "no decoder is registered for the opaque type `{}`",
                info.path()
            )))),
        }
    }

    /// The named fields of a struct or of a struct variant, in the order of the description.
    fn read_fields(
        &mut self,
        infos: &'static [FieldInfo],
        data: &[(String, Value)],
    ) -> DeserializeResult<Vec<(&'static str, Box<dyn Reflect>)>> {
        let mut built = Vec::with_capacity(infos.len());
        for field in infos {
            let Some(name) = field.name() else {
                continue;
            };
            let transient = is_transient_field(field);
            let found = data
                .iter()
                .find(|(candidate, _)| field_matches(field, candidate))
                .map(|(_, value)| value);
            match found {
                Some(value) if !transient => {
                    let decoded = self.child(Segment::Field(name), value, field.ty().info())?;
                    built.push((name, decoded));
                    continue;
                }
                Some(_) => {
                    let path = self.path_string();
                    self.report
                        .warnings
                        .push(LoadWarning::IgnoredTransientField {
                            path,
                            field: name.to_owned(),
                        });
                }
                None => {}
            }
            if field.metadata().has_default() {
                // The type's own `from_reflect` fills it.
                continue;
            }
            if transient && let Some(default) = self.default_of(field) {
                built.push((name, default));
                continue;
            }
            return Err(self.fail(DeserializeError::missing_field(name)));
        }
        for (candidate, _) in data {
            if infos.iter().any(|field| field_matches(field, candidate)) {
                continue;
            }
            if self.strict {
                return Err(self.fail(DeserializeError::UnknownField {
                    field: candidate.clone(),
                }));
            }
            let path = self.path_string();
            self.report.warnings.push(LoadWarning::UnknownField {
                path,
                field: candidate.clone(),
            });
        }
        Ok(built)
    }

    /// A default value of the type of a field, from the registry.
    fn default_of(&self, field: &FieldInfo) -> Option<Box<dyn Reflect>> {
        self.registry
            .get(field.ty().std_type_id())
            .and_then(|registration| registration.data::<ReflectDefault>())
            .map(ReflectDefault::create)
    }

    /// The fields of a tuple-like value, from items of exactly their number.
    fn read_items(
        &mut self,
        items: &[Value],
        infos: &'static [FieldInfo],
    ) -> DeserializeResult<Vec<Box<dyn Reflect>>> {
        if items.len() != infos.len() {
            return Err(self.fail(DeserializeError::LengthMismatch {
                expected: infos.len(),
                found: items.len(),
            }));
        }
        if infos.iter().any(is_transient_field) {
            return Err(self.fail(DeserializeError::other(
                "a transient field of a tuple-like value cannot be read",
            )));
        }
        let mut built = Vec::with_capacity(items.len());
        for (index, (item, field)) in items.iter().zip(infos).enumerate() {
            built.push(self.child(Segment::Position(index), item, field.ty().info())?);
        }
        Ok(built)
    }

    /// The items of a list or an array: from a `Seq`, or from `Bytes` if the items are `u8`. `len` is the
    /// length an array needs.
    fn read_sequence(
        &mut self,
        value: &Value,
        item_info: &'static TypeInfo,
        len: Option<usize>,
    ) -> DeserializeResult<Vec<Box<dyn Reflect>>> {
        let normalized = self.bytes_from_text(value, item_info)?;
        let value: &Value = &normalized;
        match value {
            Value::Seq(items) => {
                self.check_len(len, items.len())?;
                let mut built = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    built.push(self.child(Segment::Index(index), item, item_info)?);
                }
                Ok(built)
            }
            Value::Bytes(bytes) if item_info.std_type_id() == TypeId::of::<u8>() => {
                self.check_len(len, bytes.len())?;
                Ok(bytes
                    .iter()
                    .map(|byte| Box::new(*byte) as Box<dyn Reflect>)
                    .collect())
            }
            other => Err(self.wrong_kind("sequence", other)),
        }
    }

    /// A string that holds the bytes of a list or an array of `u8` in Base64 (how the text formats write
    /// bytes) as `Bytes`; any other value is borrowed unchanged.
    fn bytes_from_text<'v>(
        &self,
        value: &'v Value,
        item_info: &'static TypeInfo,
    ) -> DeserializeResult<Cow<'v, Value>> {
        if let Value::String(text) = value
            && item_info.std_type_id() == TypeId::of::<u8>()
        {
            return match crate::base64::decode(text) {
                Ok(bytes) => Ok(Cow::Owned(Value::Bytes(bytes))),
                Err(err) => {
                    Err(self.fail(DeserializeError::other(format!("invalid Base64: {err}"))))
                }
            };
        }
        Ok(Cow::Borrowed(value))
    }

    fn check_len(&self, expected: Option<usize>, found: usize) -> DeserializeResult<()> {
        match expected {
            Some(expected) if expected != found => {
                Err(self.fail(DeserializeError::LengthMismatch { expected, found }))
            }
            _ => Ok(()),
        }
    }

    fn read_list(
        &mut self,
        info: &'static TypeInfo,
        list: &'static ListInfo,
        value: &Value,
    ) -> DeserializeResult<Box<dyn Reflect>> {
        let item_info = list.item().info();
        let normalized = self.bytes_from_text(value, item_info)?;
        let value: &Value = &normalized;
        if let Value::Bytes(bytes) = value
            && info.std_type_id() == TypeId::of::<Vec<u8>>()
        {
            return Ok(Box::new(bytes.clone()));
        }
        let items = self.read_sequence(value, item_info, None)?;
        let mut dynamic = DynamicList::from_items(items);
        dynamic.set_represented_type(Some(info));
        Ok(Box::new(dynamic))
    }

    fn read_map(
        &mut self,
        info: &'static TypeInfo,
        map: &'static MapInfo,
        value: &Value,
    ) -> DeserializeResult<Box<dyn Reflect>> {
        let key_info = map.key_type().info();
        let value_info = map.value_type().info();
        let mut entries: Vec<(MapKey<'_>, &Value)> = Vec::new();
        match value {
            Value::Map(pairs) => {
                entries.extend(pairs.iter().map(|(key, item)| (MapKey::Value(key), item)));
            }
            Value::Struct(fields) => {
                entries.extend(
                    fields
                        .iter()
                        .map(|(name, item)| (MapKey::Name(name.as_str()), item)),
                );
            }
            Value::Seq(items) => {
                for item in items {
                    match item.as_seq() {
                        Some([key, item_value]) => {
                            entries.push((MapKey::Value(key), item_value));
                        }
                        _ => return Err(self.wrong_kind("key-value pair", item)),
                    }
                }
            }
            other => return Err(self.wrong_kind("map", other)),
        }
        let mut built = Vec::with_capacity(entries.len());
        for (index, (key, item)) in entries.into_iter().enumerate() {
            let named_key;
            let key_value = match key {
                MapKey::Value(key_value) => key_value,
                MapKey::Name(name) => {
                    named_key = Value::String(name.to_owned());
                    &named_key
                }
            };
            let decoded_key = self.child(Segment::Key(index), key_value, key_info)?;
            let decoded_value = self.child(Segment::MapValue(index), item, value_info)?;
            built.push((decoded_key, decoded_value));
        }
        let mut dynamic = DynamicMap::from_entries(built);
        dynamic.set_represented_type(Some(info));
        Ok(Box::new(dynamic))
    }

    fn read_enum(
        &mut self,
        info: &'static TypeInfo,
        enum_info: &'static EnumInfo,
        value: &Value,
    ) -> DeserializeResult<Box<dyn Reflect>> {
        if is_option(info) {
            return self.read_option(info, enum_info, value);
        }
        let (name, payload) = match value {
            Value::Enum(variant) => (variant.variant.as_str(), payload_of(&variant.data)),
            Value::String(name) => (name.as_str(), Payload::Unit),
            Value::Struct(fields) if fields.len() == 1 => {
                (fields[0].0.as_str(), Payload::Tagged(&fields[0].1))
            }
            other => return Err(self.wrong_kind("enum", other)),
        };
        let Some(variant) = find_variant(enum_info, name) else {
            return Err(self.fail(DeserializeError::UnknownVariant {
                variant: name.to_owned(),
            }));
        };
        let data = match variant.kind() {
            VariantKind::Unit => match payload {
                Payload::Unit | Payload::Tagged(Value::Null) => DynamicVariant::Unit,
                _ => return Err(self.variant_mismatch(variant, "no data")),
            },
            VariantKind::Tuple => {
                let items: &[Value] = match payload {
                    Payload::Tuple(items) => items,
                    Payload::Tagged(inner) if variant.field_len() == 1 => {
                        std::slice::from_ref(inner)
                    }
                    Payload::Tagged(Value::Seq(items)) => items,
                    _ => return Err(self.variant_mismatch(variant, "unnamed fields")),
                };
                DynamicVariant::Tuple(self.read_items(items, variant.fields())?)
            }
            VariantKind::Struct => {
                let fields: &[(String, Value)] = match payload {
                    Payload::Fields(fields) => fields,
                    Payload::Tagged(Value::Struct(fields)) => fields,
                    _ => return Err(self.variant_mismatch(variant, "named fields")),
                };
                DynamicVariant::Struct(self.read_fields(variant.fields(), fields)?)
            }
        };
        let mut dynamic = DynamicEnum::new(variant.name(), data);
        dynamic.set_index(variant.index());
        dynamic.set_represented_type(Some(info));
        Ok(Box::new(dynamic))
    }

    fn variant_mismatch(&self, variant: &VariantInfo, expected: &str) -> DeserializeError {
        self.fail(DeserializeError::other(format!(
            "the variant `{}` takes {expected}",
            variant.name()
        )))
    }

    /// `Null` is `None`; any other value is the value of `Some`.
    fn read_option(
        &mut self,
        info: &'static TypeInfo,
        enum_info: &'static EnumInfo,
        value: &Value,
    ) -> DeserializeResult<Box<dyn Reflect>> {
        let inner_info = enum_info
            .variant("Some")
            .and_then(|variant| variant.field_at(0))
            .map(|field| field.ty().info());
        let Some(inner_info) = inner_info else {
            return Err(self.fail(DeserializeError::other(
                "an `Option` without a `Some` value",
            )));
        };
        let mut dynamic = if value.is_null() {
            let mut none = DynamicEnum::unit("None");
            none.set_index(enum_info.variant("None").map_or(0, VariantInfo::index));
            none
        } else {
            // `Some(None)` and `Some(())` are written as the variant `Some` with one `Null` item.
            let tagged = tagged_some(value).filter(|_| can_be_null(inner_info));
            let inner = match tagged {
                Some(inner_value) => self.read(inner_value, inner_info)?,
                None => self.read(value, inner_info)?,
            };
            let mut some = DynamicEnum::new("Some", DynamicVariant::Tuple(vec![inner]));
            some.set_index(enum_info.variant("Some").map_or(1, VariantInfo::index));
            some
        };
        dynamic.set_represented_type(Some(info));
        Ok(Box::new(dynamic))
    }
}

fn payload_of(data: &EnumData) -> Payload<'_> {
    match data {
        EnumData::Unit => Payload::Unit,
        EnumData::Tuple(items) => Payload::Tuple(items),
        EnumData::Struct(fields) => Payload::Fields(fields),
    }
}

/// The `Null` inside `Some(Null)`, in the form `to_value` writes it (the variant `Some` with one `Null` item)
/// and in the text form (`{"Some": null}`).
fn tagged_some(value: &Value) -> Option<&Value> {
    match value {
        Value::Enum(variant) => match &variant.data {
            EnumData::Tuple(items)
                if variant.variant == "Some" && items.len() == 1 && items[0].is_null() =>
            {
                Some(&items[0])
            }
            _ => None,
        },
        Value::Struct(fields) => match fields.as_slice() {
            [(name, inner)] if name.as_str() == "Some" && inner.is_null() => Some(inner),
            _ => None,
        },
        _ => None,
    }
}

fn find_variant(info: &'static EnumInfo, name: &str) -> Option<&'static VariantInfo> {
    info.variants()
        .iter()
        .find(|variant| variant.name() == name || variant.aliases().contains(&name))
}

fn field_matches(field: &FieldInfo, name: &str) -> bool {
    field.name() == Some(name) || field.aliases().contains(&name)
}

/// Whether a field is left out of the data: the field or its type is `transient`.
fn is_transient_field(field: &FieldInfo) -> bool {
    field.metadata().is_transient() || field.ty().info().metadata().is_transient()
}

/// `Option<T>`: read from `Null` or the value.
fn is_option(info: &TypeInfo) -> bool {
    info.as_enum().is_some() && info.path().starts_with("Option<")
}

/// `Box<T>` and `Arc<T>`: read from the inner value.
fn is_transparent(info: &TypeInfo) -> bool {
    let path = info.path();
    path.starts_with("Box<") || path.starts_with("Arc<")
}

/// Whether a value of the type can be written as `Null`: an `Option` or `()`.
fn can_be_null(info: &TypeInfo) -> bool {
    is_option(info) || info.std_type_id() == TypeId::of::<()>()
}

fn out_of_range(value: String, target: &'static str) -> DeserializeError {
    DeserializeError::OutOfRange { value, target }
}

fn read_unsigned<T: TryFrom<u128>>(value: &Value, target: &'static str) -> DeserializeResult<T> {
    if let Some(number) = value.as_u128() {
        return T::try_from(number).map_err(|_| out_of_range(number.to_string(), target));
    }
    match value.as_i128() {
        Some(number) => Err(out_of_range(number.to_string(), target)),
        None => Err(DeserializeError::wrong_kind("integer", value.kind())),
    }
}

fn read_signed<T: TryFrom<i128>>(value: &Value, target: &'static str) -> DeserializeResult<T> {
    if let Some(number) = value.as_i128() {
        return T::try_from(number).map_err(|_| out_of_range(number.to_string(), target));
    }
    match value.as_u128() {
        Some(number) => Err(out_of_range(number.to_string(), target)),
        None => Err(DeserializeError::wrong_kind("integer", value.kind())),
    }
}

/// A float, or an integer as a float.
fn read_float(value: &Value) -> DeserializeResult<f64> {
    if let Some(number) = value.as_f64() {
        return Ok(number);
    }
    if let Some(number) = value.as_i128() {
        return Ok(number as f64);
    }
    if let Some(number) = value.as_u128() {
        return Ok(number as f64);
    }
    // How the text formats write `NaN` and the infinities.
    match value.as_str() {
        Some("NaN") => return Ok(f64::NAN),
        Some("Infinity") => return Ok(f64::INFINITY),
        Some("-Infinity") => return Ok(f64::NEG_INFINITY),
        _ => {}
    }
    Err(DeserializeError::wrong_kind("number", value.kind()))
}

fn read_str(value: &Value) -> DeserializeResult<&str> {
    value
        .as_str()
        .ok_or_else(|| DeserializeError::wrong_kind("string", value.kind()))
}

/// Reads an integer type: `read_unsigned` or `read_signed` of every type.
macro_rules! integers {
    ($id:expr, $value:expr, $read:ident; $($ty:ty),+ $(,)?) => {
        $(
            if $id == TypeId::of::<$ty>() {
                return Some(
                    $read::<$ty>($value, stringify!($ty)).map(|n| Box::new(n) as Box<dyn Reflect>),
                );
            }
        )+
    };
}

/// The built-in decoding of the opaque standard types, the counterpart of the built-in encoding of the
/// writer; `None` if the type is not one of them.
fn read_builtin(
    info: &'static TypeInfo,
    value: &Value,
) -> Option<DeserializeResult<Box<dyn Reflect>>> {
    let id = info.std_type_id();
    integers!(id, value, read_unsigned; u8, u16, u32, u64, u128, usize);
    integers!(id, value, read_signed; i8, i16, i32, i64, i128, isize);
    if id == TypeId::of::<f32>() {
        return Some(read_float(value).map(|n| Box::new(n as f32) as Box<dyn Reflect>));
    }
    if id == TypeId::of::<f64>() {
        return Some(read_float(value).map(|n| Box::new(n) as Box<dyn Reflect>));
    }
    if id == TypeId::of::<bool>() {
        return Some(match value {
            Value::Bool(flag) => Ok(Box::new(*flag) as Box<dyn Reflect>),
            other => Err(DeserializeError::wrong_kind("bool", other.kind())),
        });
    }
    if id == TypeId::of::<()>() {
        return Some(match value {
            Value::Null => Ok(Box::new(()) as Box<dyn Reflect>),
            other => Err(DeserializeError::wrong_kind("null", other.kind())),
        });
    }
    if id == TypeId::of::<char>() {
        return Some(read_str(value).and_then(|text| {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(letter), None) => Ok(Box::new(letter) as Box<dyn Reflect>),
                _ => Err(out_of_range(text.to_owned(), "char")),
            }
        }));
    }
    if id == TypeId::of::<String>() {
        return Some(read_str(value).map(|text| Box::new(text.to_owned()) as Box<dyn Reflect>));
    }
    if id == TypeId::of::<Cow<'static, str>>() {
        return Some(read_str(value).map(|text| {
            Box::new(Cow::<'static, str>::Owned(text.to_owned())) as Box<dyn Reflect>
        }));
    }
    if id == TypeId::of::<PathBuf>() {
        return Some(read_str(value).map(|text| Box::new(PathBuf::from(text)) as Box<dyn Reflect>));
    }
    if id == TypeId::of::<ccore::id::UuidId>() {
        return Some(read_str(value).and_then(|text| {
            ccore::__private::Uuid::parse_str(text)
                .map(|uuid| Box::new(ccore::id::UuidId::from_uuid(uuid)) as Box<dyn Reflect>)
                .map_err(|_| DeserializeError::other(format!("invalid UUID `{text}`")))
        }));
    }
    if id == TypeId::of::<ccore::types::ByteSize>() {
        return Some(
            read_unsigned::<u64>(value, "u64").map(|bytes| {
                Box::new(ccore::types::ByteSize::from_bytes(bytes)) as Box<dyn Reflect>
            }),
        );
    }
    if id == TypeId::of::<ccore::types::FrameNumber>() {
        return Some(
            read_unsigned::<u64>(value, "u64")
                .map(|frame| Box::new(ccore::types::FrameNumber::new(frame)) as Box<dyn Reflect>),
        );
    }
    if id == TypeId::of::<ccore::types::Timestamp>() {
        return Some(read_unsigned::<u64>(value, "u64").map(|millis| {
            Box::new(ccore::types::Timestamp::from_millis(millis)) as Box<dyn Reflect>
        }));
    }
    #[cfg(feature = "math")]
    {
        if id == TypeId::of::<math::F16>() {
            return Some(
                read_float(value)
                    .map(|number| Box::new(math::F16::from_f32(number as f32)) as Box<dyn Reflect>),
            );
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_are_checked_against_their_type() {
        assert_eq!(read_unsigned::<u8>(&Value::UInt(255), "u8").unwrap(), 255);
        assert!(matches!(
            read_unsigned::<u8>(&Value::UInt(256), "u8"),
            Err(DeserializeError::OutOfRange { .. })
        ));
        assert!(matches!(
            read_unsigned::<u8>(&Value::Int(-1), "u8"),
            Err(DeserializeError::OutOfRange { .. })
        ));
        assert_eq!(read_signed::<i8>(&Value::Int(-128), "i8").unwrap(), -128);
        assert!(matches!(
            read_signed::<i8>(&Value::UInt(200), "i8"),
            Err(DeserializeError::OutOfRange { .. })
        ));
        assert_eq!(
            read_signed::<i128>(&Value::Int128(i128::MIN), "i128").unwrap(),
            i128::MIN
        );
        assert!(matches!(
            read_signed::<i128>(&Value::UInt128(u128::MAX), "i128"),
            Err(DeserializeError::OutOfRange { .. })
        ));
        assert_eq!(
            read_unsigned::<u128>(&Value::UInt128(u128::MAX), "u128").unwrap(),
            u128::MAX
        );
        assert!(matches!(
            read_unsigned::<u32>(&Value::from("1"), "u32"),
            Err(DeserializeError::WrongValueKind { .. })
        ));
        assert!(matches!(
            read_signed::<i32>(&Value::F64(1.0), "i32"),
            Err(DeserializeError::WrongValueKind { .. })
        ));
    }

    #[test]
    fn floats_are_read_from_floats_and_integers() {
        assert_eq!(read_float(&Value::F32(0.5)).unwrap(), 0.5);
        assert_eq!(read_float(&Value::F64(0.25)).unwrap(), 0.25);
        assert_eq!(read_float(&Value::Int(-2)).unwrap(), -2.0);
        assert_eq!(read_float(&Value::UInt(3)).unwrap(), 3.0);
        assert!(read_float(&Value::from("1.0")).is_err());
    }

    #[test]
    fn warnings_read_well() {
        let at_root = LoadWarning::UnknownField {
            path: String::new(),
            field: "x".to_string(),
        };
        assert_eq!(at_root.to_string(), "unknown field `x` was ignored");
        let inside = LoadWarning::IgnoredTransientField {
            path: "a.b".to_string(),
            field: "cache".to_string(),
        };
        assert_eq!(
            inside.to_string(),
            "a.b: transient field `cache` was in the data and was ignored"
        );
    }

    #[test]
    fn options_are_chainable() {
        let options = ReadOptions::default()
            .with_strict(true)
            .with_limits(Limits::DEFAULT.with_max_depth(5));
        assert!(options.strict);
        assert_eq!(options.limits.max_depth, 5);
        assert!(!ReadOptions::default().strict);
    }

    #[test]
    fn a_clean_report_has_no_warnings() {
        assert!(LoadReport::default().is_clean());
        let report = LoadReport {
            warnings: vec![LoadWarning::UnknownField {
                path: String::new(),
                field: "x".to_string(),
            }],
        };
        assert!(!report.is_clean());
    }
}
