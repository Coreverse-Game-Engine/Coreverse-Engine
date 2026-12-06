//! S4 tests: the JSON text format, with reflected types and against `serde_json`.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Arc;

use ccore::id::UuidId;
use ccore::types::{ByteSize, FrameNumber, Timestamp};
use reflection::{Reflect, TypeRegistry, Typed};
use serialization::json::{self, DuplicateKeys, JsonOptions, NonFinite};
use serialization::{DeserializeError, Value};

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
        by_level: BTreeMap::from([(
            1,
            Stats {
                health: 1,
                mana: 2,
            },
        )]),
        shape: Shape::Rect { w: 1.5, h: 2.5 },
        blob: (0..=255).collect(),
        boxed: Box::new(9),
        shared: Arc::new("s".to_string()),
    }
}

fn round_trip<T: Typed + PartialEq + Debug>(value: &T, options: &JsonOptions) -> T {
    let registry = TypeRegistry::new();
    let text = json::write_document(&registry, value, options).unwrap();
    json::read_document::<T>(&registry, &text, options)
        .unwrap()
        .value
}

fn both_forms<T: Typed + PartialEq + Debug>(value: &T) {
    for options in [JsonOptions::default(), JsonOptions::compact()] {
        assert_eq!(&round_trip(value, &options), value);
    }
}

#[test]
fn a_player_round_trips_through_text() {
    both_forms(&player());
}

#[test]
fn every_shape_round_trips_through_text() {
    for shape in [
        Shape::Dot,
        Shape::Circle(0.5),
        Shape::Pair(1, 2),
        Shape::Rect { w: 1.0, h: 2.0 },
    ] {
        both_forms(&shape);
    }
}

#[test]
fn the_text_of_a_player_is_what_people_expect() {
    let registry = TypeRegistry::new();
    let text = json::write_document(&registry, &player(), &JsonOptions::compact()).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed["format"], "coreverse-data");
    assert_eq!(parsed["version"], 1);
    let data = &parsed["data"];
    assert_eq!(data["name"], "Ada \"the\" \u{1} é😀");
    assert_eq!(data["stats"]["mana"], 5);
    assert_eq!(data["items"][1], "bow");
    assert_eq!(data["pos"][1], 2.5);
    assert_eq!(data["tag"], 7);
    assert_eq!(data["scores"]["b"], 2);
    assert_eq!(data["by_level"][0][0], 1);
    assert_eq!(data["by_level"][0][1]["health"], 1);
    assert_eq!(data["shape"]["Rect"]["h"], 2.5);
    assert_eq!(data["boxed"], 9);
    assert_eq!(data["shared"], "s");
    assert!(data["blob"].is_string());
}

#[test]
fn enums_are_written_the_way_text_formats_do() {
    let registry = TypeRegistry::new();
    let compact = JsonOptions::compact();
    let write = |shape: &Shape| {
        let value = serialization::to_value(&registry, shape).unwrap();
        json::to_string(&value, &compact).unwrap()
    };
    assert_eq!(write(&Shape::Dot), "\"Dot\"");
    assert_eq!(write(&Shape::Circle(0.5)), "{\"Circle\":0.5}");
    assert_eq!(write(&Shape::Pair(1, 2)), "{\"Pair\":[1,2]}");
    assert_eq!(
        write(&Shape::Rect { w: 1.0, h: 2.0 }),
        "{\"Rect\":{\"w\":1.0,\"h\":2.0}}"
    );
}

#[derive(Reflect, Debug, PartialEq)]
struct Maybe {
    inner: Option<Option<u8>>,
}

#[test]
fn nested_options_round_trip_through_text() {
    for inner in [None, Some(None), Some(Some(3))] {
        both_forms(&Maybe { inner });
    }
}

#[derive(Reflect, Debug, PartialEq)]
struct Collections {
    hash: HashMap<String, Stats>,
    array: [u8; 3],
    bytes: Vec<u8>,
    wide: Vec<u16>,
}

#[test]
fn collections_round_trip_through_text() {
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
        array: [7, 8, 9],
        bytes: vec![0, 255, 1],
        wide: vec![1, 2],
    };
    both_forms(&data);
}

