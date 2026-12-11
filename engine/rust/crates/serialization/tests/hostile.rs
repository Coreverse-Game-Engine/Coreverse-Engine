//! S8 tests: hostile and damaged input. Files from outside the program (a mod, a download, a damaged disk) are
//! not trusted, so every reader has to *refuse* what is wrong and never panic, overflow the stack or allocate
//! what a file claims. D2 asked for fuzz-style tests of the JSON parser; they are here, driven by a
//! deterministic generator so that a failure can be repeated, together with files that are crafted to lie.
//! The work is scaled down under Miri (`cargo +nightly miri test -p serialization --test hostile`).

use std::collections::{BTreeMap, HashMap};

use reflection::{Reflect, TypeRegistry};
use serialization::binary::{self, BinaryOptions};
use serialization::json::{self, JsonOptions};
use serialization::{EnumData, Limits, ReadOptions, Value, from_value, from_value_with, to_value};

#[allow(dead_code)]
mod common;

use common::{CRC_LEN, HEADER_LEN, Rng, TAG_NULL, TAG_SEQ, binary_file, lying_files, reseal_body};

#[derive(Reflect, Debug, PartialEq)]
enum Shape {
    Dot,
    Circle(f32),
    Rect { w: f32, h: f32 },
}

#[derive(Reflect, Debug, PartialEq)]
struct Node {
    value: u8,
    next: Option<Box<Node>>,
}

#[derive(Reflect, Debug, PartialEq)]
struct Sample {
    name: String,
    ids: Vec<u32>,
    pos: (f32, f32),
    shape: Shape,
    tag: Option<Option<u8>>,
    scores: BTreeMap<String, u32>,
    by_id: HashMap<u32, String>,
    blob: Vec<u8>,
    array: [u8; 3],
    boxed: Box<u16>,
    node: Node,
}

fn sample() -> Sample {
    Sample {
        name: "Ada \"the\" \u{1} é😀".to_string(),
        ids: vec![1, 2, 300, 70_000],
        pos: (1.5, -2.25),
        shape: Shape::Rect { w: 1.0, h: 2.0 },
        tag: Some(Some(3)),
        scores: BTreeMap::from([("a".to_string(), 1), ("b".to_string(), 2)]),
        by_id: HashMap::from([(1, "one".to_string()), (2, "two".to_string())]),
        blob: (0..32).collect(),
        array: [7, 8, 9],
        boxed: Box::new(9),
        node: Node {
            value: 1,
            next: Some(Box::new(Node {
                value: 2,
                next: None,
            })),
        },
    }
}

fn rounds() -> usize {
    if cfg!(miri) { 10 } else { 2_000 }
}

// ---------------------------------------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------------------------------------

/// The bytes a JSON text is made of, so most edits stay "almost JSON" and get deep into the parser.
const JSON_BYTES: &[u8] = b"[]{},:\"\\-+.eE0123456789 tfnul\n\0";

fn mutate_text(original: &[u8], rng: &mut Rng) -> Vec<u8> {
    let mut bytes = original.to_vec();
    for _ in 0..=rng.below(3) {
        if bytes.is_empty() {
            break;
        }
        let at = rng.index(bytes.len());
        match rng.below(5) {
            0 => bytes[at] = rng.pick(JSON_BYTES),
            1 => {
                bytes.remove(at);
            }
            2 => bytes.insert(at, rng.pick(JSON_BYTES)),
            3 => bytes[at] = rng.next_u64() as u8,
            _ => bytes.truncate(at),
        }
    }
    bytes
}

/// Reads damaged JSON every way the crate offers. The only thing that is asserted is that nothing panics.
fn read_json_every_way(registry: &TypeRegistry, bytes: &[u8]) {
    let options = JsonOptions::default();
    if let Ok(value) = json::from_slice(bytes, &options) {
        let _ = from_value::<Sample>(registry, &value);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        let _ = json::read_document::<Sample>(registry, text, &options);
        let strict = JsonOptions::default().with_strict(true);
        let _ = json::read_document::<Sample>(registry, text, &strict);
        let _ = json::from_document_str(text, &options);
    }
}

#[test]
fn damaged_json_never_panics() {
    let registry = TypeRegistry::new();
    let value = to_value(&registry, &sample()).unwrap();
    let originals = [
        json::write_document(&registry, &sample(), &JsonOptions::default()).unwrap(),
        json::write_document(&registry, &sample(), &JsonOptions::compact()).unwrap(),
        json::to_string(&value, &JsonOptions::default()).unwrap(),
        json::to_string(&value, &JsonOptions::compact()).unwrap(),
    ];
    // The undamaged texts are fine, so a failure below is about the damage.
    let loaded =
        json::read_document::<Sample>(&registry, &originals[0], &JsonOptions::default()).unwrap();
    assert_eq!(loaded.value, sample());

    let mut rng = Rng(0x00BA_D715);
    for _ in 0..rounds() {
        for original in &originals {
            let damaged = mutate_text(original.as_bytes(), &mut rng);
            read_json_every_way(&registry, &damaged);
        }
    }
}

