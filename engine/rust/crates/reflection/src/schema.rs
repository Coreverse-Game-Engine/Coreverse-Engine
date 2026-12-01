//! Exporting what a registry knows: a readable text dump and a JSON schema.
//!
//! Both are ordered by the path of the type and keep the order of fields and variants, so the same registry gives
//! the same output every time (the files can be compared or committed).

use crate::info::{FieldInfo, TypeInfo, TypeRef, VariantInfo, VariantKind};
use crate::json::Json;
use crate::metadata::Metadata;
use crate::reflect::ReflectKind;
use crate::registry::{TypeRegistration, TypeRegistry};

/// The version of the JSON layout written by [`TypeRegistry::to_json`].
const SCHEMA_VERSION: u64 = 1;

/// The name of a kind in the JSON schema (stable, lower case with underscores).
fn kind_name(kind: ReflectKind) -> &'static str {
    match kind {
        ReflectKind::Struct => "struct",
        ReflectKind::TupleStruct => "tuple_struct",
        ReflectKind::Tuple => "tuple",
        ReflectKind::Enum => "enum",
        ReflectKind::List => "list",
        ReflectKind::Array => "array",
        ReflectKind::Map => "map",
        ReflectKind::Set => "set",
        ReflectKind::Opaque => "opaque",
    }
}

fn path_of(ty: TypeRef) -> String {
    ty.info().path().to_string()
}

fn field_label(field: &FieldInfo) -> String {
    match field.name() {
        Some(name) => name.to_string(),
        None => field.index().to_string(),
    }
}

// ---- text -----------------------------------------------------------------------------------------------------

/// What the metadata says, as short pieces of text (empty if it says nothing).
fn metadata_notes(metadata: &Metadata) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(tooltip) = metadata.tooltip() {
        notes.push(format!("tooltip {tooltip:?}"));
    }
    if let Some(category) = metadata.category() {
        notes.push(format!("category {category:?}"));
    }
    if let Some(range) = metadata.range() {
        notes.push(format!("range {}..{}", range.min, range.max));
    }
    for (name, set) in [
        ("readonly", metadata.is_readonly()),
        ("hidden", metadata.is_hidden()),
        ("transient", metadata.is_transient()),
        ("default", metadata.has_default()),
    ] {
        if set {
            notes.push(name.to_string());
        }
    }
    if metadata.docs().is_some() {
        notes.push("docs".to_string());
    }
    if metadata.custom_len() > 0 {
        notes.push(format!("custom {}", metadata.custom_len()));
    }
    notes
}

/// ` [alias a, alias b, tooltip "x"]`, or nothing.
fn notes_suffix(aliases: &[&str], metadata: &Metadata) -> String {
    let mut notes: Vec<String> = aliases
        .iter()
        .map(|alias| format!("alias {alias}"))
        .collect();
    notes.extend(metadata_notes(metadata));
    if notes.is_empty() {
        String::new()
    } else {
        format!(" [{}]", notes.join(", "))
    }
}

fn dump_fields(out: &mut String, fields: &[FieldInfo], indent: &str) {
    for field in fields {
        out.push_str(&format!(
            "{indent}field {}: {}{}\n",
            field_label(field),
            path_of(field.ty()),
            notes_suffix(field.aliases(), field.metadata())
        ));
    }
}

fn dump_variant(out: &mut String, variant: &VariantInfo) {
    out.push_str(&format!(
        "  variant {}{}\n",
        variant.name(),
        notes_suffix(variant.aliases(), variant.metadata())
    ));
    dump_fields(out, variant.fields(), "    ");
}

