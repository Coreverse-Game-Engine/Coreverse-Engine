//! The `#[derive(Reflect)]` macro of the `reflection` crate.
//!
//! Kept in `engine/rust/macros/` next to `math-macros` and `vfs-macros`. Use it through the `reflection`
//! crate (`use reflection::Reflect;`), which re-exports it next to the trait of the same name; the generated
//! code names `::reflection::...`, so the crate that uses the derive must depend on `reflection`.

use proc_macro::TokenStream;
use syn::{DeriveInput, parse_macro_input};

mod attrs;
mod expand;

/// Derives `Typed`, `Reflect` and the trait of the type's kind (`Struct`, `TupleStruct` or `Enum`).
///
/// * A struct with named fields (and a unit struct, which has no fields) is reflected as a `Struct`, a tuple
///   struct as a `TupleStruct`, an enum as an `Enum` (unit, tuple and struct variants).
/// * Every field type has to be `Typed` (and so `Reflect`); the whole type has to be `Send + Sync`.
/// * Generic types are supported: every type parameter gets a `Typed` bound, and the path of an instantiation
///   contains the paths of its arguments (`game::Pair<u32,String>`). Lifetime parameters are an error
///   (reflected values are `'static`).
/// * The stable path of the type (its `TypeKey`) defaults to `module_path!()` plus the type name, for example
///   `game::player::Player`. Moving the type to another module changes the path; `name` pins it.
///
/// # Attributes
///
/// On the type, `#[reflect(...)]`:
///
/// * `name = "game::Player"`: the path of the type (for a generic type, the part before the arguments).
/// * `alias = "game::OldPlayer"`: another path the type was known by; repeat it for several. Not allowed on
///   generic types.
/// * `no_from_reflect`: do not write `Typed::from_reflect` (see below).
/// * `Default`, `Clone`, `PartialEq`, `Debug`, `Hash`: store `ReflectDefault`, `ReflectClone`,
///   `ReflectPartialEq`, `ReflectDebug` or `ReflectHash` in the type's registration (the type has to
///   implement the trait). Any other name that starts with an uppercase letter is a type data of your own: the
///   macro calls `<Name as FromType<Type>>::from_type()`. Not allowed on generic types.
///
/// The derive also writes `Typed::from_reflect`, which builds the type from a reflected value of the same
/// shape: fields are built with `from_reflect` of their types, skipped fields with `Default::default()` (so a
/// skipped field has to be `Default`, or the type has to opt out with `no_from_reflect`), `default` fields
/// only when the source lacks them, and an enum picks its variant by name or alias.
///
/// Every non-generic type also submits a `TypeEntry` to `inventory`, which `TypeRegistry::from_inventory`
/// collects.
///
/// `remote = <path>` (milestone R6) writes the implementations for a type you cannot put the derive on (a type of
/// another crate): the annotated item is only a *mirror* with the same fields or variants, its name is never
/// used, and `name = \"...\"` is required for the stable name. The remote type must have public fields (or only unit
/// variants, ...) because the generated code reads and writes them: a mirror that has a field or variant too few or
/// too many, or a different type for it, does not compile. The mirror itself is not used afterwards, so mark it
/// `#[allow(dead_code)]`.
///
/// Metadata attributes (read back through `Metadata`, see the `reflection` crate), on a type, a field or a
/// variant unless noted:
///
/// * `tooltip = "..."` and `category = "..."`: texts for editors (not empty, once each).
/// * `hidden`: editors do not show it.
/// * `readonly` and `transient` (types and fields only): editors do not let it be changed; serializers do not
///   write it (it stays reflected, unlike `skip`).
/// * `attr = <expression>`: a typed custom attribute, for example `attr = Slider { step: 0.5 }`; any
///   `Send + Sync + 'static` value; repeat it for several (one value per type, the last one wins).
/// * `range(min = 0.0, max = 100.0)` (fields only): numbers that convert into `f64`.
/// * Doc comments are captured when the `docs` feature is on (this crate's, which `reflection`'s `docs`
///   feature turns on).
///
/// On a field:
///
/// * `skip`: the field is not reflected (not in the description, not reachable). It does not need to be
///   `Reflect`.
/// * `rename = "hp"`: the reflected name of a named field.
/// * `alias = "health"`: another name of a named field; repeat it for several. `field` and `field_mut` accept
///   aliases, `name_at` and the description give the name.
/// * `default`: `from_reflect` uses `Default::default()` when the value it is given has no such field (also
///   recorded in the field's metadata as `has_default()`).
///
/// On an enum variant:
///
/// * `rename = "Idle"` and `alias = "Waiting"`, like on a field.
///
/// ```ignore
/// use reflection::{Reflect, ReflectRef, Typed};
///
/// #[derive(Reflect)]
/// struct Player {
///     name: String,
///     #[reflect(rename = "hp", alias = "health")]
///     health: u32,
///     #[reflect(skip)]
///     cache: Vec<u8>,
/// }
///
/// let player = Player { name: "Ada".into(), health: 10, cache: Vec::new() };
/// let ReflectRef::Struct(view) = Reflect::reflect_ref(&player) else { unreachable!() };
/// assert_eq!(view.field_len(), 2);
/// assert_eq!(view.name_at(1), Some("hp"));
/// assert_eq!(view.field("health").unwrap().downcast_ref::<u32>(), Some(&10));
/// assert!(Player::static_type_info().path().ends_with("Player"));
/// ```
#[proc_macro_derive(Reflect, attributes(reflect))]
pub fn derive_reflect(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand::derive(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