#[test]
fn json_that_stops_anywhere_is_refused() {
    let registry = TypeRegistry::new();
    let text = json::write_document(&registry, &sample(), &JsonOptions::compact()).unwrap();
    let bytes = text.as_bytes();
    // Every cut of the document, at every byte (a cut inside a UTF-8 character is not text at all).
    let step = if cfg!(miri) { 7 } else { 1 };
    for keep in (0..bytes.len()).step_by(step) {
        let cut = &bytes[..keep];
        assert!(
            json::from_slice(cut, &JsonOptions::default()).is_err(),
            "a document cut after {keep} bytes was accepted"
        );
    }
}

#[test]
fn deeply_nested_json_is_refused_without_overflowing_the_stack() {
    let depth = if cfg!(miri) { 5_000 } else { 1_000_000 };
    let options = JsonOptions::default();

    // Opened and never closed, and opened and closed: both are over the limit long before the end.
    assert!(json::from_str(&"[".repeat(depth), &options).is_err());
    assert!(json::from_str(&"{\"a\":".repeat(depth), &options).is_err());
    let balanced = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    assert!(json::from_str(&balanced, &options).is_err());

    // Honest nesting within the default limit is fine.
    let fine = format!("{}1{}", "[".repeat(100), "]".repeat(100));
    assert!(json::from_str(&fine, &options).is_ok());

    // And the limit can be tightened for data that is known to be flat.
    let flat = options.with_limits(Limits::DEFAULT.with_max_depth(3));
    assert!(json::from_str("[[1]]", &flat).is_ok());
    assert!(json::from_str("[[[[1]]]]", &flat).is_err());
}

#[test]
fn json_over_the_size_limits_is_refused() {
    let options = JsonOptions::default().with_limits(
        Limits::DEFAULT
            .with_max_collection_len(10)
            .with_max_blob_len(100)
            .with_max_total_nodes(50),
    );

    let long_array = format!("[{}0]", "0,".repeat(20));
    assert!(json::from_str(&long_array, &options).is_err());

    let long_string = format!("\"{}\"", "a".repeat(1_000));
    assert!(json::from_str(&long_string, &options).is_err());

    // Many small collections: each is short, the whole is over the total.
    let many = format!("[{}[]]", "[],".repeat(9));
    assert!(json::from_str(&many, &options).is_ok());
    let nested_many = format!("[{}[]]", "[1,2,3,4,5,6,7,8],".repeat(9));
    assert!(json::from_str(&nested_many, &options).is_err());
}

// ---------------------------------------------------------------------------------------------------------
// Binary
// ---------------------------------------------------------------------------------------------------------

#[test]
fn damaged_binary_with_a_valid_checksum_never_panics() {
    let registry = TypeRegistry::new();
    let options = BinaryOptions::default();
    let original = binary::write_document(&registry, &sample(), &options).unwrap();

    // The checksum written here is the one the crate writes; if this fails, the helper is wrong, not the crate.
    let body = original[..original.len() - CRC_LEN].to_vec();
    assert_eq!(reseal_body(body.clone()), original);
    let loaded = binary::read_document::<Sample>(&registry, &original, &options).unwrap();
    assert_eq!(loaded.value, sample());

    let mut rng = Rng(0xBAD_F11E);
    for _ in 0..rounds() * 4 {
        let mut changed = body.clone();
        for _ in 0..=rng.below(3) {
            // The header stays: the point is the content behind a checksum that is right.
            let at = HEADER_LEN + rng.index(changed.len() - HEADER_LEN);
            changed[at] = rng.next_u64() as u8;
        }
        if rng.below(4) == 0 {
            let keep = HEADER_LEN + rng.index(changed.len() - HEADER_LEN + 1);
            changed.truncate(keep);
        }
        let file = reseal_body(changed);
        let _ = binary::from_bytes(&file, &options);
        let _ = binary::read_document::<Sample>(&registry, &file, &options);
        let _ = binary::read_document::<Sample>(&registry, &file, &options.with_strict(true));
    }
}

#[test]
fn binary_that_stops_anywhere_is_refused() {
    let registry = TypeRegistry::new();
    let options = BinaryOptions::default();
    let bytes = binary::write_document(&registry, &sample(), &options).unwrap();
    let step = if cfg!(miri) { 5 } else { 1 };
    for keep in (0..bytes.len()).step_by(step) {
        assert!(
            binary::from_bytes(&bytes[..keep], &options).is_err(),
            "a file cut after {keep} bytes was accepted"
        );
    }
}

#[test]
fn files_that_claim_more_than_they_hold_are_refused() {
    let default = BinaryOptions::default();
    // Even without limits the claim is checked against the bytes that are left.
    let unlimited = BinaryOptions::default().with_limits(Limits::UNLIMITED);
    for (what, file) in lying_files() {
        assert!(
            binary::from_bytes(&file, &default).is_err(),
            "{what}: accepted with the default limits"
        );
        assert!(
            binary::from_bytes(&file, &unlimited).is_err(),
            "{what}: accepted without limits"
        );
    }
}