#[test]
fn the_same_data_gives_the_same_text() {
    let registry = TypeRegistry::new();
    let make = |order: [&str; 3]| {
        let hash = order
            .iter()
            .map(|key| {
                (
                    (*key).to_string(),
                    Stats {
                        health: 1,
                        mana: 2,
                    },
                )
            })
            .collect();
        Collections {
            hash,
            array: [1, 2, 3],
            bytes: Vec::new(),
            wide: Vec::new(),
        }
    };
    let options = JsonOptions::default();
    let first = json::write_document(&registry, &make(["a", "b", "c"]), &options).unwrap();
    let second = json::write_document(&registry, &make(["c", "a", "b"]), &options).unwrap();
    assert_eq!(first, second);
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
fn the_standard_opaque_types_round_trip_through_text() {
    let data = Scalars {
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
    };
    both_forms(&data);
}

#[derive(Reflect, Debug)]
struct Floats {
    a: f32,
    b: f64,
    c: f64,
}

#[test]
fn non_finite_floats_are_an_error_or_strings() {
    let registry = TypeRegistry::new();
    let data = Floats {
        a: f32::NAN,
        b: f64::INFINITY,
        c: f64::NEG_INFINITY,
    };
    let err = json::write_document(&registry, &data, &JsonOptions::default()).unwrap_err();
    assert!(err.to_string().contains("no JSON form"));

    let options = JsonOptions::default().with_non_finite(NonFinite::AsStrings);
    let text = json::write_document(&registry, &data, &options).unwrap();
    let read = json::read_document::<Floats>(&registry, &text, &options)
        .unwrap()
        .value;
    assert!(read.a.is_nan());
    assert_eq!(read.b, f64::INFINITY);
    assert_eq!(read.c, f64::NEG_INFINITY);
}

#[test]
fn text_that_people_write_by_hand_is_read() {
    let registry = TypeRegistry::new();
    let text = r#"
    {
      "format": "coreverse-data",
      "version": 1,
      "data": {
        "name": "Hand",
        "stats": { "health": 3, "mana": 4 },
        "items": [],
        "pos": [1, 2],
        "tag": null,
        "scores": {},
        "by_level": [],
        "shape": "Dot",
        "blob": "AQID",
        "boxed": 5,
        "shared": "x"
      }
    }"#;
    let loaded = json::read_document::<Player>(&registry, text, &JsonOptions::default()).unwrap();
    assert!(loaded.report.is_clean());
    let read = loaded.value;
    assert_eq!(read.name, "Hand");
    assert_eq!(read.pos, (1.0, 2.0));
    assert_eq!(read.tag, None);
    assert_eq!(read.shape, Shape::Dot);
    assert_eq!(read.blob, vec![1, 2, 3]);
    assert_eq!(*read.boxed, 5);
}

#[test]
fn errors_in_the_data_say_where() {
    let registry = TypeRegistry::new();
    let text = r#"{"format":"coreverse-data","version":1,"data":{"health":"full","mana":1}}"#;
    let err =
        json::read_document::<Stats>(&registry, text, &JsonOptions::default()).unwrap_err();
    assert_eq!(err.path(), Some("health"));
    assert!(matches!(
        err.without_path(),
        DeserializeError::WrongValueKind { .. }
    ));

    let text = r#"{"format":"coreverse-data","version":1,"data":{"health":1,"mana":1,"extra":0}}"#;
    let loaded = json::read_document::<Stats>(&registry, text, &JsonOptions::default()).unwrap();
    assert!(!loaded.report.is_clean());
    let strict = JsonOptions::default().with_strict(true);
    let err = json::read_document::<Stats>(&registry, text, &strict).unwrap_err();
    assert!(matches!(err, DeserializeError::UnknownField { .. }));
}

#[derive(Reflect, Debug, PartialEq)]
struct Blob {
    data: Vec<u8>,
}

#[test]
fn bad_base64_is_an_error_with_a_path() {
    let registry = TypeRegistry::new();
    let text = r#"{"format":"coreverse-data","version":1,"data":{"data":"Zm9"}}"#;
    let err = json::read_document::<Blob>(&registry, text, &JsonOptions::default()).unwrap_err();
    assert_eq!(err.path(), Some("data"));
    assert!(err.to_string().contains("Base64"));
}

#[test]
fn a_tagged_document_names_its_type() {
    let mut registry = TypeRegistry::new();
    registry.register::<Stats>().unwrap();
    let data = Stats { health: 1, mana: 2 };
    let text = json::write_tagged_document(&registry, &data, &JsonOptions::default()).unwrap();
    assert!(text.contains("\"$type\""));
    let loaded = json::read_tagged_document(&registry, &text, &JsonOptions::default()).unwrap();
    assert_eq!(loaded.value.downcast_ref::<Stats>(), Some(&data));
}

#[test]
fn duplicate_keys_follow_the_option() {
    let registry = TypeRegistry::new();
    let text = r#"{"format":"coreverse-data","version":1,"data":{"health":1,"health":2,"mana":1}}"#;
    assert!(json::read_document::<Stats>(&registry, text, &JsonOptions::default()).is_err());
    let allow = JsonOptions::default().with_duplicate_keys(DuplicateKeys::Allow);
    let read = json::read_document::<Stats>(&registry, text, &allow)
        .unwrap()
        .value;
    assert_eq!(read, Stats { health: 1, mana: 1 });
}

/// Texts that both readers accept.
const VALID: &[&str] = &[
    "null",
    "true",
    "false",
    "0",
    "-0",
    "1.5",
    "1e5",
    "1E-5",
    "-1.5e+10",
    "123456789012345678",
    "\"\"",
    "\"a\"",
    "\"\\u00e9\"",
    "\"\\ud83d\\ude00\"",
    "\"\\/\"",
    "[]",
    "[ ]",
    "{}",
    "{ }",
    " [1 , 2 ] ",
    "{\"a\":{\"b\":[null,true]}}",
    "[[[[[[]]]]]]",
    "\t\r\n 1 \t\r\n",
];

/// Texts that both readers refuse.
const INVALID: &[&str] = &[
    "",
    " ",
    "[1,]",
    "{\"a\":1,}",
    "01",
    "+1",
    ".5",
    "1.",
    "1e",
    "1e+",
    "-",
    "--1",
    "nul",
    "tru",
    "[1 2]",
    "{\"a\"}",
    "{\"a\":}",
    "{a:1}",
    "{'a':1}",
    "\"\\x\"",
    "\"a\nb\"",
    "\"\\ud800\"",
    "\"\\udc00\"",
    "\"abc",
    "\"\\u12\"",
    "\"\\u12G4\"",
    "[1]x",
    "[1] [2]",
    "NaN",
    "Infinity",
    "-Infinity",
    "[,1]",
    "[",
    "{\"a\":1",
    "1e999",
];

#[test]
fn the_reader_agrees_with_serde_json_on_what_is_json() {
    let options = JsonOptions::default();
    for text in VALID {
        assert!(
            serde_json::from_str::<serde_json::Value>(text).is_ok(),
            "serde_json refuses {text:?}"
        );
        assert!(
            json::from_str(text, &options).is_ok(),
            "the reader refuses {text:?}"
        );
    }
    for text in INVALID {
        assert!(
            serde_json::from_str::<serde_json::Value>(text).is_err(),
            "serde_json accepts {text:?}"
        );
        assert!(
            json::from_str(text, &options).is_err(),
            "the reader accepts {text:?}"
        );
    }
}

#[test]
fn what_the_writer_writes_is_valid_json_with_the_same_content() {
    let value = Value::Struct(vec![
        ("text".to_string(), Value::from("a\"b\\c\n\t\u{1f}é😀\u{7f}")),
        ("int".to_string(), Value::Int(-42)),
        ("big".to_string(), Value::UInt(u64::MAX)),
        ("float".to_string(), Value::F64(1.5e-7)),
        ("list".to_string(), Value::from(vec![Value::Null, Value::Bool(true)])),
        ("bytes".to_string(), Value::Bytes(vec![0, 1, 2, 250])),
    ]);
    for options in [JsonOptions::default(), JsonOptions::compact()] {
        let text = json::to_string(&value, &options).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["text"], "a\"b\\c\n\t\u{1f}é😀\u{7f}");
        assert_eq!(parsed["int"], -42);
        assert_eq!(parsed["big"], u64::MAX);
        assert_eq!(parsed["float"], 1.5e-7);
        assert_eq!(parsed["list"][1], true);
        assert_eq!(parsed["bytes"], "AAEC+g==");
    }
}

#[test]
fn every_scalar_string_round_trips_through_text() {
    let options = JsonOptions::compact();
    let all: String = (0_u32..0x800)
        .filter_map(char::from_u32)
        .chain(['\u{ffff}', '\u{10000}', '\u{10ffff}'])
        .collect();
    let text = json::to_string(&Value::from(all.as_str()), &options).unwrap();
    assert_eq!(json::from_str(&text, &options).unwrap(), Value::from(all));
}