fn dump_type(out: &mut String, registration: &TypeRegistration) {
    let info = registration.info();
    out.push_str(&format!(
        "\n{} ({}, id {:#018x})\n",
        info.path(),
        info.kind(),
        info.id()
    ));
    let notes = notes_suffix(info.aliases(), info.metadata());
    if !notes.is_empty() {
        out.push_str(&format!("  type{notes}\n"));
    }
    match info {
        TypeInfo::Struct(info) => dump_fields(out, info.fields(), "  "),
        TypeInfo::TupleStruct(info) => dump_fields(out, info.fields(), "  "),
        TypeInfo::Tuple(info) => dump_fields(out, info.fields(), "  "),
        TypeInfo::Enum(info) => {
            for variant in info.variants() {
                dump_variant(out, variant);
            }
        }
        TypeInfo::List(info) => out.push_str(&format!("  item: {}\n", path_of(info.item()))),
        TypeInfo::Array(info) => out.push_str(&format!(
            "  item: {}, len {}\n",
            path_of(info.item()),
            info.len()
        )),
        TypeInfo::Map(info) => {
            out.push_str(&format!("  key: {}\n", path_of(info.key_type())));
            out.push_str(&format!("  value: {}\n", path_of(info.value_type())));
        }
        TypeInfo::Set(info) => out.push_str(&format!("  item: {}\n", path_of(info.item()))),
        TypeInfo::Opaque(_) => {}
    }
    if registration.data_len() > 0 {
        out.push_str(&format!("  type data: {}\n", registration.data_len()));
    }
}

// ---- JSON -----------------------------------------------------------------------------------------------------

fn string_array(names: &[&str]) -> Json {
    Json::Array(
        names
            .iter()
            .map(|name| Json::Str((*name).to_string()))
            .collect(),
    )
}

