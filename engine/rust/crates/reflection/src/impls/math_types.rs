//! The types of the `math` crate (feature `math`): vectors, matrices, quaternions, angles, geometry and the small
//! enums that go with them.
//!
//! They are written with `#[derive(Reflect)]` and `remote = ...` on *mirror* types: the mirror lists the public
//! fields (or variants) of the real type, the derive writes the implementations for the real type, and the
//! compiler checks the mirror against it (a missing or extra field, a different type or a missing variant does
//! not compile). The mirrors themselves are never used.
//!
//! Every type is reflected under the name `math::<Type>` (`math::Vec3`, `math::Quat`, `math::Degrees<f32>`, ...),
//! chosen here and independent of where `math` keeps the type inside its modules. The matrices are tuple-like in
//! spirit but are structs with the fields `x_axis`, `y_axis`, ... (the columns), as in the `math` crate.

#![allow(
    dead_code,
    reason = "the mirrors only describe the shape of the types of the math crate"
)]

use crate::Reflect;

// ---- vectors ----

#[derive(Reflect)]
#[reflect(remote = ::math::Vec2, name = "math::Vec2", Default, Clone, PartialEq, Debug)]
struct MirrorVec2 {
    x: f32,
    y: f32,
}

#[derive(Reflect)]
#[reflect(remote = ::math::Vec3, name = "math::Vec3", Default, Clone, PartialEq, Debug)]
struct MirrorVec3 {
    x: f32,
    y: f32,
    z: f32,
}

#[derive(Reflect)]
#[reflect(remote = ::math::Vec4, name = "math::Vec4", Default, Clone, PartialEq, Debug)]
struct MirrorVec4 {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
}

#[derive(Reflect)]
#[reflect(remote = ::math::DVec2, name = "math::DVec2", Default, Clone, PartialEq, Debug)]
struct MirrorDVec2 {
    x: f64,
    y: f64,
}

#[derive(Reflect)]
#[reflect(remote = ::math::DVec3, name = "math::DVec3", Default, Clone, PartialEq, Debug)]
struct MirrorDVec3 {
    x: f64,
    y: f64,
    z: f64,
}

#[derive(Reflect)]
#[reflect(remote = ::math::DVec4, name = "math::DVec4", Default, Clone, PartialEq, Debug)]
struct MirrorDVec4 {
    x: f64,
    y: f64,
    z: f64,
    w: f64,
}

#[derive(Reflect)]
#[reflect(remote = ::math::IVec2, name = "math::IVec2", Default, Clone, PartialEq, Debug, Hash)]
struct MirrorIVec2 {
    x: i32,
    y: i32,
}

#[derive(Reflect)]
#[reflect(remote = ::math::IVec3, name = "math::IVec3", Default, Clone, PartialEq, Debug, Hash)]
struct MirrorIVec3 {
    x: i32,
    y: i32,
    z: i32,
}

#[derive(Reflect)]
#[reflect(remote = ::math::IVec4, name = "math::IVec4", Default, Clone, PartialEq, Debug, Hash)]
struct MirrorIVec4 {
    x: i32,
    y: i32,
    z: i32,
    w: i32,
}

#[derive(Reflect)]
#[reflect(remote = ::math::UVec2, name = "math::UVec2", Default, Clone, PartialEq, Debug, Hash)]
struct MirrorUVec2 {
    x: u32,
    y: u32,
}

#[derive(Reflect)]
#[reflect(remote = ::math::UVec3, name = "math::UVec3", Default, Clone, PartialEq, Debug, Hash)]
struct MirrorUVec3 {
    x: u32,
    y: u32,
    z: u32,
}

#[derive(Reflect)]
#[reflect(remote = ::math::UVec4, name = "math::UVec4", Default, Clone, PartialEq, Debug, Hash)]
struct MirrorUVec4 {
    x: u32,
    y: u32,
    z: u32,
    w: u32,
}

// ---- matrices (their fields are the columns) ----

#[derive(Reflect)]
#[reflect(remote = ::math::Mat2, name = "math::Mat2", Default, Clone, PartialEq, Debug)]
struct MirrorMat2 {
    x_axis: ::math::Vec2,
    y_axis: ::math::Vec2,
}

#[derive(Reflect)]
#[reflect(remote = ::math::Mat3, name = "math::Mat3", Default, Clone, PartialEq, Debug)]
struct MirrorMat3 {
    x_axis: ::math::Vec3,
    y_axis: ::math::Vec3,
    z_axis: ::math::Vec3,
}

#[derive(Reflect)]
#[reflect(remote = ::math::Mat4, name = "math::Mat4", Default, Clone, PartialEq, Debug)]
struct MirrorMat4 {
    x_axis: ::math::Vec4,
    y_axis: ::math::Vec4,
    z_axis: ::math::Vec4,
    w_axis: ::math::Vec4,
}

#[derive(Reflect)]
#[reflect(remote = ::math::DMat2, name = "math::DMat2", Default, Clone, PartialEq, Debug)]
struct MirrorDMat2 {
    x_axis: ::math::DVec2,
    y_axis: ::math::DVec2,
}

#[derive(Reflect)]
#[reflect(remote = ::math::DMat3, name = "math::DMat3", Default, Clone, PartialEq, Debug)]
struct MirrorDMat3 {
    x_axis: ::math::DVec3,
    y_axis: ::math::DVec3,
    z_axis: ::math::DVec3,
}

