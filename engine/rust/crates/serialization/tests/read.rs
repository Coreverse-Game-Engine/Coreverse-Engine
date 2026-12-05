//! S3 tests: reading reflected values from `Value`s.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Arc;

use ccore::id::UuidId;
use ccore::types::{ByteSize, FrameNumber, Timestamp};
use reflection::{Reflect, TypeRegistry, Typed};
use serialization::{
    DeserializeError, EnumValue, LimitKind, Limits, LoadWarning, ReadOptions, ReflectDecode,
    ReflectEncode, Value, ValueKind, from_tagged_value, from_value, from_value_dyn,
    from_value_with, to_tagged_value, to_value,
};

#[derive(Reflect, Debug, PartialEq)]
struct Stats {
    health: u32,
    mana: u32,
}

#[derive(Reflect, Debug, PartialEq)]
enum Shape {
    Dot,
    Circle(f32),
    Rect { w: f32, h: f32 },
}

#[derive(Reflect, Debug, PartialEq)]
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
        scores: BTreeMap::from([("a".to_string(), 1), ("b".to_string(), 2)]),
        shape: Shape::Rect { w: 1.5, h: 2.5 },
        blob: vec![1, 2, 3],
        boxed: Box::new(9),
        shared: Arc::new("s".to_string()),
    }
}

fn round_trip<T: Typed + PartialEq + Debug>(value: &T) -> T {
    let registry = TypeRegistry::new();
    let written = to_value(&registry, value).unwrap();
    from_value::<T>(&registry, &written).unwrap()
}

fn text(value: &str) -> Value {
    Value::String(value.to_string())
}

fn stats_value() -> Value {
    Value::Struct(vec![
        ("health".to_string(), Value::UInt(10)),
        ("mana".to_string(), Value::UInt(5)),
    ])
}

#[test]
fn a_player_round_trips() {
    assert_eq!(round_trip(&player()), player());
}

#[test]
fn every_shape_round_trips() {
    for shape in [
        Shape::Dot,
        Shape::Circle(0.5),
        Shape::Rect { w: 1.0, h: 2.0 },
    ] {
        assert_eq!(round_trip(&shape), shape);
    }
    let shapes = vec![Shape::Dot, Shape::Circle(2.0)];
    assert_eq!(round_trip(&shapes), shapes);
}

#[derive(Reflect, Debug, PartialEq)]
struct Maybe {
    inner: Option<Option<u8>>,
}

#[test]
fn nested_options_round_trip() {
    for inner in [None, Some(None), Some(Some(3))] {
        let data = Maybe { inner };
        assert_eq!(round_trip(&data), data);
    }
}

#[derive(Reflect, Debug, PartialEq)]
struct Node {
    value: u8,
    next: Option<Box<Node>>,
}

#[test]
fn a_recursive_type_round_trips() {
    let list = Node {
        value: 1,
        next: Some(Box::new(Node {
            value: 2,
            next: Some(Box::new(Node {
                value: 3,
                next: None,
            })),
        })),
    };
    assert_eq!(round_trip(&list), list);
}

#[derive(Reflect, Debug, PartialEq)]
struct Collections {
    hash: HashMap<String, Stats>,
    set: HashSet<u32>,
    ordered: BTreeMap<u8, bool>,
    array: [u8; 3],
    wide: Vec<u16>,
    bytes: Vec<u8>,
}

#[test]
fn collections_round_trip() {
    let data = Collections {
        hash: HashMap::from([
            (
                "x".to_string(),
                Stats {
                    health: 1,
                    mana: 2,
                },
            ),
            (
                "y".to_string(),
                Stats {
                    health: 3,
                    mana: 4,
                },
            ),
        ]),
        set: HashSet::from([3, 1, 2]),
        ordered: BTreeMap::from([(2, true), (1, false)]),
        array: [7, 8, 9],
        wide: vec![1, 2],
        bytes: vec![0, 255],
    };
    assert_eq!(round_trip(&data), data);
}

#[derive(Reflect, Debug, PartialEq)]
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
fn the_standard_opaque_types_round_trip() {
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
    assert_eq!(round_trip(&data), data);
}

#[test]
fn a_missing_field_is_an_error() {
    let registry = TypeRegistry::new();
    let value = Value::Struct(vec![("health".to_string(), Value::UInt(1))]);
    let err = from_value::<Stats>(&registry, &value).unwrap_err();
    assert_eq!(err, DeserializeError::missing_field("mana"));
}

