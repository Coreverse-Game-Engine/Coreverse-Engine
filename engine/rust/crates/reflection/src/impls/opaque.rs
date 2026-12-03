//! Numbers, `bool`, `char`, `String` and `()`: values reflection does not look into.
//!
//! Each registers the type data of the standard traits it implements: `ReflectDefault`, `ReflectClone`,
//! `ReflectPartialEq` and `ReflectDebug` for all, `ReflectHash` for all but the floats.

use crate::cell::TypeInfoCell;
use crate::info::{OpaqueInfo, TypeInfo};
use crate::key::TypeKey;
use crate::reflect::{Reflect, ReflectMut, ReflectRef, Typed};
use crate::registry::TypeRegistration;
use crate::type_data::{
    FromType, ReflectClone, ReflectDebug, ReflectDefault, ReflectHash, ReflectPartialEq,
};

macro_rules! impl_opaque {
    ($($ty:ty => $path:literal : [$($data:ident),*]),+ $(,)?) => {
        $(
            impl Typed for $ty {
                fn static_type_info() -> &'static TypeInfo {
                    static CELL: TypeInfoCell = TypeInfoCell::new();
                    CELL.get_or_init(|| {
                        TypeInfo::Opaque(OpaqueInfo::new::<$ty>(TypeKey::new($path)))
                    })
                }

                #[allow(unused_variables)]
                fn register_type_data(registration: &mut TypeRegistration) {
                    $(
                        registration.insert_data(<$data as FromType<$ty>>::from_type());
                    )*
                }

                fn from_reflect(value: &dyn Reflect) -> Option<Self> {
                    value.downcast_ref::<$ty>().cloned()
                }
            }

            impl Reflect for $ty {
                crate::impl_reflect_boilerplate!();

                #[allow(clippy::unit_arg)]
                fn opaque_clone(&self) -> Option<Box<dyn Reflect>> {
                    Some(Box::new(Clone::clone(self)))
                }

                #[allow(clippy::unit_cmp)]
                fn opaque_eq(&self, other: &dyn Reflect) -> Option<bool> {
                    Some(
                        other
                            .downcast_ref::<$ty>()
                            .is_some_and(|other| self == other),
                    )
                }

                fn reflect_ref(&self) -> ReflectRef<'_> {
                    ReflectRef::Opaque(self)
                }

                fn reflect_mut(&mut self) -> ReflectMut<'_> {
                    ReflectMut::Opaque(self)
                }
            }
        )+
    };
}

// Also used by `foreign.rs` for opaque values of other crates (that module imports the same names).
pub(super) use impl_opaque;

impl_opaque! {
    () => "()": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    bool => "bool": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    char => "char": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    u8 => "u8": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    u16 => "u16": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    u32 => "u32": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    u64 => "u64": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    u128 => "u128": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    usize => "usize": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    i8 => "i8": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    i16 => "i16": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    i32 => "i32": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    i64 => "i64": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    i128 => "i128": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    isize => "isize": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
    f32 => "f32": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug],
    f64 => "f64": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug],
    String => "String": [ReflectDefault, ReflectClone, ReflectPartialEq, ReflectDebug, ReflectHash],
}
