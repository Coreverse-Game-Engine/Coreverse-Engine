//! S5 tests: the binary format with reflected types, and against the JSON format.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Arc;

use ccore::id::UuidId;
use ccore::types::{ByteSize, FrameNumber, Timestamp};
use reflection::{Reflect, TypeRegistry, Typed};
use serialization::binary::{self, BinaryOptions, FORMAT_VERSION, MAGIC};
use serialization::json::{self, JsonOptions};
use serialization::{DeserializeError, LimitKind, Limits, Value, to_value};

#[derive(Reflect, Debug, PartialEq)]
struct Stats {
    health: u32,
    mana: u32,
}

#[derive(Reflect, Debug, PartialEq)]
enum Shape {
    Dot,
    Circle(f32),
    Pair(u8, u8),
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
    by_level: BTreeMap<u8, Stats>,
    shape: Shape,
    blob: Vec<u8>,
    boxed: Box<u16>,
    shared: Arc<String>,
}

fn player() -> Player {
    Player {
        name: "Ada \"the\" \u{1} é😀".to_string(),
        stats: Stats {
            health: 10,
            mana: 5,
        },
        items: vec!["axe".to_string(), "bow".to_string()],
        pos: (1.0, 2.5),
        tag: Some(7),
        scores: BTreeMap::from([("a".to_string(), 1), ("b".to_string(), 2)]),
        by_level: BTreeMap::from([(1, Stats { health: 1, mana: 2 })]),
        shape: Shape::Rect { w: 1.5, h: 2.5 },
        blob: (0..=255).collect(),
        boxed: Box::new(9),
        shared: Arc::new("s".to_string()),
    }
}

fn round_trip<T: Typed + PartialEq + Debug>(value: &T) -> T {
    let registry = TypeRegistry::new();
    let options = BinaryOptions::default();
    let bytes = binary::write_document(&registry, value, &options).unwrap();
    binary::read_document::<T>(&registry, &bytes, &options)
        .unwrap()
        .value
}

fn check<T: Typed + PartialEq + Debug>(value: &T) {
    assert_eq!(&round_trip(value), value);
}

#[test]
fn a_player_round_trips_through_bytes() {
    check(&player());
}

#[test]
fn every_shape_round_trips_through_bytes() {
    for shape in [
        Shape::Dot,
        Shape::Circle(0.5),
        Shape::Pair(1, 2),
        Shape::Rect { w: 1.0, h: 2.0 },
    ] {
        check(&shape);
    }
}

#[derive(Reflect, Debug, PartialEq)]
struct Maybe {
    inner: Option<Option<u8>>,
}

#[test]
fn nested_options_round_trip_through_bytes() {
    for inner in [None, Some(None), Some(Some(3))] {
        check(&Maybe { inner });
    }
}

#[derive(Reflect, Debug, PartialEq)]
struct Collections {
    hash: HashMap<String, Stats>,
    set: HashSet<u32>,
    array: [u8; 3],
    bytes: Vec<u8>,
    wide: Vec<u16>,
}