#[derive(Reflect, Debug, PartialEq)]
struct WithDefault {
    a: u8,
    #[reflect(default)]
    b: u32,
}

#[test]
fn a_default_field_may_be_missing() {
    let registry = TypeRegistry::new();
    let value = Value::Struct(vec![("a".to_string(), Value::UInt(1))]);
    let read = from_value::<WithDefault>(&registry, &value).unwrap();
    assert_eq!(read, WithDefault { a: 1, b: 0 });
}

#[test]
fn unknown_fields_are_reported_or_refused() {
    let registry = TypeRegistry::new();
    let mut fields = vec![("extra".to_string(), Value::Null)];
    fields.extend(stats_value().as_struct().unwrap().iter().cloned());
    let value = Value::Struct(fields);

    let loaded = from_value_with::<Stats>(&registry, &value, &ReadOptions::default()).unwrap();
    assert_eq!(
        loaded.value,
        Stats {
            health: 10,
            mana: 5
        }
    );
    assert!(!loaded.report.is_clean());
    assert_eq!(
        loaded.report.warnings,
        vec![LoadWarning::UnknownField {
            path: String::new(),
            field: "extra".to_string()
        }]
    );

    let strict = ReadOptions::default().with_strict(true);
    let err = from_value_with::<Stats>(&registry, &value, &strict).unwrap_err();
    assert_eq!(
        err,
        DeserializeError::UnknownField {
            field: "extra".to_string()
        }
    );
}

#[derive(Reflect, Debug, PartialEq)]
struct Hero {
    #[reflect(rename = "hp", alias = "health")]
    health: u32,
}

#[derive(Reflect, Debug, PartialEq)]
enum Mode {
    #[reflect(alias = "Fast")]
    Quick,
    Slow,
}

#[test]
fn fields_and_variants_are_found_by_name_or_alias() {
    let registry = TypeRegistry::new();
    let written = to_value(&registry, &Hero { health: 5 }).unwrap();
    assert!(written.get("hp").is_some());
    for name in ["hp", "health"] {
        let value = Value::Struct(vec![(name.to_string(), Value::UInt(5))]);
        assert_eq!(
            from_value::<Hero>(&registry, &value).unwrap(),
            Hero { health: 5 }
        );
    }
    assert_eq!(
        from_value::<Mode>(&registry, &text("Fast")).unwrap(),
        Mode::Quick
    );
    assert_eq!(
        from_value::<Mode>(&registry, &text("Quick")).unwrap(),
        Mode::Quick
    );
}

#[derive(Reflect, Debug, PartialEq)]
struct WithTransient {
    kept: u8,
    #[reflect(transient)]
    cache: u32,
}

#[derive(Reflect, Debug, PartialEq)]
struct WithTransientDefault {
    kept: u8,
    #[reflect(transient, default)]
    cache: u32,
}

#[test]
fn a_transient_field_is_filled_from_the_default_in_the_registry() {
    let mut registry = TypeRegistry::new();
    registry.register::<WithTransient>().unwrap();
    let data = WithTransient { kept: 1, cache: 99 };
    let written = to_value(&registry, &data).unwrap();
    assert!(written.get("cache").is_none());
    let read = from_value::<WithTransient>(&registry, &written).unwrap();
    assert_eq!(read, WithTransient { kept: 1, cache: 0 });
}

#[test]
fn a_transient_field_without_a_default_is_missing() {
    let registry = TypeRegistry::new();
    let value = Value::Struct(vec![("kept".to_string(), Value::UInt(1))]);
    let err = from_value::<WithTransient>(&registry, &value).unwrap_err();
    assert_eq!(err, DeserializeError::missing_field("cache"));
}

#[test]
fn a_transient_field_with_the_default_attribute_needs_no_registry() {
    let registry = TypeRegistry::new();
    let value = Value::Struct(vec![("kept".to_string(), Value::UInt(1))]);
    let read = from_value::<WithTransientDefault>(&registry, &value).unwrap();
    assert_eq!(read, WithTransientDefault { kept: 1, cache: 0 });
}

