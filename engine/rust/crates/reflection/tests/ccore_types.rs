//! R6 tests: the engine types of `ccore` (`Version`, `Rect<T>`, `Color`, the ids, the counters, `Handle<T>`).

use ccore::id::{GenerationId, UuidId};
use ccore::types::{ByteSize, Color, FrameNumber, Rect, Timestamp};
use ccore::{Handle, Version, WeakHandle};
use reflection::{
    DynamicStruct, GetPath, Reflect, ReflectDefault, ReflectKind, ReflectPartialEq, ReflectRef,
    TypeRegistry, Typed,
};

#[derive(Reflect)]
struct Image {
    width: u32,
}

#[derive(Reflect)]
struct Mesh {
    vertices: u32,
}

#[derive(Reflect)]
struct Sprite {
    image: Handle<Image>,
    tint: Color,
    bounds: Rect<f32>,
}

#[test]
fn version_is_a_struct() {
    let version = Version {
        major: 1,
        minor: 2,
        patch: 3,
    };
    assert_eq!(Version::static_type_info().path(), "ccore::Version");
    assert_eq!(version.kind(), ReflectKind::Struct);
    assert_eq!(*version.get_path::<u32>("minor").unwrap(), 2);

    let mut copy = Version::default();
    *copy.get_path_mut::<u32>("patch").unwrap() = 9;
    assert_eq!(copy.patch, 9);
}

#[test]
fn version_is_built_from_a_dynamic_value() {
    let mut patch = DynamicStruct::new();
    patch.insert("major", 4_u32);
    patch.insert("minor", 5_u32);
    patch.insert("patch", 6_u32);
    let version = Version::from_reflect(&patch).unwrap();
    assert_eq!(
        version,
        Version {
            major: 4,
            minor: 5,
            patch: 6
        }
    );
}

#[test]
fn rect_is_generic_over_its_numbers() {
    assert_eq!(Rect::<f32>::static_type_info().path(), "ccore::Rect<f32>");
    assert_eq!(Rect::<i32>::static_type_info().path(), "ccore::Rect<i32>");
    let rect = Rect::new(1.0_f32, 2.0, 30.0, 40.0);
    assert_eq!(*rect.get_path::<f32>("width").unwrap(), 30.0);
    assert_eq!(*rect.get_path::<f32>("y").unwrap(), 2.0);
    let nested = Rect::new(
        Rect::new(1_u8, 2, 3, 4),
        Rect::new(5, 6, 7, 8),
        Rect::default(),
        Rect::default(),
    );
    assert_eq!(*nested.get_path::<u8>("y.height").unwrap(), 8);
    assert_eq!(
        <Rect<Rect<u8>>>::static_type_info().path(),
        "ccore::Rect<ccore::Rect<u8>>"
    );
}

#[test]
fn color_is_a_struct_with_default_and_hash_data() {
    let color = Color::rgb(10, 20, 30);
    assert_eq!(*color.get_path::<u8>("g").unwrap(), 20);
    assert_eq!(*color.get_path::<u8>("a").unwrap(), 255);
    let mut registry = TypeRegistry::new();
    registry.register::<Color>().unwrap();
    assert!(registry.data::<Color, ReflectDefault>().is_some());
    assert!(registry.data::<Color, ReflectPartialEq>().is_some());
}

#[test]
fn ids_and_counters_are_opaque_values() {
    assert_eq!(GenerationId::new(1, 2).kind(), ReflectKind::Opaque);
    assert_eq!(UuidId::nil().kind(), ReflectKind::Opaque);
    assert_eq!(ByteSize::from_bytes(3).kind(), ReflectKind::Opaque);
    assert_eq!(FrameNumber::new(3).kind(), ReflectKind::Opaque);
    // not `Timestamp::now()`: Miri's isolation refuses to read the clock
    assert_eq!(Timestamp::from_millis(1_000).kind(), ReflectKind::Opaque);
    assert_eq!(
        GenerationId::static_type_info().path(),
        "ccore::GenerationId"
    );
    assert_eq!(UuidId::static_type_info().path(), "ccore::UuidId");
    assert_eq!(ByteSize::static_type_info().path(), "ccore::ByteSize");
    assert_eq!(FrameNumber::static_type_info().path(), "ccore::FrameNumber");
    assert_eq!(Timestamp::static_type_info().path(), "ccore::Timestamp");
}

