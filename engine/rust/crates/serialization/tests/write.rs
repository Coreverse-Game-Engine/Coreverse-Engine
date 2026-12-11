//! S2 tests: writing reflected values as `Value`s.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use ccore::id::{GenerationId, UuidId};
use ccore::types::{ByteSize, FrameNumber, Timestamp};
use reflection::{Reflect, TypeRegistry, Typed};
use serialization::envelope::{TYPE_FIELD, untag};
use serialization::{
    EnumValue, LimitKind, Limits, ReflectEncode, SerializeError, Value, WriteOptions,
    to_tagged_value, to_value, to_value_with,
};

#[derive(Reflect)]
struct Stats {
    health: u32,
    mana: u32,
}

#[derive(Reflect)]
enum Shape {
    Dot,
    Circle(f32),
    Rect { w: f32, h: f32 },
}

#[derive(Reflect)]
struct Player {
    name: String,
    stats: Stats,
    items: Vec<String>,
    pos: (f32, f32),
    tag: Option<u8>,
    scores: BTreeMap<String, u32>,
    shape: Shape,
    blob: Vec<u8>,
    boxed: Box<u16>,
    shared: Arc<String>,
}

fn player() -> Player {
    Player {
        name: "Ada".to_string(),
        stats: Stats {
            health: 10,
            mana: 5,
        },
        items: vec!["axe".to_string(), "bow".to_string()],
        pos: (1.0, 2.0),
        tag: Some(7),
        scores: BTreeMap::from([("a".to_string(), 1)]),
        shape: Shape::Rect { w: 1.5, h: 2.5 },
        blob: vec![1, 2, 3],
        boxed: Box::new(9),
        shared: Arc::new("s".to_string()),
    }
}

fn text(value: &str) -> Value {
    Value::String(value.to_string())
}

#[test]
fn a_struct_is_written_with_its_fields_in_order() {
    let registry = TypeRegistry::new();
    let value = to_value(
        &registry,
        &Stats {
            health: 10,
            mana: 5,
        },
    )
    .unwrap();
    assert_eq!(
        value,
        Value::Struct(vec![
            ("health".to_string(), Value::UInt(10)),
            ("mana".to_string(), Value::UInt(5)),
        ])
    );
}

#[test]
fn every_kind_is_written_inside_a_player() {
    let registry = TypeRegistry::new();
    let value = to_value(&registry, &player()).unwrap();

    assert_eq!(value.get("name"), Some(&text("Ada")));
    assert_eq!(
        value.get("stats").and_then(|s| s.get("mana")),
        Some(&Value::UInt(5))
    );
    assert_eq!(
        value.get("items"),
        Some(&Value::Seq(vec![text("axe"), text("bow")]))
    );
    assert_eq!(
        value.get("pos"),
        Some(&Value::Seq(vec![Value::F32(1.0), Value::F32(2.0)]))
    );
    assert_eq!(value.get("tag"), Some(&Value::UInt(7)));
    assert_eq!(
        value.get("scores"),
        Some(&Value::Map(vec![(text("a"), Value::UInt(1))]))
    );
    assert_eq!(
        value.get("shape"),
        Some(&Value::from(EnumValue::structure(
            "Rect",
            vec![
                ("w".to_string(), Value::F32(1.5)),
                ("h".to_string(), Value::F32(2.5)),
            ]
        )))
    );
    assert_eq!(value.get("blob"), Some(&Value::Bytes(vec![1, 2, 3])));
    assert_eq!(value.get("boxed"), Some(&Value::UInt(9)));
    assert_eq!(value.get("shared"), Some(&text("s")));
}

#[test]
fn enum_variants_keep_their_shape() {
    let registry = TypeRegistry::new();
    assert_eq!(
        to_value(&registry, &Shape::Dot).unwrap(),
        Value::from(EnumValue::unit("Dot"))
    );
    assert_eq!(
        to_value(&registry, &Shape::Circle(0.5)).unwrap(),
        Value::from(EnumValue::tuple("Circle", vec![Value::F32(0.5)]))
    );
}

#[derive(Reflect)]
struct Maybe {
    inner: Option<Option<u8>>,
}

#[test]
fn nested_options_stay_different() {
    let registry = TypeRegistry::new();
    let write = |inner| to_value(&registry, &Maybe { inner }).unwrap();
    assert_eq!(write(None).get("inner"), Some(&Value::Null));
    assert_eq!(
        write(Some(None)).get("inner"),
        Some(&Value::from(EnumValue::tuple("Some", vec![Value::Null])))
    );
    assert_eq!(write(Some(Some(3))).get("inner"), Some(&Value::UInt(3)));
}

#[derive(Reflect)]
#[reflect(transient)]
struct Scratch {
    value: u8,
}

#[derive(Reflect)]
struct WithTransients {
    kept: u8,
    #[reflect(transient)]
    cache: u32,
    scratch: Scratch,
}