#[test]
fn a_transient_field_in_the_data_is_ignored_with_a_warning() {
    let mut registry = TypeRegistry::new();
    registry.register::<WithTransient>().unwrap();
    let value = Value::Struct(vec![
        ("kept".to_string(), Value::UInt(1)),
        ("cache".to_string(), Value::UInt(77)),
    ]);
    let loaded = from_value_with::<WithTransient>(&registry, &value, &ReadOptions::default())
        .unwrap();
    assert_eq!(loaded.value, WithTransient { kept: 1, cache: 0 });
    assert_eq!(
        loaded.report.warnings,
        vec![LoadWarning::IgnoredTransientField {
            path: String::new(),
            field: "cache".to_string()
        }]
    );
}

#[derive(Reflect, Debug, PartialEq)]
struct Holder {
    stats: Stats,
}

#[test]
fn errors_say_where_they_happened() {
    let registry = TypeRegistry::new();
    let value = Value::Struct(vec![(
        "stats".to_string(),
        Value::Struct(vec![
            ("health".to_string(), text("full")),
            ("mana".to_string(), Value::UInt(1)),
        ]),
    )]);
    let err = from_value::<Holder>(&registry, &value).unwrap_err();
    assert_eq!(err.path(), Some("stats.health"));
    assert_eq!(
        err.without_path(),
        &DeserializeError::wrong_kind("integer", ValueKind::String)
    );
}

#[test]
fn numbers_are_checked_against_their_type() {
    let registry = TypeRegistry::new();
    let err = from_value::<u8>(&registry, &Value::UInt(300)).unwrap_err();
    assert_eq!(
        err,
        DeserializeError::OutOfRange {
            value: "300".to_string(),
            target: "u8"
        }
    );
    let err = from_value::<u32>(&registry, &Value::Int(-1)).unwrap_err();
    assert!(matches!(err, DeserializeError::OutOfRange { .. }));
    assert_eq!(from_value::<i8>(&registry, &Value::UInt(127)).unwrap(), 127);
}

#[test]
fn floats_are_read_from_integers_too() {
    let registry = TypeRegistry::new();
    assert_eq!(from_value::<f32>(&registry, &Value::UInt(1)).unwrap(), 1.0);
    assert_eq!(from_value::<f32>(&registry, &Value::F64(0.5)).unwrap(), 0.5);
    assert_eq!(from_value::<f64>(&registry, &Value::Int(-2)).unwrap(), -2.0);
    assert!(from_value::<f32>(&registry, &text("1")).is_err());
}

#[test]
fn chars_are_read_from_one_character_strings() {
    let registry = TypeRegistry::new();
    assert_eq!(from_value::<char>(&registry, &text("x")).unwrap(), 'x');
    assert!(matches!(
        from_value::<char>(&registry, &text("xy")),
        Err(DeserializeError::OutOfRange { .. })
    ));
    assert!(from_value::<char>(&registry, &text("")).is_err());
}

#[test]
fn uuids_must_be_valid() {
    let registry = TypeRegistry::new();
    let id = from_value::<UuidId>(&registry, &text("00000000-0000-0000-0000-000000000000"));
    assert_eq!(id.unwrap(), UuidId::nil());
    assert!(from_value::<UuidId>(&registry, &text("not a uuid")).is_err());
}

#[test]
fn a_value_of_the_wrong_kind_is_refused() {
    let registry = TypeRegistry::new();
    assert_eq!(
        from_value::<Stats>(&registry, &Value::Null).unwrap_err(),
        DeserializeError::wrong_kind("struct", ValueKind::Null)
    );
    assert_eq!(
        from_value::<(u8, u8)>(&registry, &Value::Null).unwrap_err(),
        DeserializeError::wrong_kind("sequence", ValueKind::Null)
    );
    assert_eq!(
        from_value::<Shape>(&registry, &Value::Int(1)).unwrap_err(),
        DeserializeError::wrong_kind("enum", ValueKind::Int)
    );
}