#[test]
fn deeply_nested_binary_is_refused_without_overflowing_the_stack() {
    let depth = if cfg!(miri) { 5_000 } else { 1_000_000 };
    // Names: none. Then `depth` sequences of one item each, and a `null` at the bottom.
    let mut payload = vec![0x00];
    for _ in 0..depth {
        payload.extend_from_slice(&[TAG_SEQ, 0x01]);
    }
    payload.push(TAG_NULL);
    let file = binary_file(&payload);
    assert!(binary::from_bytes(&file, &BinaryOptions::default()).is_err());
}

#[test]
fn bytes_after_the_value_are_refused() {
    let file = binary_file(&[0x00, TAG_NULL, TAG_NULL]);
    assert!(binary::from_bytes(&file, &BinaryOptions::default()).is_err());
    // The same file without the extra byte is a `null`.
    let fine = binary_file(&[0x00, TAG_NULL]);
    assert_eq!(
        binary::from_bytes(&fine, &BinaryOptions::default()).unwrap(),
        Value::Null
    );
}

// ---------------------------------------------------------------------------------------------------------
// The typed reader
// ---------------------------------------------------------------------------------------------------------

fn leaf(rng: &mut Rng) -> Value {
    match rng.below(14) {
        0 => Value::Null,
        1 => Value::Bool(true),
        2 => Value::Int(-1),
        3 => Value::UInt(u64::MAX),
        4 => Value::UInt(300),
        5 => Value::Int128(1 << 100),
        6 => Value::F32(f32::NAN),
        7 => Value::F64(f64::INFINITY),
        8 => Value::String("not what the type wants".to_string()),
        9 => Value::Bytes(vec![1, 2, 3]),
        10 => Value::Seq(Vec::new()),
        11 => Value::Map(Vec::new()),
        12 => Value::Struct(Vec::new()),
        _ => Value::from(serialization::EnumValue::unit("NoSuchVariant")),
    }
}

/// The children of a value, so one of them can be damaged.
fn children_mut(value: &mut Value) -> Vec<&mut Value> {
    match value {
        Value::Seq(items) => items.iter_mut().collect(),
        Value::Map(pairs) => pairs
            .iter_mut()
            .flat_map(|(key, item)| [key, item])
            .collect(),
        Value::Struct(fields) => fields.iter_mut().map(|(_, item)| item).collect(),
        Value::Enum(variant) => match &mut variant.data {
            EnumData::Unit => Vec::new(),
            EnumData::Tuple(items) => items.iter_mut().collect(),
            EnumData::Struct(fields) => fields.iter_mut().map(|(_, item)| item).collect(),
        },
        _ => Vec::new(),
    }
}

/// Replaces one random place in the tree with a value of another kind.
fn corrupt(value: &mut Value, rng: &mut Rng) {
    let count = children_mut(value).len();
    if count == 0 || rng.below(4) == 0 {
        *value = leaf(rng);
        return;
    }
    let pick = rng.index(count);
    let mut children = children_mut(value);
    corrupt(children.swap_remove(pick), rng);
}

#[test]
fn a_value_with_the_wrong_shape_is_refused_or_read_but_never_panics() {
    let registry = TypeRegistry::new();
    let original = to_value(&registry, &sample()).unwrap();
    assert_eq!(
        from_value::<Sample>(&registry, &original).unwrap(),
        sample()
    );

    let strict = ReadOptions::default().with_strict(true);
    let mut rng = Rng(0x5EED_0001);
    for _ in 0..rounds() * 4 {
        let mut damaged = original.clone();
        for _ in 0..=rng.below(2) {
            corrupt(&mut damaged, &mut rng);
        }
        let _ = from_value::<Sample>(&registry, &damaged);
        let _ = from_value_with::<Sample>(&registry, &damaged, &strict);
    }
}

#[test]
fn a_flat_value_of_any_kind_is_refused_by_every_type() {
    let registry = TypeRegistry::new();
    let mut rng = Rng(0x5EED_0002);
    for _ in 0..rounds() {
        let value = leaf(&mut rng);
        assert!(from_value::<Sample>(&registry, &value).is_err());
        assert!(from_value::<Node>(&registry, &value).is_err());
        // An enum may be read from a string (a unit variant), so for it only "no panic" is asserted.
        let _ = from_value::<Shape>(&registry, &value);
    }
}

#[test]
fn limits_are_checked_before_the_typed_reader_builds_anything() {
    let registry = TypeRegistry::new();
    let value = to_value(&registry, &sample()).unwrap();

    let shallow = ReadOptions::default().with_limits(Limits::DEFAULT.with_max_depth(2));
    assert!(from_value_with::<Sample>(&registry, &value, &shallow).is_err());

    let short = ReadOptions::default().with_limits(Limits::DEFAULT.with_max_collection_len(2));
    assert!(from_value_with::<Sample>(&registry, &value, &short).is_err());

    let small = ReadOptions::default().with_limits(Limits::DEFAULT.with_max_total_nodes(5));
    assert!(from_value_with::<Sample>(&registry, &value, &small).is_err());

    // The same data within the default limits is read.
    assert!(from_value_with::<Sample>(&registry, &value, &ReadOptions::default()).is_ok());
}
