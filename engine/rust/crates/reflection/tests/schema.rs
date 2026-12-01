//! R7 tests: the text dump and the JSON schema of a registry.

use serde_json::{Value, json};

use reflection::{Reflect, TypeRegistry};

#[derive(Reflect)]
#[reflect(
    name = "game::Player",
    alias = "game::OldPlayer",
    category = "Gameplay",
    tooltip = "The hero"
)]
struct Player {
    #[reflect(
        rename = "hp",
        alias = "health",
        range(min = 0, max = 100.5),
        tooltip = "Hit \"points\"",
        readonly
    )]
    health: u32,
    name: String,
    #[reflect(transient, hidden, default)]
    cache: Vec<u8>,
    tags: [u8; 3],
    pos: (f32, f32),
}

#[derive(Reflect)]
#[reflect(name = "game::Meters")]
struct Meters(f32);

#[derive(Reflect)]
#[reflect(name = "game::Action")]
enum Action {
    Idle,
    #[reflect(alias = "Hop")]
    Jump(f32),
    Move {
        x: f32,
        y: f32,
    },
}

fn registry() -> TypeRegistry {
    let mut registry = TypeRegistry::new();
    registry.register::<Player>().unwrap();
    registry.register::<Meters>().unwrap();
    registry.register::<Action>().unwrap();
    registry
}

fn type_of<'a>(document: &'a Value, path: &str) -> &'a Value {
    document["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == path)
        .unwrap_or_else(|| panic!("no type {path} in the schema"))
}

#[test]
fn the_json_is_valid_and_has_the_header() {
    let document: Value = serde_json::from_str(&registry().to_json()).unwrap();
    assert_eq!(document["format"], "coreverse-reflection-schema");
    assert_eq!(document["version"], 1);
    assert!(document["types"].as_array().unwrap().len() >= 6);
}

#[test]
fn types_are_ordered_by_path_and_the_output_is_stable() {
    let registry = registry();
    let first = registry.to_json();
    assert_eq!(first, registry.to_json());
    let document: Value = serde_json::from_str(&first).unwrap();
    let paths: Vec<&str> = document["types"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].as_str().unwrap())
        .collect();
    let mut sorted = paths.clone();
    sorted.sort_unstable();
    assert_eq!(paths, sorted);
    // The same program builds the same registry in any order.
    let mut other = TypeRegistry::new();
    other.register::<Action>().unwrap();
    other.register::<Meters>().unwrap();
    other.register::<Player>().unwrap();
    assert_eq!(first, other.to_json());
}