#[test]
fn opaque_values_are_replaced_and_cloned_as_a_whole() {
    let mut id = GenerationId::new(1, 2);
    id.try_replace(&GenerationId::new(7, 8)).unwrap();
    assert_eq!(id, GenerationId::new(7, 8));

    let snapshot = ByteSize::from_bytes(1536).clone_value().unwrap();
    assert_eq!(
        ByteSize::from_reflect(&*snapshot),
        Some(ByteSize::from_bytes(1536))
    );

    // a value of another type is refused and changes nothing
    assert!(id.try_replace(&5_u32).is_err());
    assert_eq!(id, GenerationId::new(7, 8));
}

#[test]
fn handles_are_named_after_the_type_they_point_at() {
    let image = Handle::<Image>::static_type_info().path();
    let mesh = Handle::<Mesh>::static_type_info().path();
    assert!(
        image.starts_with("ccore::Handle<") && image.ends_with("::Image>"),
        "{image}"
    );
    assert!(
        mesh.starts_with("ccore::Handle<") && mesh.ends_with("::Mesh>"),
        "{mesh}"
    );
    assert_ne!(image, mesh);
    let weak = WeakHandle::<Image>::static_type_info().path();
    assert!(weak.starts_with("ccore::WeakHandle<"), "{weak}");
}

#[test]
fn handles_are_opaque_copies() {
    let mut handle = Handle::<Image>::new(3, 4);
    assert_eq!(handle.kind(), ReflectKind::Opaque);
    let copy = handle.clone_value().unwrap();
    assert_eq!(
        Handle::<Image>::from_reflect(&*copy),
        Some(Handle::new(3, 4))
    );

    handle.try_replace(&Handle::<Image>::new(9, 1)).unwrap();
    assert_eq!(handle.id(), GenerationId::new(9, 1));

    let weak = handle.downgrade();
    let again = WeakHandle::<Image>::from_reflect(&weak).unwrap();
    assert_eq!(again.id(), weak.id());
    assert!(matches!(weak.reflect_ref(), ReflectRef::Opaque(_)));
}

#[test]
fn a_handle_of_another_type_is_not_accepted() {
    let mut handle = Handle::<Image>::new(1, 1);
    let other = Handle::<Mesh>::new(2, 2);
    assert!(handle.try_replace(&other).is_err());
    assert_eq!(handle.id(), GenerationId::new(1, 1));
}

#[test]
fn engine_types_work_as_fields_and_are_registered_through_them() {
    let mut registry = TypeRegistry::new();
    registry.register::<Sprite>().unwrap();
    assert!(registry.contains::<Handle<Image>>());
    assert!(registry.contains::<Color>());
    assert!(registry.contains::<Rect<f32>>());

    let sprite = Sprite {
        image: Handle::new(5, 6),
        tint: Color::rgb(1, 2, 3),
        bounds: Rect::new(0.0, 0.0, 16.0, 16.0),
    };
    assert_eq!(
        sprite
            .get_path::<Handle<Image>>("image")
            .unwrap()
            .id()
            .index(),
        5
    );
    assert_eq!(*sprite.get_path::<u8>("tint.b").unwrap(), 3);
    assert_eq!(*sprite.get_path::<f32>("bounds.width").unwrap(), 16.0);
}

#[test]
fn the_ccore_structs_are_collected_from_inventory() {
    let registry = TypeRegistry::from_inventory().unwrap();
    assert!(registry.contains::<Version>());
    assert!(registry.contains::<Color>());
    assert!(registry.get_by_path("ccore::Version").is_some());
    let default = registry.create_default("ccore::Version").unwrap();
    assert_eq!(default.downcast_ref::<Version>(), Some(&Version::default()));
}
