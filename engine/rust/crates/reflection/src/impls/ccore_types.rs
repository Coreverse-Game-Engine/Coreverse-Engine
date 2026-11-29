//! The engine types of `ccore`: `Version`, `Rect<T>`, `Color`, and the runtime handles `Handle<T>` and
//! `WeakHandle<T>`.
//!
//! The ids and the byte/frame/time counters of `ccore` have private fields and are opaque values, see
//! `foreign.rs`. `Version`, `Rect<T>` and `Color` have public fields and are reflected as structs through
//! mirrors, like the types of the `math` crate (see `math_types.rs`). All are named `ccore::<Type>`.
//!
//! `Handle<T>` and `WeakHandle<T>` are opaque too (an index and a generation, nothing to edit) and generic over the
//! type they point at, which must be reflected (`T: Typed`) so that `Handle<Texture>` and `Handle<Mesh>` have
//! different names. A handle is runtime plumbing: it means nothing in a saved file, so a serializer should treat
//! fields of these types as `transient`.

#![allow(
    dead_code,
    reason = "the mirrors only describe the shape of the types of the ccore crate"
)]

use ccore::{Handle, WeakHandle};

use crate::Reflect;
use crate::cell::GenericTypeInfoCell;
use crate::info::{OpaqueInfo, TypeInfo};
use crate::key::TypeKey;
use crate::reflect::{ReflectMut, ReflectRef, Typed};
use crate::registry::TypeRegistration;
use crate::type_data::{FromType, ReflectClone, ReflectDebug, ReflectHash, ReflectPartialEq};

#[derive(Reflect)]
#[reflect(remote = ::ccore::Version, name = "ccore::Version", Default, Clone, PartialEq, Debug)]
struct MirrorVersion {
    major: u32,
    minor: u32,
    patch: u32,
}

#[derive(Reflect)]
#[reflect(remote = ::ccore::types::Rect, name = "ccore::Rect")]
struct MirrorRect<T> {
    x: T,
    y: T,
    width: T,
    height: T,
}

#[derive(Reflect)]
#[reflect(
    remote = ::ccore::types::Color,
    name = "ccore::Color",
    Default,
    Clone,
    PartialEq,
    Debug,
    Hash
)]
struct MirrorColor {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

/// `Handle<T>` and `WeakHandle<T>`: generic opaque values that are `Copy` for every `T`.
macro_rules! impl_handle {
    ($handle:ident, $name:literal) => {
        impl<T: Typed> Typed for $handle<T> {
            fn static_type_info() -> &'static TypeInfo {
                static CELL: GenericTypeInfoCell = GenericTypeInfoCell::new();
                CELL.get_or_insert::<Self>(|| {
                    let key = TypeKey::from_owned(&format!(
                        "{}<{}>",
                        $name,
                        T::static_type_info().path()
                    ));
                    TypeInfo::Opaque(OpaqueInfo::new::<Self>(key))
                })
            }

            fn register_type_data(registration: &mut TypeRegistration) {
                registration.insert_data(<ReflectClone as FromType<Self>>::from_type());
                registration.insert_data(<ReflectPartialEq as FromType<Self>>::from_type());
                registration.insert_data(<ReflectDebug as FromType<Self>>::from_type());
                registration.insert_data(<ReflectHash as FromType<Self>>::from_type());
            }

            fn from_reflect(value: &dyn Reflect) -> Option<Self> {
                value.downcast_ref::<Self>().copied()
            }
        }

        impl<T: Typed> Reflect for $handle<T> {
            crate::impl_reflect_boilerplate!();

            fn opaque_clone(&self) -> Option<Box<dyn Reflect>> {
                Some(Box::new(*self))
            }

            fn opaque_eq(&self, other: &dyn Reflect) -> Option<bool> {
                Some(
                    other
                        .downcast_ref::<Self>()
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
    };
}

impl_handle!(Handle, "ccore::Handle");
impl_handle!(WeakHandle, "ccore::WeakHandle");
