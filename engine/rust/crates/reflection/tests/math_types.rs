//! R6 tests: the types of the `math` crate (feature `math`): vectors, matrices, quaternions, angles, geometry
//! and the small enums.

#![cfg(feature = "math")]

use math::{
    Aabb2, Aabb3, Containment, DAabb2, DAabb3, DFrustum, DMat2, DMat3, DMat4, DPlane, DQuat, DRay,
    DSphere, DTransform, DVec2, DVec3, DVec4, Degrees, EulerRot, F16, Frustum, IVec2, IVec3, IVec4,
    Mat2, Mat3, Mat4, Plane, Quat, Radians, Ray, Sphere, Transform, UVec2, UVec3, UVec4, Vec2,
    Vec3, Vec4,
};
use reflection::{
    DynamicStruct, GetPath, Reflect, ReflectDefault, ReflectKind, ReflectRef, TypeRegistry, Typed,
};

/// Checks, recursively, that the values inside `value` are of the types its description declares: this is what
/// ties the mirrors of the derive to the real types.
fn shape_matches(value: &dyn Reflect) {
    let name = value.type_info().path();
    match value.reflect_ref() {
        ReflectRef::Struct(view) => {
            let info = value.type_info().as_struct().unwrap();
            for index in 0..view.field_len() {
                let field = view.field_at(index).unwrap();
                let declared = info.field_at(index).unwrap().ty().info();
                assert_eq!(
                    field.type_info().path(),
                    declared.path(),
                    "{name} field {index}"
                );
                shape_matches(field);
            }
            assert!(info.field_at(view.field_len()).is_none(), "{name}");
        }
        ReflectRef::TupleStruct(view) => {
            let info = value.type_info().as_tuple_struct().unwrap();
            for index in 0..view.field_len() {
                let field = view.field(index).unwrap();
                let declared = info.field_at(index).unwrap().ty().info();
                assert_eq!(
                    field.type_info().path(),
                    declared.path(),
                    "{name} field {index}"
                );
                shape_matches(field);
            }
            assert!(info.field_at(view.field_len()).is_none(), "{name}");
        }
        ReflectRef::Array(view) => {
            for item in view.iter() {
                shape_matches(item);
            }
        }
        _ => {}
    }
}

fn plane() -> Plane {
    Plane {
        normal: Vec3::Y,
        d: 2.0,
    }
}

fn dplane() -> DPlane {
    DPlane {
        normal: DVec3::Y,
        d: 2.0,
    }
}

#[test]
fn every_type_has_the_shape_of_its_description() {
    let values: Vec<Box<dyn Reflect>> = vec![
        Box::new(Vec2::new(1.0, 2.0)),
        Box::new(Vec3::new(1.0, 2.0, 3.0)),
        Box::new(Vec4::new(1.0, 2.0, 3.0, 4.0)),
        Box::new(DVec2::new(1.0, 2.0)),
        Box::new(DVec3::new(1.0, 2.0, 3.0)),
        Box::new(DVec4::new(1.0, 2.0, 3.0, 4.0)),
        Box::new(IVec2::new(1, 2)),
        Box::new(IVec3::new(1, 2, 3)),
        Box::new(IVec4::new(1, 2, 3, 4)),
        Box::new(UVec2::new(1, 2)),
        Box::new(UVec3::new(1, 2, 3)),
        Box::new(UVec4::new(1, 2, 3, 4)),
        Box::new(Mat2::IDENTITY),
        Box::new(Mat3::IDENTITY),
        Box::new(Mat4::IDENTITY),
        Box::new(DMat2::IDENTITY),
        Box::new(DMat3::IDENTITY),
        Box::new(DMat4::IDENTITY),
        Box::new(Quat::IDENTITY),
        Box::new(DQuat::IDENTITY),
        Box::new(Degrees::new(90.0_f32)),
        Box::new(Degrees::new(90.0_f64)),
        Box::new(Radians::new(1.0_f32)),
        Box::new(Radians::new(1.0_f64)),
        Box::new(Aabb2 {
            min: Vec2::ZERO,
            max: Vec2::ONE,
        }),
        Box::new(Aabb3 {
            min: Vec3::ZERO,
            max: Vec3::ONE,
        }),
        Box::new(DAabb2 {
            min: DVec2::ZERO,
            max: DVec2::ONE,
        }),
        Box::new(DAabb3 {
            min: DVec3::ZERO,
            max: DVec3::ONE,
        }),
        Box::new(Sphere {
            center: Vec3::ZERO,
            radius: 1.0,
        }),
        Box::new(DSphere {
            center: DVec3::ZERO,
            radius: 1.0,
        }),
        Box::new(plane()),
        Box::new(dplane()),
        Box::new(Ray {
            origin: Vec3::ZERO,
            direction: Vec3::X,
        }),
        Box::new(DRay {
            origin: DVec3::ZERO,
            direction: DVec3::X,
        }),
        Box::new(Transform::default()),
        Box::new(DTransform::default()),
        Box::new(Frustum {
            planes: [plane(); 6],
        }),
        Box::new(DFrustum {
            planes: [dplane(); 6],
        }),
    ];
    assert_eq!(values.len(), 38);
    for value in &values {
        shape_matches(&**value);
    }
}