#[test]
fn a_struct_is_described_with_fields_aliases_and_metadata() {
    let document: Value = serde_json::from_str(&registry().to_json()).unwrap();
    let player = type_of(&document, "game::Player");
    assert_eq!(player["kind"], "struct");
    assert_eq!(player["aliases"], json!(["game::OldPlayer"]));
    assert_eq!(
        player["metadata"],
        json!({ "tooltip": "The hero", "category": "Gameplay" })
    );
    assert!(player["id"].as_str().unwrap().starts_with("0x"));
    assert_eq!(player["id"].as_str().unwrap().len(), 18);

    let fields = player["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 5);
    assert_eq!(
        fields[0],
        json!({
            "name": "hp",
            "index": 0,
            "type": "u32",
            "aliases": ["health"],
            "metadata": {
                "tooltip": "Hit \"points\"",
                "range": { "min": 0, "max": 100.5 },
                "readonly": true
            }
        })
    );
    assert_eq!(fields[1]["type"], "String");
    assert!(fields[1].get("metadata").is_none());
    assert_eq!(
        fields[2]["metadata"],
        json!({ "hidden": true, "transient": true, "default": true })
    );
    assert_eq!(fields[2]["type"], "Vec<u8>");
    assert_eq!(fields[3]["type"], "[u8;3]");
    assert_eq!(fields[4]["type"], "(f32,f32)");
}

#[test]
fn tuple_structs_enums_and_containers() {
    let document: Value = serde_json::from_str(&registry().to_json()).unwrap();

    let meters = type_of(&document, "game::Meters");
    assert_eq!(meters["kind"], "tuple_struct");
    assert_eq!(meters["fields"][0]["name"], Value::Null);
    assert_eq!(meters["fields"][0]["type"], "f32");

    let action = type_of(&document, "game::Action");
    assert_eq!(action["kind"], "enum");
    let variants = action["variants"].as_array().unwrap();
    assert_eq!(variants.len(), 3);
    assert_eq!(variants[0]["name"], "Idle");
    assert_eq!(variants[0]["kind"], "unit");
    assert_eq!(variants[0]["fields"], json!([]));
    assert_eq!(variants[1]["kind"], "tuple");
    assert_eq!(variants[1]["aliases"], json!(["Hop"]));
    assert_eq!(variants[2]["kind"], "struct");
    assert_eq!(variants[2]["fields"][1]["name"], "y");

    let list = type_of(&document, "Vec<u8>");
    assert_eq!(list["kind"], "list");
    assert_eq!(list["item"], "u8");
    let array = type_of(&document, "[u8;3]");
    assert_eq!(array["kind"], "array");
    assert_eq!(array["len"], 3);
    let tuple = type_of(&document, "(f32,f32)");
    assert_eq!(tuple["kind"], "tuple");
    let opaque = type_of(&document, "u32");
    assert_eq!(opaque["kind"], "opaque");
    assert!(opaque.get("fields").is_none());
}

#[test]
fn maps_and_sets_name_their_key_and_value_types() {
    use std::collections::{BTreeSet, HashMap};
    let mut registry = TypeRegistry::new();
    registry.register::<HashMap<String, u32>>().unwrap();
    registry.register::<BTreeSet<u8>>().unwrap();
    let document: Value = serde_json::from_str(&registry.to_json()).unwrap();
    let map = type_of(&document, "HashMap<String,u32>");
    assert_eq!(map["kind"], "map");
    assert_eq!(map["key"], "String");
    assert_eq!(map["value"], "u32");
    let set = type_of(&document, "BTreeSet<u8>");
    assert_eq!(set["kind"], "set");
    assert_eq!(set["item"], "u8");
}

#[test]
fn an_empty_registry_exports_an_empty_list() {
    let document: Value = serde_json::from_str(&TypeRegistry::new().to_json()).unwrap();
    assert_eq!(document["types"], json!([]));
}

#[test]
fn the_text_dump_lists_types_fields_and_notes() {
    let text = registry().dump();
    assert!(text.starts_with("type registry: "));
    assert!(text.contains("\ngame::Player (struct, id 0x"));
    assert!(
        text.contains(
            "  type [alias game::OldPlayer, tooltip \"The hero\", category \"Gameplay\"]\n"
        )
    );
    assert!(text.contains(
        "  field hp: u32 [alias health, tooltip \"Hit \\\"points\\\"\", range 0..100.5, readonly]\n"
    ));
    assert!(text.contains("  field name: String\n"));
    assert!(text.contains("  field cache: Vec<u8> [hidden, transient, default]\n"));
    assert!(text.contains("\ngame::Meters (tuple struct, id 0x"));
    assert!(text.contains("  field 0: f32\n"));
    assert!(text.contains("\ngame::Action (enum, id 0x"));
    assert!(text.contains("  variant Idle\n"));
    assert!(text.contains("  variant Jump [alias Hop]\n    field 0: f32\n"));
    assert!(text.contains("  variant Move\n    field x: f32\n    field y: f32\n"));
    assert!(text.contains("\nVec<u8> (list, id 0x"));
    assert!(text.contains("  item: u8\n"));
    assert!(text.contains("  item: u8, len 3\n"));
    assert!(text.contains("\nu32 (opaque value, id 0x"));
}

#[test]
fn the_dump_orders_types_by_path() {
    let text = registry().dump();
    let action = text.find("\ngame::Action ").unwrap();
    let meters = text.find("\ngame::Meters ").unwrap();
    let player = text.find("\ngame::Player ").unwrap();
    assert!(action < meters && meters < player);
}

#[test]
fn registering_only_the_roots_of_a_small_registry_counts_its_types() {
    let text = registry().dump();
    let len = registry().len();
    assert!(text.starts_with(&format!("type registry: {len} types\n")));
}