#[test]
fn transient_fields_and_types_are_left_out() {
    let registry = TypeRegistry::new();
    let data = WithTransients {
        kept: 1,
        cache: 99,
        scratch: Scratch { value: 2 },
    };
    let value = to_value(&registry, &data).unwrap();
    assert_eq!(
        value,
        Value::Struct(vec![("kept".to_string(), Value::UInt(1))])
    );
}

#[test]
fn a_transient_root_cannot_be_saved() {
    let registry = TypeRegistry::new();
    let err = to_value(&registry, &Scratch { value: 1 }).unwrap_err();
    assert!(matches!(err, SerializeError::NotPersistable { .. }));
}

#[derive(Reflect)]
struct Pair(u8, #[reflect(transient)] u8);

#[derive(Reflect)]
struct HoldsPair {
    pair: Pair,
}

#[test]
fn a_transient_field_of_a_tuple_struct_is_an_error_with_a_path() {
    let registry = TypeRegistry::new();
    let err = to_value(&registry, &HoldsPair { pair: Pair(1, 2) }).unwrap_err();
    assert_eq!(err.path(), Some("pair"));
    assert!(matches!(
        err.without_path(),
        SerializeError::Unsupported { .. }
    ));
}

#[derive(Reflect)]
struct Collections {
    hash: HashMap<String, u32>,
    set: HashSet<u32>,
    ordered: BTreeMap<u8, bool>,
    array: [u8; 3],
    wide: Vec<u16>,
}

#[test]
fn unordered_collections_are_written_in_a_fixed_order() {
    let registry = TypeRegistry::new();
    let data = Collections {
        hash: HashMap::from([
            ("b".to_string(), 2),
            ("c".to_string(), 3),
            ("a".to_string(), 1),
        ]),
        set: HashSet::from([30, 10, 20]),
        ordered: BTreeMap::from([(2, true), (1, false)]),
        array: [7, 8, 9],
        wide: vec![1, 2],
    };
    let value = to_value(&registry, &data).unwrap();
    assert_eq!(
        value.get("hash"),
        Some(&Value::Map(vec![
            (text("a"), Value::UInt(1)),
            (text("b"), Value::UInt(2)),
            (text("c"), Value::UInt(3)),
        ]))
    );
    assert_eq!(
        value.get("set"),
        Some(&Value::Seq(vec![
            Value::UInt(10),
            Value::UInt(20),
            Value::UInt(30)
        ]))
    );
    assert_eq!(
        value.get("ordered"),
        Some(&Value::Map(vec![
            (Value::UInt(1), Value::Bool(false)),
            (Value::UInt(2), Value::Bool(true)),
        ]))
    );
    assert_eq!(value.get("array"), Some(&Value::Bytes(vec![7, 8, 9])));
    assert_eq!(
        value.get("wide"),
        Some(&Value::Seq(vec![Value::UInt(1), Value::UInt(2)]))
    );
}

#[derive(Reflect)]
struct Scalars {
    flag: bool,
    small: i8,
    big: u128,
    wide: i128,
    size: usize,
    delta: isize,
    ratio: f32,
    precise: f64,
    letter: char,
    nothing: (),
    path: PathBuf,
    cow: Cow<'static, str>,
    id: UuidId,
    bytes: ByteSize,
    frame: FrameNumber,
    time: Timestamp,
}

#[test]
fn the_standard_opaque_types_are_built_in() {
    let registry = TypeRegistry::new();
    let data = Scalars {
        flag: true,
        small: -3,
        big: u128::MAX,
        wide: i128::MIN,
        size: 12,
        delta: -12,
        ratio: 0.5,
        precise: 0.25,
        letter: 'x',
        nothing: (),
        path: PathBuf::from("assets/a.png"),
        cow: Cow::Borrowed("cow"),
        id: UuidId::nil(),
        bytes: ByteSize::from_kib(1),
        frame: FrameNumber::new(5),
        time: Timestamp::from_millis(9),
    };
    let value = to_value(&registry, &data).unwrap();
    assert_eq!(value.get("flag"), Some(&Value::Bool(true)));
    assert_eq!(value.get("small"), Some(&Value::Int(-3)));
    assert_eq!(value.get("big"), Some(&Value::UInt128(u128::MAX)));
    assert_eq!(value.get("wide"), Some(&Value::Int128(i128::MIN)));
    assert_eq!(value.get("size"), Some(&Value::UInt(12)));
    assert_eq!(value.get("delta"), Some(&Value::Int(-12)));
    assert_eq!(value.get("ratio"), Some(&Value::F32(0.5)));
    assert_eq!(value.get("precise"), Some(&Value::F64(0.25)));
    assert_eq!(value.get("letter"), Some(&text("x")));
    assert_eq!(value.get("nothing"), Some(&Value::Null));
    assert_eq!(value.get("path"), Some(&text("assets/a.png")));
    assert_eq!(value.get("cow"), Some(&text("cow")));
    assert_eq!(
        value.get("id"),
        Some(&text("00000000-0000-0000-0000-000000000000"))
    );
    assert_eq!(value.get("bytes"), Some(&Value::UInt(1024)));
    assert_eq!(value.get("frame"), Some(&Value::UInt(5)));
    assert_eq!(value.get("time"), Some(&Value::UInt(9)));
}

#[derive(Reflect)]
struct HoldsRuntimeId {
    id: GenerationId,
}

#[test]
fn runtime_ids_are_not_persistable() {
    let registry = TypeRegistry::new();
    let err = to_value(
        &registry,
        &HoldsRuntimeId {
            id: GenerationId::new(1, 1),
        },
    )
    .unwrap_err();
    assert_eq!(err.path(), Some("id"));
    assert!(matches!(
        err.without_path(),
        SerializeError::NotPersistable { .. }
    ));
}

#[test]
fn a_registered_encoder_wins_over_the_built_in_one() {
    let mut registry = TypeRegistry::new();
    registry
        .add_type_data::<u8, ReflectEncode>(ReflectEncode::new::<u8>(|v| {
            Ok(Value::String(format!("{v:#04x}")))
        }))
        .unwrap();
    let value = to_value(&registry, &Stats { health: 1, mana: 2 }).unwrap();
    // `u32` still uses the built-in encoding.
    assert_eq!(value.get("health"), Some(&Value::UInt(1)));
    let value = to_value(&registry, &Pair(7, 0).0).unwrap();
    assert_eq!(value, text("0x07"));
}

#[test]
fn a_tagged_value_names_its_type() {
    let mut registry = TypeRegistry::new();
    registry.register::<Stats>().unwrap();
    let value = to_tagged_value(&registry, &Stats { health: 1, mana: 2 }).unwrap();
    let (path, data) = untag(&value).expect("an envelope");
    assert_eq!(path, Stats::static_type_info().path());
    assert_eq!(data.get("mana"), Some(&Value::UInt(2)));
    assert!(value.get(TYPE_FIELD).is_some());
}

#[test]
fn a_tagged_value_needs_a_registered_type() {
    let registry = TypeRegistry::new();
    let err = to_tagged_value(&registry, &Stats { health: 1, mana: 2 }).unwrap_err();
    assert!(matches!(err, SerializeError::UnregisteredType { .. }));
}

fn options(limits: Limits) -> WriteOptions {
    WriteOptions::default().with_limits(limits)
}

fn limit_kind(err: &SerializeError) -> Option<LimitKind> {
    match err.without_path() {
        SerializeError::Limit(limit) => Some(limit.kind),
        _ => None,
    }
}

#[test]
fn data_that_is_too_deep_is_refused() {
    let registry = TypeRegistry::new();
    let data: Vec<Vec<Vec<u32>>> = vec![vec![vec![1]]];
    let ok = options(Limits::DEFAULT.with_max_depth(4));
    assert!(to_value_with(&registry, &data, &ok).is_ok());
    let tight = options(Limits::DEFAULT.with_max_depth(3));
    let err = to_value_with(&registry, &data, &tight).unwrap_err();
    assert_eq!(limit_kind(&err), Some(LimitKind::Depth));
    assert_eq!(err.path(), Some("[0][0][0]"));
}

#[test]
fn a_collection_that_is_too_long_is_refused() {
    let registry = TypeRegistry::new();
    let data: Vec<u32> = vec![1, 2, 3];
    let tight = options(Limits::DEFAULT.with_max_collection_len(2));
    let err = to_value_with(&registry, &data, &tight).unwrap_err();
    assert_eq!(limit_kind(&err), Some(LimitKind::CollectionLen));
}

#[test]
fn a_string_or_blob_that_is_too_long_is_refused() {
    let registry = TypeRegistry::new();
    let tight = options(Limits::DEFAULT.with_max_blob_len(3));
    let err = to_value_with(&registry, &"abcd".to_string(), &tight).unwrap_err();
    assert_eq!(limit_kind(&err), Some(LimitKind::BlobLen));
    let err = to_value_with(&registry, &vec![0_u8; 4], &tight).unwrap_err();
    assert_eq!(limit_kind(&err), Some(LimitKind::BlobLen));
    assert!(to_value_with(&registry, &vec![0_u8; 3], &tight).is_ok());
}

#[test]
fn data_with_too_many_values_is_refused() {
    let registry = TypeRegistry::new();
    let data: Vec<u32> = vec![1, 2, 3];
    let ok = options(Limits::DEFAULT.with_max_total_nodes(4));
    assert!(to_value_with(&registry, &data, &ok).is_ok());
    let tight = options(Limits::DEFAULT.with_max_total_nodes(3));
    let err = to_value_with(&registry, &data, &tight).unwrap_err();
    assert_eq!(limit_kind(&err), Some(LimitKind::TotalNodes));
}

#[test]
fn the_written_value_stays_within_the_default_limits() {
    let registry = TypeRegistry::new();
    let value = to_value(&registry, &player()).unwrap();
    assert!(Limits::DEFAULT.check_value(&value).is_ok());
}