#[test]
fn collections_round_trip_through_bytes() {
    let data = Collections {
        hash: HashMap::from([
            ("x".to_string(), Stats { health: 1, mana: 2 }),
            ("y".to_string(), Stats { health: 3, mana: 4 }),
        ]),
        set: HashSet::from([3, 1, 2]),
        array: [7, 8, 9],
        bytes: vec![0, 255, 1],
        wide: vec![1, 2],
    };
    check(&data);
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

fn scalars() -> Scalars {
    Scalars {
        flag: true,
        small: -3,
        big: u128::MAX,
        wide: i128::MIN,
        size: 12,
        delta: -12,
        ratio: 0.1,
        precise: std::f64::consts::PI,
        letter: 'é',
        nothing: (),
        path: PathBuf::from("assets/a.png"),
        cow: Cow::Borrowed("cow"),
        id: UuidId::nil(),
        bytes: ByteSize::from_kib(1),
        frame: FrameNumber::new(5),
        time: Timestamp::from_millis(9),
    }
}

#[test]
fn the_standard_opaque_types_round_trip_through_bytes() {
    check(&scalars());
}

#[derive(Reflect, Debug)]
struct Floats {
    a: f32,
    b: f64,
    c: f64,
}

#[test]
fn non_finite_floats_need_no_special_treatment() {
    let data = Floats {
        a: f32::NAN,
        b: f64::INFINITY,
        c: f64::NEG_INFINITY,
    };
    let read = round_trip_untested(&data);
    assert!(read.a.is_nan());
    assert_eq!(read.b, f64::INFINITY);
    assert_eq!(read.c, f64::NEG_INFINITY);
}

fn round_trip_untested(data: &Floats) -> Floats {
    let registry = TypeRegistry::new();
    let options = BinaryOptions::default();
    let bytes = binary::write_document(&registry, data, &options).unwrap();
    binary::read_document::<Floats>(&registry, &bytes, &options)
        .unwrap()
        .value
}

#[test]
fn the_same_data_gives_the_same_bytes() {
    let registry = TypeRegistry::new();
    let make = |order: [&str; 3]| Collections {
        hash: order
            .iter()
            .map(|key| ((*key).to_string(), Stats { health: 1, mana: 2 }))
            .collect(),
        set: HashSet::from([3, 1, 2]),
        array: [1, 2, 3],
        bytes: Vec::new(),
        wide: Vec::new(),
    };
    let options = BinaryOptions::default();
    let first = binary::write_document(&registry, &make(["a", "b", "c"]), &options).unwrap();
    let second = binary::write_document(&registry, &make(["c", "a", "b"]), &options).unwrap();
    assert_eq!(first, second);
}

#[test]
fn the_binary_file_is_smaller_than_the_json_text() {
    let registry = TypeRegistry::new();
    let binary_bytes =
        binary::write_document(&registry, &player(), &BinaryOptions::default()).unwrap();
    let compact = json::write_document(&registry, &player(), &JsonOptions::compact()).unwrap();
    let pretty = json::write_document(&registry, &player(), &JsonOptions::default()).unwrap();
    assert!(
        binary_bytes.len() < compact.len(),
        "binary {} bytes, compact JSON {} bytes",
        binary_bytes.len(),
        compact.len()
    );
    assert!(compact.len() < pretty.len());
}

#[test]
fn text_and_binary_read_to_the_same_value() {
    let registry = TypeRegistry::new();
    let data = scalars();
    let text = json::write_document(&registry, &data, &JsonOptions::default()).unwrap();
    let from_text = json::read_document::<Scalars>(&registry, &text, &JsonOptions::default())
        .unwrap()
        .value;
    let bytes = binary::write_document(&registry, &from_text, &BinaryOptions::default()).unwrap();
    let from_bytes = binary::read_document::<Scalars>(&registry, &bytes, &BinaryOptions::default())
        .unwrap()
        .value;
    assert_eq!(from_text, data);
    assert_eq!(from_bytes, data);
}

#[test]
fn the_value_keeps_its_kinds_in_binary_but_not_in_text() {
    let registry = TypeRegistry::new();
    let value = to_value(&registry, &Stats { health: 5, mana: 6 }).unwrap();
    assert_eq!(value.get("health"), Some(&Value::UInt(5)));

    let bytes = binary::to_bytes(&value, &BinaryOptions::default()).unwrap();
    let from_bytes = binary::from_bytes(&bytes, &BinaryOptions::default()).unwrap();
    assert_eq!(from_bytes, value);

    let text = json::to_string(&value, &JsonOptions::compact()).unwrap();
    let from_text = json::from_str(&text, &JsonOptions::compact()).unwrap();
    assert_eq!(from_text.get("health"), Some(&Value::Int(5)));
    assert_ne!(from_text, value);
}

#[test]
fn a_tagged_document_names_its_type() {
    let mut registry = TypeRegistry::new();
    registry.register::<Stats>().unwrap();
    let data = Stats { health: 1, mana: 2 };
    let options = BinaryOptions::default();
    let bytes = binary::write_tagged_document(&registry, &data, &options).unwrap();
    let loaded = binary::read_tagged_document(&registry, &bytes, &options).unwrap();
    assert_eq!(loaded.value.downcast_ref::<Stats>(), Some(&data));
}

#[test]
fn unknown_fields_follow_the_strict_option() {
    let registry = TypeRegistry::new();
    let value = Value::Struct(vec![
        ("health".to_string(), Value::UInt(1)),
        ("mana".to_string(), Value::UInt(2)),
        ("extra".to_string(), Value::Null),
    ]);
    let bytes = binary::to_bytes(&value, &BinaryOptions::default()).unwrap();
    let loaded =
        binary::read_document::<Stats>(&registry, &bytes, &BinaryOptions::default()).unwrap();
    assert!(!loaded.report.is_clean());
    let strict = BinaryOptions::default().with_strict(true);
    let err = binary::read_document::<Stats>(&registry, &bytes, &strict).unwrap_err();
    assert!(matches!(err, DeserializeError::UnknownField { .. }));
}

#[test]
fn data_that_does_not_fit_the_type_is_refused_with_a_path() {
    let registry = TypeRegistry::new();
    let value = Value::Struct(vec![
        ("health".to_string(), Value::from("full")),
        ("mana".to_string(), Value::UInt(2)),
    ]);
    let bytes = binary::to_bytes(&value, &BinaryOptions::default()).unwrap();
    let err =
        binary::read_document::<Stats>(&registry, &bytes, &BinaryOptions::default()).unwrap_err();
    assert_eq!(err.path(), Some("health"));
}

#[test]
fn damaged_files_are_refused() {
    let registry = TypeRegistry::new();
    let options = BinaryOptions::default();
    let bytes = binary::write_document(&registry, &player(), &options).unwrap();
    for position in (0..bytes.len()).step_by(7) {
        let mut damaged = bytes.clone();
        damaged[position] ^= 0x10;
        assert!(
            binary::read_document::<Player>(&registry, &damaged, &options).is_err(),
            "a change of byte {position} was not detected"
        );
    }
    let cut = &bytes[..bytes.len() - 1];
    assert!(binary::read_document::<Player>(&registry, cut, &options).is_err());
}

#[test]
fn the_header_says_what_the_file_is() {
    let registry = TypeRegistry::new();
    let bytes = binary::write_document(
        &registry,
        &Stats { health: 1, mana: 2 },
        &BinaryOptions::default(),
    )
    .unwrap();
    assert_eq!(bytes[..4], MAGIC);
    assert_eq!(bytes[4], FORMAT_VERSION);
    assert_eq!(bytes[5], 0);
}

#[test]
fn limits_apply_to_the_binary_reader() {
    let registry = TypeRegistry::new();
    let data: Vec<u32> = vec![1, 2, 3];
    let bytes = binary::write_document(&registry, &data, &BinaryOptions::default()).unwrap();
    let tight = BinaryOptions::default().with_limits(Limits::DEFAULT.with_max_collection_len(2));
    let err = binary::read_document::<Vec<u32>>(&registry, &bytes, &tight).unwrap_err();
    assert!(matches!(
        err,
        DeserializeError::Limit(limit) if limit.kind == LimitKind::CollectionLen
    ));
    let err = binary::write_document(&registry, &data, &tight).unwrap_err();
    assert!(err.to_string().contains("collection length"));
}
