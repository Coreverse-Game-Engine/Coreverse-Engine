//! Opaque values of the standard library and of other crates: `Cow<'static, str>`, `PathBuf`, the ids and small
//! numeric types of `ccore`, and (with the `math` feature) `F16`.
//!
//! "Opaque" means reflection does not look inside: they are one value, compared, cloned and replaced as a
//! whole. That is the only possible form for types with private fields (an id, a byte count), because a
//! reflected field must be readable and writable through a reference. A serializer writes them through type data
//! of its own, or through the `Display`/`FromStr` of the type.

use std::borrow::Cow;
use std::path::PathBuf;

use ccore::id::{GenerationId, UuidId};
use ccore::types::{ByteSize, FrameNumber, Timestamp};

use super::opaque::impl_opaque;
use crate::cell::TypeInfoCell;
use crate::info::{OpaqueInfo, TypeInfo};
use crate::key::TypeKey;
use crate::reflect::{Reflect, ReflectMut, ReflectRef, Typed};
use crate::registry::TypeRegistration;
use crate::type_data::{
    FromType, ReflectClone, ReflectDebug, ReflectDefault, ReflectHash, ReflectPartialEq,
};

impl_opaque! {
    Cow<'static, str> => "Cow<str>": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    PathBuf => "PathBuf": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    GenerationId => "ccore::GenerationId": [ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    UuidId => "ccore::UuidId": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    ByteSize => "ccore::ByteSize": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    FrameNumber => "ccore::FrameNumber": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    Timestamp => "ccore::Timestamp": [ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
}

// `F16` is neither `Eq` nor `Hash` (it compares like a float).
#[cfg(feature = "math")]
impl_opaque! {
    ::math::F16 => "math::F16": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug],
}