#[test]
fn names_are_stable_and_independent_of_the_module_layout() {
    assert_eq!(Vec3::static_type_info().path(), "math::Vec3");
    assert_eq!(DVec2::static_type_info().path(), "math::DVec2");
    assert_eq!(IVec4::static_type_info().path(), "math::IVec4");
    assert_eq!(Mat4::static_type_info().path(), "math::Mat4");
    assert_eq!(DQuat::static_type_info().path(), "math::DQuat");
    assert_eq!(Transform::static_type_info().path(), "math::Transform");
    assert_eq!(DFrustum::static_type_info().path(), "math::DFrustum");
    assert_eq!(Aabb3::static_type_info().path(), "math::Aabb3");
    assert_eq!(EulerRot::static_type_info().path(), "math::EulerRot");
    assert_eq!(Containment::static_type_info().path(), "math::Containment");
    assert_eq!(F16::static_type_info().path(), "math::F16");
    assert_eq!(
        <Degrees<f32>>::static_type_info().path(),
        "math::Degrees<f32>"
    );
    assert_eq!(
        <Radians<f64>>::static_type_info().path(),
        "math::Radians<f64>"
    );
}

#[test]
fn vectors_are_structs_with_named_components() {
    let mut v = Vec3::new(1.0, 2.0, 3.0);
    assert_eq!(v.kind(), ReflectKind::Struct);
    assert_eq!(*v.get_path::<f32>("y").unwrap(), 2.0);
    *v.get_path_mut::<f32>("z").unwrap() = 9.0;
    assert_eq!(v, Vec3::new(1.0, 2.0, 9.0));

    let mut p = IVec2::new(1, 2);
    *p.get_path_mut::<i32>("x").unwrap() = -4;
    assert_eq!(p, IVec2::new(-4, 2));
}

#[test]
fn a_vector_is_replaced_and_built_from_a_dynamic_value() {
    let mut v = Vec3::ZERO;
    v.try_replace(&Vec3::new(1.0, 2.0, 3.0)).unwrap();
    assert_eq!(v, Vec3::new(1.0, 2.0, 3.0));
    // a vector of another size is refused
    assert!(v.try_replace(&Vec2::new(5.0, 6.0)).is_err());
    assert_eq!(v, Vec3::new(1.0, 2.0, 3.0));

    let mut patch = DynamicStruct::new();
    patch.insert("x", 7.0_f32);
    patch.insert("y", 8.0_f32);
    patch.insert("z", 9.0_f32);
    assert_eq!(Vec3::from_reflect(&patch), Some(Vec3::new(7.0, 8.0, 9.0)));
}

#[test]
fn matrices_are_made_of_their_columns() {
    let m = Mat4::IDENTITY;
    assert_eq!(*m.get_path::<f32>("x_axis.x").unwrap(), 1.0);
    assert_eq!(*m.get_path::<f32>("w_axis.w").unwrap(), 1.0);
    assert_eq!(*m.get_path::<f32>("w_axis.x").unwrap(), 0.0);
    assert_eq!(*m.get_path::<Vec4>("y_axis").unwrap(), Vec4::Y);

    let m2 = DMat2::IDENTITY;
    assert_eq!(*m2.get_path::<f64>("y_axis.y").unwrap(), 1.0);
    assert!(m2.get_path::<f64>("z_axis.x").is_err());
}

#[test]
fn quaternions_and_transforms_have_nested_paths() {
    let mut t = Transform {
        translation: Vec3::new(1.0, 2.0, 3.0),
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };
    assert_eq!(*t.get_path::<f32>("translation.y").unwrap(), 2.0);
    assert_eq!(*t.get_path::<f32>("rotation.w").unwrap(), 1.0);
    *t.get_path_mut::<f32>("scale.z").unwrap() = 5.0;
    assert_eq!(t.scale, Vec3::new(1.0, 1.0, 5.0));
}

#[test]
fn geometry_is_reflected_through_its_fields() {
    let frustum = Frustum {
        planes: [plane(); 6],
    };
    assert_eq!(*frustum.get_path::<f32>("planes[2].d").unwrap(), 2.0);
    assert_eq!(*frustum.get_path::<f32>("planes[5].normal.y").unwrap(), 1.0);
    assert!(frustum.get_path::<f32>("planes[6].d").is_err());

    let ray = DRay {
        origin: DVec3::new(1.0, 2.0, 3.0),
        direction: DVec3::X,
    };
    assert_eq!(*ray.get_path::<f64>("origin.z").unwrap(), 3.0);

    let aabb = Aabb2 {
        min: Vec2::new(-1.0, -2.0),
        max: Vec2::new(3.0, 4.0),
    };
    assert_eq!(*aabb.get_path::<f32>("max.y").unwrap(), 4.0);
}