#[derive(Reflect)]
#[reflect(remote = ::math::DMat4, name = "math::DMat4", Default, Clone, PartialEq, Debug)]
struct MirrorDMat4 {
    x_axis: ::math::DVec4,
    y_axis: ::math::DVec4,
    z_axis: ::math::DVec4,
    w_axis: ::math::DVec4,
}

// ---- quaternions ----

#[derive(Reflect)]
#[reflect(remote = ::math::Quat, name = "math::Quat", Default, Clone, PartialEq, Debug)]
struct MirrorQuat {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
}

#[derive(Reflect)]
#[reflect(remote = ::math::DQuat, name = "math::DQuat", Default, Clone, PartialEq, Debug)]
struct MirrorDQuat {
    x: f64,
    y: f64,
    z: f64,
    w: f64,
}

// ---- angles (generic over their scalar) ----

#[derive(Reflect)]
#[reflect(remote = ::math::Degrees, name = "math::Degrees")]
struct MirrorDegrees<T>(T);

#[derive(Reflect)]
#[reflect(remote = ::math::Radians, name = "math::Radians")]
struct MirrorRadians<T>(T);

// ---- geometry ----

#[derive(Reflect)]
#[reflect(remote = ::math::Aabb2, name = "math::Aabb2", Clone, PartialEq, Debug)]
struct MirrorAabb2 {
    min: ::math::Vec2,
    max: ::math::Vec2,
}

#[derive(Reflect)]
#[reflect(remote = ::math::Aabb3, name = "math::Aabb3", Clone, PartialEq, Debug)]
struct MirrorAabb3 {
    min: ::math::Vec3,
    max: ::math::Vec3,
}

#[derive(Reflect)]
#[reflect(remote = ::math::Sphere, name = "math::Sphere", Clone, PartialEq, Debug)]
struct MirrorSphere {
    center: ::math::Vec3,
    radius: f32,
}

#[derive(Reflect)]
#[reflect(remote = ::math::Plane, name = "math::Plane", Clone, PartialEq, Debug)]
struct MirrorPlane {
    normal: ::math::Vec3,
    d: f32,
}

#[derive(Reflect)]
#[reflect(remote = ::math::Ray, name = "math::Ray", Clone, PartialEq, Debug)]
struct MirrorRay {
    origin: ::math::Vec3,
    direction: ::math::Vec3,
}

#[derive(Reflect)]
#[reflect(
    remote = ::math::Transform,
    name = "math::Transform",
    Default,
    Clone,
    PartialEq,
    Debug
)]
struct MirrorTransform {
    translation: ::math::Vec3,
    rotation: ::math::Quat,
    scale: ::math::Vec3,
}

#[derive(Reflect)]
#[reflect(remote = ::math::Frustum, name = "math::Frustum", Clone, PartialEq, Debug)]
struct MirrorFrustum {
    planes: [::math::Plane; 6],
}

#[derive(Reflect)]
#[reflect(remote = ::math::DAabb2, name = "math::DAabb2", Clone, PartialEq, Debug)]
struct MirrorDAabb2 {
    min: ::math::DVec2,
    max: ::math::DVec2,
}

#[derive(Reflect)]
#[reflect(remote = ::math::DAabb3, name = "math::DAabb3", Clone, PartialEq, Debug)]
struct MirrorDAabb3 {
    min: ::math::DVec3,
    max: ::math::DVec3,
}

#[derive(Reflect)]
#[reflect(remote = ::math::DSphere, name = "math::DSphere", Clone, PartialEq, Debug)]
struct MirrorDSphere {
    center: ::math::DVec3,
    radius: f64,
}

#[derive(Reflect)]
#[reflect(remote = ::math::DPlane, name = "math::DPlane", Clone, PartialEq, Debug)]
struct MirrorDPlane {
    normal: ::math::DVec3,
    d: f64,
}

#[derive(Reflect)]
#[reflect(remote = ::math::DRay, name = "math::DRay", Clone, PartialEq, Debug)]
struct MirrorDRay {
    origin: ::math::DVec3,
    direction: ::math::DVec3,
}

#[derive(Reflect)]
#[reflect(
    remote = ::math::DTransform,
    name = "math::DTransform",
    Default,
    Clone,
    PartialEq,
    Debug
)]
struct MirrorDTransform {
    translation: ::math::DVec3,
    rotation: ::math::DQuat,
    scale: ::math::DVec3,
}

#[derive(Reflect)]
#[reflect(remote = ::math::DFrustum, name = "math::DFrustum", Clone, PartialEq, Debug)]
struct MirrorDFrustum {
    planes: [::math::DPlane; 6],
}

// ---- enums ----

#[derive(Reflect)]
#[reflect(remote = ::math::EulerRot, name = "math::EulerRot", Clone, PartialEq, Debug, Hash)]
#[allow(
    clippy::upper_case_acronyms,
    reason = "the names are those of the math crate: XYZ, ZYX, ..."
)]
enum MirrorEulerRot {
    XYZ,
    XZY,
    YXZ,
    YZX,
    ZXY,
    ZYX,
    XYX,
    XZX,
    YXY,
    YZY,
    ZXZ,
    ZYZ,
    XYZEx,
    XZYEx,
    YXZEx,
    YZXEx,
    ZXYEx,
    ZYXEx,
    XYXEx,
    XZXEx,
    YXYEx,
    YZYEx,
    ZXZEx,
    ZYZEx,
}

#[derive(Reflect)]
#[reflect(
    remote = ::math::Containment,
    name = "math::Containment",
    Clone,
    PartialEq,
    Debug,
    Hash
)]
enum MirrorContainment {
    Outside,
    Intersecting,
    Inside,
}
