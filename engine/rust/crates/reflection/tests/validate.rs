//! R7 tests: `TypeRegistry::validate`, `register_without_dependencies` and `register_dependencies`.

use std::collections::HashMap;

use reflection::{Reflect, TypeRegistry, Typed, ValidationIssue};

#[derive(Reflect)]
#[reflect(name = "t::Leaf")]
struct Leaf {
    value: u32,
}

#[derive(Reflect)]
#[reflect(name = "t::Holder")]
struct Holder {
    items: Vec<Leaf>,
    by_name: HashMap<String, Leaf>,
}

#[derive(Reflect)]
#[reflect(name = "t::Shape")]
enum Shape {
    Empty,
    Circle(Leaf),
    Rect { w: f32, leaf: Leaf },
}

#[derive(Reflect)]
#[reflect(name = "t::Pair")]
struct Pair(Leaf, u8);

#[derive(Reflect)]
#[reflect(name = "t::Renamed", alias = "t::OldRenamed")]
struct Renamed {
    #[reflect(rename = "hp", alias = "health", alias = "life")]
    hp: u32,
    mana: u32,
}

#[test]
fn a_registry_filled_with_register_is_valid() {
    let mut registry = TypeRegistry::new();
    registry.register::<Holder>().unwrap();
    registry.register::<Shape>().unwrap();
    registry.register::<Pair>().unwrap();
    registry.register::<Renamed>().unwrap();
    assert!(registry.validate().is_empty());
}

#[test]
fn an_empty_registry_is_valid() {
    assert!(TypeRegistry::new().validate().is_empty());
}

#[test]
fn the_inventory_registry_is_valid() {
    let registry = TypeRegistry::from_inventory().unwrap();
    assert!(registry.len() >= 5);
    assert!(registry.validate().is_empty());
}

#[test]
fn a_struct_registered_alone_reports_the_missing_types_of_its_fields() {
    let mut registry = TypeRegistry::new();
    registry.register_without_dependencies::<Holder>().unwrap();
    assert_eq!(registry.len(), 1);
    assert_eq!(
        registry.validate(),
        [
            ValidationIssue::UnregisteredType {
                owner: "t::Holder",
                location: "field `items`".to_string(),
                dependency: "Vec<t::Leaf>",
            },
            ValidationIssue::UnregisteredType {
                owner: "t::Holder",
                location: "field `by_name`".to_string(),
                dependency: "HashMap<String,t::Leaf>",
            },
        ]
    );
}

#[test]
fn the_messages_say_where_and_what() {
    let mut registry = TypeRegistry::new();
    registry.register_without_dependencies::<Holder>().unwrap();
    let issue = &registry.validate()[0];
    assert_eq!(issue.owner(), "t::Holder");
    assert_eq!(
        issue.to_string(),
        "`t::Holder`: the field `items` has the type `Vec<t::Leaf>`, which is not registered"
    );
}

#[test]
fn enum_variant_and_tuple_fields_are_located() {
    let mut registry = TypeRegistry::new();
    registry.register_without_dependencies::<Shape>().unwrap();
    registry.register_without_dependencies::<Pair>().unwrap();
    let texts: Vec<String> = registry
        .validate()
        .iter()
        .map(ToString::to_string)
        .collect();
    // Ordered by the path of the owner (`t::Pair` before `t::Shape`), then by position.
    assert_eq!(
        texts,
        [
            "`t::Pair`: the field 0 has the type `t::Leaf`, which is not registered",
            "`t::Pair`: the field 1 has the type `u8`, which is not registered",
            "`t::Shape`: the variant `Circle`, field 0 has the type `t::Leaf`, which is not registered",
            "`t::Shape`: the variant `Rect`, field `w` has the type `f32`, which is not registered",
            "`t::Shape`: the variant `Rect`, field `leaf` has the type `t::Leaf`, which is not registered",
        ]
    );
}

#[test]
fn containers_report_their_item_key_and_value_types() {
    let mut registry = TypeRegistry::new();
    registry
        .register_without_dependencies::<Vec<Leaf>>()
        .unwrap();
    registry
        .register_without_dependencies::<HashMap<String, Leaf>>()
        .unwrap();
    let texts: Vec<String> = registry
        .validate()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        texts,
        [
            "`HashMap<String,t::Leaf>`: the key type has the type `String`, which is not registered",
            "`HashMap<String,t::Leaf>`: the value type has the type `t::Leaf`, which is not registered",
            "`Vec<t::Leaf>`: the item type has the type `t::Leaf`, which is not registered",
        ]
    );
}

#[test]
fn register_dependencies_closes_the_registry() {
    let mut registry = TypeRegistry::new();
    registry.register_without_dependencies::<Holder>().unwrap();
    registry.register_dependencies().unwrap();
    assert!(registry.validate().is_empty());
    assert!(registry.contains::<Holder>());
    assert!(registry.contains::<Vec<Leaf>>());
    assert!(registry.contains::<HashMap<String, Leaf>>());
    assert!(registry.contains::<Leaf>());
    assert!(registry.contains::<String>());
    assert!(registry.contains::<u32>());
    let size = registry.len();
    // A second call has nothing to add.
    registry.register_dependencies().unwrap();
    assert_eq!(registry.len(), size);
}

#[test]
fn registering_a_type_that_is_there_does_not_add_its_dependencies() {
    // `register` leaves a registered type as it is, so a shallow registration is not completed by it.
    let mut registry = TypeRegistry::new();
    registry.register_without_dependencies::<Pair>().unwrap();
    registry.register::<Pair>().unwrap();
    assert_eq!(registry.len(), 1);
    assert_eq!(registry.validate().len(), 2);
    registry.register_dependencies().unwrap();
    assert!(registry.validate().is_empty());
}

#[test]
fn derived_names_and_aliases_pass_the_name_checks() {
    let mut registry = TypeRegistry::new();
    registry.register::<Renamed>().unwrap();
    assert!(registry.validate().is_empty());
    assert!(Renamed::static_type_info().validate_names().is_empty());
}