#[test]
fn angles_are_tuple_structs_over_their_scalar() {
    let angle = Degrees::new(90.0_f32);
    assert_eq!(angle.kind(), ReflectKind::TupleStruct);
    let ReflectRef::TupleStruct(view) = angle.reflect_ref() else {
        panic!("not a tuple struct");
    };
    assert_eq!(view.field(0).unwrap().downcast_ref::<f32>(), Some(&90.0));

    let mut radians = Radians::new(1.0_f64);
    radians.try_replace(&Radians::new(2.0_f64)).unwrap();
    assert_eq!(radians, Radians::new(2.0));
    // `try_replace` is structural, like `from_reflect`: it accepts any tuple struct with one compatible field, so a
    // `Degrees` is accepted too, and its number is copied as it is (there is no conversion of units).
}

#[test]
fn f16_is_an_opaque_value() {
    let mut half = F16::from_f32(1.5);
    assert_eq!(half.kind(), ReflectKind::Opaque);
    half.try_replace(&F16::MAX).unwrap();
    assert_eq!(half.to_f32(), 65504.0);
    let copy = half.clone_value().unwrap();
    assert_eq!(F16::from_reflect(&*copy).map(F16::to_f32), Some(65504.0));
}

const EULER: [EulerRot; 24] = [
    EulerRot::XYZ,
    EulerRot::XZY,
    EulerRot::YXZ,
    EulerRot::YZX,
    EulerRot::ZXY,
    EulerRot::ZYX,
    EulerRot::XYX,
    EulerRot::XZX,
    EulerRot::YXY,
    EulerRot::YZY,
    EulerRot::ZXZ,
    EulerRot::ZYZ,
    EulerRot::XYZEx,
    EulerRot::XZYEx,
    EulerRot::YXZEx,
    EulerRot::YZXEx,
    EulerRot::ZXYEx,
    EulerRot::ZYXEx,
    EulerRot::XYXEx,
    EulerRot::XZXEx,
    EulerRot::YXYEx,
    EulerRot::YZYEx,
    EulerRot::ZXZEx,
    EulerRot::ZYZEx,
];

#[test]
fn every_euler_order_is_a_unit_variant_with_its_own_name() {
    let info = EulerRot::static_type_info().as_enum().unwrap();
    for (index, order) in EULER.iter().enumerate() {
        let ReflectRef::Enum(view) = order.reflect_ref() else {
            panic!("not an enum");
        };
        assert_eq!(view.variant_name(), format!("{order:?}"));
        assert_eq!(info.variant(view.variant_name()).unwrap().index(), index);
        assert_eq!(EulerRot::from_reflect(order), Some(*order));
    }
    assert!(info.variant_at(24).is_none());
}

#[test]
fn containment_is_an_enum() {
    for value in [
        Containment::Outside,
        Containment::Intersecting,
        Containment::Inside,
    ] {
        let snapshot = value.clone_value().unwrap();
        assert_eq!(Containment::from_reflect(&*snapshot), Some(value));
    }
    assert_eq!(Containment::static_type_info().kind(), ReflectKind::Enum);
}

#[test]
fn the_math_types_are_collected_from_inventory() {
    let registry = TypeRegistry::from_inventory().unwrap();
    assert!(registry.contains::<Vec3>());
    assert!(registry.contains::<Mat4>());
    assert!(registry.contains::<Quat>());
    assert!(registry.contains::<Transform>());
    assert!(registry.contains::<EulerRot>());
    assert!(registry.get_by_path("math::Vec3").is_some());
    assert!(registry.get_by_path("math::DFrustum").is_some());
    // found through the fields of `Frustum` and `Transform`
    assert!(registry.contains::<[Plane; 6]>());
    assert!(registry.contains::<f32>());
}

#[test]
fn registered_types_can_be_created_by_name() {
    let registry = TypeRegistry::from_inventory().unwrap();
    let identity = registry.create_default("math::Mat4").unwrap();
    assert_eq!(identity.downcast_ref::<Mat4>(), Some(&Mat4::default()));
    let zero = registry.create_default("math::UVec3").unwrap();
    assert_eq!(zero.downcast_ref::<UVec3>(), Some(&UVec3::ZERO));
    assert!(registry.data::<Vec3, ReflectDefault>().is_some());
    // no `Default` for geometry shapes
    assert!(registry.data::<Sphere, ReflectDefault>().is_none());
}