#[test]
fn tuples_and_arrays_need_their_length() {
    let registry = TypeRegistry::new();
    let three = Value::from(vec![Value::UInt(1), Value::UInt(2), Value::UInt(3)]);
    assert_eq!(
        from_value::<(u8, u8)>(&registry, &three).unwrap_err(),
        DeserializeError::LengthMismatch {
            expected: 2,
            found: 3
        }
    );
    assert_eq!(
        from_value::<[u8; 3]>(&registry, &three).unwrap(),
        [1, 2, 3]
    );
    assert_eq!(
        from_value::<[u8; 2]>(&registry, &three).unwrap_err(),
        DeserializeError::LengthMismatch {
            expected: 2,
            found: 3
        }
    );
    assert_eq!(
        from_value::<[u8; 3]>(&registry, &Value::Bytes(vec![4, 5, 6])).unwrap(),
        [4, 5, 6]
    );
    assert_eq!(
        from_value::<[u8; 2]>(&registry, &Value::Bytes(vec![1])).unwrap_err(),
        DeserializeError::LengthMismatch {
            expected: 2,
            found: 1
        }
    );
}

#[test]
fn byte_lists_are_read_from_bytes_or_from_numbers() {
    let registry = TypeRegistry::new();
    assert_eq!(
        from_value::<Vec<u8>>(&registry, &Value::Bytes(vec![1, 2])).unwrap(),
        vec![1, 2]
    );
    let numbers = Value::from(vec![Value::UInt(1), Value::UInt(2)]);
    assert_eq!(
        from_value::<Vec<u8>>(&registry, &numbers).unwrap(),
        vec![1, 2]
    );
    assert!(matches!(
        from_value::<Vec<u16>>(&registry, &Value::Bytes(vec![1])),
        Err(DeserializeError::WrongValueKind { .. })
    ));
}

#[test]
fn enums_are_read_from_every_accepted_form() {
    let registry = TypeRegistry::new();
    let read = |value: &Value| from_value::<Shape>(&registry, value).unwrap();

    assert_eq!(read(&text("Dot")), Shape::Dot);
    assert_eq!(
        read(&Value::Struct(vec![("Dot".to_string(), Value::Null)])),
        Shape::Dot
    );
    assert_eq!(
        read(&Value::from(EnumValue::unit("Dot"))),
        Shape::Dot
    );
    assert_eq!(
        read(&Value::Struct(vec![("Circle".to_string(), Value::F32(0.5))])),
        Shape::Circle(0.5)
    );
    assert_eq!(
        read(&Value::from(EnumValue::tuple("Circle", vec![Value::F32(0.5)]))),
        Shape::Circle(0.5)
    );
    let fields = vec![
        ("w".to_string(), Value::F32(1.0)),
        ("h".to_string(), Value::F32(2.0)),
    ];
    let expected = Shape::Rect { w: 1.0, h: 2.0 };
    assert_eq!(
        read(&Value::Struct(vec![(
            "Rect".to_string(),
            Value::Struct(fields.clone())
        )])),
        expected
    );
    assert_eq!(
        read(&Value::from(EnumValue::structure("Rect", fields))),
        expected
    );
}

#[test]
fn an_unknown_variant_is_refused() {
    let registry = TypeRegistry::new();
    let err = from_value::<Shape>(&registry, &Value::from(EnumValue::unit("Blue"))).unwrap_err();
    assert_eq!(
        err,
        DeserializeError::UnknownVariant {
            variant: "Blue".to_string()
        }
    );
    // A variant that takes data, given none.
    let err = from_value::<Shape>(&registry, &text("Circle")).unwrap_err();
    assert!(matches!(err, DeserializeError::Other(_)));
}

#[test]
fn maps_are_read_from_pairs_or_from_an_object() {
    let registry = TypeRegistry::new();
    let pairs = Value::from(vec![
        Value::from(vec![Value::UInt(1), Value::Bool(false)]),
        Value::from(vec![Value::UInt(2), Value::Bool(true)]),
    ]);
    let read = from_value::<BTreeMap<u8, bool>>(&registry, &pairs).unwrap();
    assert_eq!(read, BTreeMap::from([(1, false), (2, true)]));

    let object = Value::Struct(vec![
        ("a".to_string(), Value::UInt(1)),
        ("b".to_string(), Value::UInt(2)),
    ]);
    let read = from_value::<BTreeMap<String, u32>>(&registry, &object).unwrap();
    assert_eq!(
        read,
        BTreeMap::from([("a".to_string(), 1), ("b".to_string(), 2)])
    );

    let err = from_value::<BTreeMap<u8, bool>>(&registry, &Value::from(vec![Value::Null]))
        .unwrap_err();
    assert_eq!(
        err.without_path(),
        &DeserializeError::wrong_kind("key-value pair", ValueKind::Null)
    );
}

