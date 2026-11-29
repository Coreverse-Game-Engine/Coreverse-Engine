//! `Arc<T>`: a tuple struct with one field, the shared value, like `Box<T>`.
//!
//! Reflection has no "pointer" kind. An `Arc<T>` shows up as a tuple struct called `Arc<T>` whose only field is the
//! value inside; code that does not care about the indirection steps through it.
//!
//! Sharing has one consequence: the value can only be borrowed mutably while the `Arc` is the **only** owner
//! (`Arc::get_mut`). `field_mut(0)` therefore returns `None` for an `Arc` that has other owners, and writing a path
//! through such an `Arc` fails. Replacing the whole `Arc` (`try_replace`, `apply`) always works: it stores a new
//! `Arc` holding a copy of the given value, and the other owners keep the old one.
//!
//! `Rc<T>` is not reflected: `Reflect` requires `Send + Sync` and `Rc` is neither.
//!
//! ```compile_fail
//! fn reflected<T: reflection::Typed>() {}
//! reflected::<std::rc::Rc<u32>>();
//! ```

use std::sync::Arc;

use crate::cell::GenericTypeInfoCell;
use crate::info::{FieldInfo, TupleStructInfo, TypeInfo, TypeRef};
use crate::key::TypeKey;
use crate::reflect::{Reflect, ReflectMut, ReflectRef, TupleStruct, Typed};

impl<T: Typed> Typed for Arc<T> {
    fn static_type_info() -> &'static TypeInfo {
        static CELL: GenericTypeInfoCell = GenericTypeInfoCell::new();
        CELL.get_or_insert::<Self>(|| {
            let key = TypeKey::from_owned(&format!("Arc<{}>", T::static_type_info().path()));
            TypeInfo::TupleStruct(TupleStructInfo::new::<Self>(
                key,
                vec![FieldInfo::unnamed(0, TypeRef::of::<T>())],
            ))
        })
    }

    fn from_reflect(value: &dyn Reflect) -> Option<Self> {
        let ReflectRef::TupleStruct(view) = value.reflect_ref() else {
            return None;
        };
        T::from_reflect(view.field(0)?).map(Arc::new)
    }
}

impl<T: Typed> Reflect for Arc<T> {
    crate::impl_reflect_boilerplate!();

    fn reflect_ref(&self) -> ReflectRef<'_> {
        ReflectRef::TupleStruct(self)
    }

    fn reflect_mut(&mut self) -> ReflectMut<'_> {
        ReflectMut::TupleStruct(self)
    }
}

impl<T: Typed> TupleStruct for Arc<T> {
    fn field_len(&self) -> usize {
        1
    }

    fn field(&self, index: usize) -> Option<&dyn Reflect> {
        match index {
            0 => Some(&**self as &dyn Reflect),
            _ => None,
        }
    }

    fn field_mut(&mut self, index: usize) -> Option<&mut dyn Reflect> {
        match index {
            0 => Arc::get_mut(self).map(|value| value as &mut dyn Reflect),
            _ => None,
        }
    }
}