/// The metadata as an object with only the parts that are set; `None` if none is.
fn metadata_json(metadata: &Metadata) -> Option<Json> {
    let mut members: Vec<(&'static str, Json)> = Vec::new();
    if let Some(docs) = metadata.docs() {
        members.push(("docs", Json::Str(docs.to_string())));
    }
    if let Some(tooltip) = metadata.tooltip() {
        members.push(("tooltip", Json::Str(tooltip.to_string())));
    }
    if let Some(category) = metadata.category() {
        members.push(("category", Json::Str(category.to_string())));
    }
    if let Some(range) = metadata.range() {
        members.push((
            "range",
            Json::Object(vec![
                ("min", Json::Number(range.min)),
                ("max", Json::Number(range.max)),
            ]),
        ));
    }
    for (name, set) in [
        ("readonly", metadata.is_readonly()),
        ("hidden", metadata.is_hidden()),
        ("transient", metadata.is_transient()),
        ("default", metadata.has_default()),
    ] {
        if set {
            members.push((name, Json::Bool(true)));
        }
    }
    if members.is_empty() {
        None
    } else {
        Some(Json::Object(members))
    }
}

fn field_json(field: &FieldInfo) -> Json {
    let mut members: Vec<(&'static str, Json)> = vec![
        (
            "name",
            field
                .name()
                .map_or(Json::Null, |name| Json::Str(name.to_string())),
        ),
        ("index", Json::Int(field.index() as u64)),
        ("type", Json::Str(path_of(field.ty()))),
        ("aliases", string_array(field.aliases())),
    ];
    if let Some(metadata) = metadata_json(field.metadata()) {
        members.push(("metadata", metadata));
    }
    Json::Object(members)
}

fn fields_json(fields: &[FieldInfo]) -> Json {
    Json::Array(fields.iter().map(field_json).collect())
}

fn variant_json(variant: &VariantInfo) -> Json {
    let kind = match variant.kind() {
        VariantKind::Unit => "unit",
        VariantKind::Tuple => "tuple",
        VariantKind::Struct => "struct",
    };
    let mut members: Vec<(&'static str, Json)> = vec![
        ("name", Json::Str(variant.name().to_string())),
        ("index", Json::Int(variant.index() as u64)),
        ("kind", Json::Str(kind.to_string())),
        ("aliases", string_array(variant.aliases())),
    ];
    if let Some(metadata) = metadata_json(variant.metadata()) {
        members.push(("metadata", metadata));
    }
    members.push(("fields", fields_json(variant.fields())));
    Json::Object(members)
}

fn type_json(registration: &TypeRegistration) -> Json {
    let info = registration.info();
    let mut members: Vec<(&'static str, Json)> = vec![
        ("path", Json::Str(info.path().to_string())),
        ("id", Json::Str(format!("{:#018x}", info.id()))),
        ("kind", Json::Str(kind_name(info.kind()).to_string())),
        ("aliases", string_array(info.aliases())),
    ];
    if let Some(metadata) = metadata_json(info.metadata()) {
        members.push(("metadata", metadata));
    }
    match info {
        TypeInfo::Struct(info) => members.push(("fields", fields_json(info.fields()))),
        TypeInfo::TupleStruct(info) => members.push(("fields", fields_json(info.fields()))),
        TypeInfo::Tuple(info) => members.push(("fields", fields_json(info.fields()))),
        TypeInfo::Enum(info) => members.push((
            "variants",
            Json::Array(info.variants().iter().map(variant_json).collect()),
        )),
        TypeInfo::List(info) => members.push(("item", Json::Str(path_of(info.item())))),
        TypeInfo::Array(info) => {
            members.push(("item", Json::Str(path_of(info.item()))));
            members.push(("len", Json::Int(info.len() as u64)));
        }
        TypeInfo::Map(info) => {
            members.push(("key", Json::Str(path_of(info.key_type()))));
            members.push(("value", Json::Str(path_of(info.value_type()))));
        }
        TypeInfo::Set(info) => members.push(("item", Json::Str(path_of(info.item())))),
        TypeInfo::Opaque(_) => {}
    }
    Json::Object(members)
}

impl TypeRegistry {
    /// A readable description of every registered type, ordered by path: the kind, the hash, aliases and metadata,
    /// the fields (name and type), the variants, the item, key or value types, and how many kinds of type data the
    /// type has. Meant for logs and for looking at a registry; the format may change, use
    /// [`to_json`](TypeRegistry::to_json) for something a program reads.
    ///
    /// ```
    /// use reflection::{Reflect, TypeRegistry};
    ///
    /// #[derive(Reflect)]
    /// #[reflect(name = "game::Player")]
    /// struct Player {
    ///     #[reflect(range(min = 0, max = 100))]
    ///     health: u32,
    /// }
    ///
    /// let mut registry = TypeRegistry::new();
    /// registry.register::<Player>().unwrap();
    /// let text = registry.dump();
    /// assert!(text.contains("game::Player (struct"));
    /// assert!(text.contains("field health: u32 [range 0..100]"));
    /// ```
    pub fn dump(&self) -> String {
        let registrations = self.sorted();
        let mut out = format!("type registry: {} types\n", registrations.len());
        for registration in registrations {
            dump_type(&mut out, registration);
        }
        out
    }

    /// The registry as a JSON document, for tools that are not written in Rust (an editor, a build script).
    ///
    /// The layout (`version` 1): an object with `format` (`"coreverse-reflection-schema"`), `version` and `types`,
    /// an array ordered by path. A type has `path`, `id` (the hash of the path as a hex string, because a 64-bit
    /// number does not survive a JSON reader that uses `f64`), `kind` (`struct`, `tuple_struct`, `tuple`, `enum`,
    /// `list`, `array`, `map`, `set`, `opaque`), `aliases`, `metadata` (only if something is set: `docs`,
    /// `tooltip`, `category`, `range` with `min` and `max`, and the flags `readonly`, `hidden`, `transient`,
    /// `default`) and, by kind, `fields` (each with `name` or `null`, `index`, `type` as a path, `aliases` and
    /// `metadata`), `variants` (`name`, `index`, `kind` of `unit`, `tuple` or `struct`, `aliases`, `metadata`,
    /// `fields`), `item`, `item` and `len`, or `key` and `value`. Types are referred to by their path.
    /// Typed custom attributes are Rust values and are not exported. A range bound that is not finite is `null`.
    pub fn to_json(&self) -> String {
        let types: Vec<Json> = self.sorted().into_iter().map(type_json).collect();
        Json::Object(vec![
            (
                "format",
                Json::Str("coreverse-reflection-schema".to_string()),
            ),
            ("version", Json::Int(SCHEMA_VERSION)),
            ("types", Json::Array(types)),
        ])
        .to_pretty_string()
    }
}