#[test]
fn options_are_read_from_null_or_the_value() {
    let registry = TypeRegistry::new();
    assert_eq!(from_value::<Option<u8>>(&registry, &Value::Null).unwrap(), None);
    assert_eq!(
        from_value::<Option<u8>>(&registry, &Value::UInt(5)).unwrap(),
        Some(5)
    );
    assert!(from_value::<Option<u8>>(&registry, &text("x")).is_err());
}

#[derive(Reflect, Debug, PartialEq)]
#[reflect(name = "game::Renamed", alias = "game::Old")]
struct Renamed {
    v: u8,
}

#[test]
fn a_type_can_be_read_by_its_name_or_alias() {
    let mut registry = TypeRegistry::new();
    registry.register::<Renamed>().unwrap();
    let value = Value::Struct(vec![("v".to_string(), Value::UInt(1))]);
    for path in ["game::Renamed", "game::Old"] {
        let built = from_value_dyn(&registry, path, &value).unwrap();
        assert_eq!(built.downcast_ref::<Renamed>(), Some(&Renamed { v: 1 }));
    }
    assert_eq!(
        from_value_dyn(&registry, "game::Missing", &value)
            .err()
            .unwrap(),
        DeserializeError::UnknownType {
            type_path: "game::Missing".to_string()
        }
    );
}

#[test]
fn a_tagged_value_round_trips() {
    let mut registry = TypeRegistry::new();
    registry.register::<Stats>().unwrap();
    let data = Stats { health: 1, mana: 2 };
    let tagged = to_tagged_value(&registry, &data).unwrap();
    let built = from_tagged_value(&registry, &tagged).unwrap();
    assert_eq!(built.downcast_ref::<Stats>(), Some(&data));

    let err = from_tagged_value(&registry, &stats_value()).err().unwrap();
    assert!(matches!(err, DeserializeError::WrongValueKind { .. }));
}

#[test]
fn data_over_the_limits_is_refused_before_anything_is_built() {
    let registry = TypeRegistry::new();
    let deep = Value::from(vec![Value::from(vec![Value::from(vec![Value::UInt(1)])])]);
    let tight = ReadOptions::default().with_limits(Limits::DEFAULT.with_max_depth(3));
    let err = from_value_with::<Vec<Vec<Vec<u32>>>>(&registry, &deep, &tight).unwrap_err();
    assert!(matches!(err, DeserializeError::Limit(limit) if limit.kind == LimitKind::Depth));
    let ok = ReadOptions::default().with_limits(Limits::DEFAULT.with_max_depth(4));
    assert!(from_value_with::<Vec<Vec<Vec<u32>>>>(&registry, &deep, &ok).is_ok());

    let long = Value::from(vec![Value::UInt(1), Value::UInt(2), Value::UInt(3)]);
    let tight = ReadOptions::default().with_limits(Limits::DEFAULT.with_max_collection_len(2));
    let err = from_value_with::<Vec<u32>>(&registry, &long, &tight).unwrap_err();
    assert!(matches!(
        err,
        DeserializeError::Limit(limit) if limit.kind == LimitKind::CollectionLen
    ));
}

#[derive(Reflect, Debug, PartialEq)]
struct Bits {
    v: u8,
}

#[test]
fn registered_codecs_override_the_built_in_ones() {
    let mut registry = TypeRegistry::new();
    registry
        .add_type_data::<u8, ReflectEncode>(ReflectEncode::new::<u8>(|v| {
            Ok(Value::String(format!("{v:#04x}")))
        }))
        .unwrap();
    registry
        .add_type_data::<u8, ReflectDecode>(ReflectDecode::new::<u8>(|value| {
            let text = value
                .as_str()
                .ok_or_else(|| DeserializeError::wrong_kind("string", value.kind()))?;
            u8::from_str_radix(text.trim_start_matches("0x"), 16)
                .map_err(|err| DeserializeError::other(err.to_string()))
        }))
        .unwrap();

    let written = to_value(&registry, &Bits { v: 7 }).unwrap();
    assert_eq!(written.get("v"), Some(&text("0x07")));
    let read = from_value::<Bits>(&registry, &written).unwrap();
    assert_eq!(read, Bits { v: 7 });
}
