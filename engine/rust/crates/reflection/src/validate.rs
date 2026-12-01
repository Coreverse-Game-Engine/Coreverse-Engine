//! Checking a registry for mistakes that only show up when something looks a type or a field up by name.
//!
//! [`TypeRegistry::validate`] returns a list of [`ValidationIssue`]s; an empty list means nothing was found.
//! [`TypeInfo::validate_names`] does the name checks for a single description, which is also what a hand-written
//! implementation can use in its own tests.

use std::collections::HashMap;
use std::fmt;

use crate::info::{FieldInfo, TypeInfo, TypeRef};
use crate::registry::TypeRegistry;

/// A mistake found by [`TypeRegistry::validate`] or [`TypeInfo::validate_names`].
///
/// `#[non_exhaustive]`: later versions may check more.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValidationIssue {
    /// A registered type is made of a type that is not registered (a field, an item, a key or a value). Code that
    /// follows the description from the registry (an editor, a serializer) would not find it.
    UnregisteredType {
        /// The path of the registered type that contains it.
        owner: &'static str,
        /// Where it is used: ``field `stats` ``, ``variant `Move`, field `x` ``, `item type`, `key type`, ...
        location: String,
        /// The path of the type that is missing.
        dependency: &'static str,
    },
    /// A name (or an alias) is claimed twice in one place: by two fields, two variants, or twice by the same one.
    /// A lookup by that name would find only one of them.
    DuplicateName {
        /// The path of the type that has the problem.
        owner: &'static str,
        /// The place the names must be unique in: ``the fields``, ``the variants``, ``the fields of variant `Move` ``,
        /// ``the names of the type``.
        scope: String,
        /// The contested name.
        name: &'static str,
        /// What claimed it first (the real name of a field or variant).
        first: String,
        /// What claimed it again; equal to `first` if one field, variant or type lists the name twice.
        second: String,
    },
}

impl ValidationIssue {
    /// The path of the type the issue belongs to.
    pub fn owner(&self) -> &'static str {
        match self {
            Self::UnregisteredType { owner, .. } | Self::DuplicateName { owner, .. } => *owner,
        }
    }
}

impl fmt::Display for ValidationIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnregisteredType {
                owner,
                location,
                dependency,
            } => write!(
                f,
                "`{owner}`: the {location} has the type `{dependency}`, which is not registered"
            ),
            Self::DuplicateName {
                owner,
                scope,
                name,
                first,
                second,
            } if first == second => write!(
                f,
                "`{owner}`: in {scope}, `{name}` is listed twice under `{first}`"
            ),
            Self::DuplicateName {
                owner,
                scope,
                name,
                first,
                second,
            } => write!(
                f,
                "`{owner}`: in {scope}, `{name}` is claimed by `{first}` and by `{second}`"
            ),
        }
    }
}

/// What one place needs to be unique: a label for messages, the real name and the aliases.
type Claimant = (String, &'static str, &'static [&'static str]);

/// Reports every name that two claimants of one scope (or one claimant twice) use.
fn check_scope(
    owner: &'static str,
    scope: &str,
    claimants: impl Iterator<Item = Claimant>,
    issues: &mut Vec<ValidationIssue>,
) {
    let mut claimed: HashMap<&'static str, String> = HashMap::new();
    for (label, name, aliases) in claimants {
        for claim in std::iter::once(name).chain(aliases.iter().copied()) {
            if let Some(first) = claimed.get(claim).cloned() {
                issues.push(ValidationIssue::DuplicateName {
                    owner,
                    scope: scope.to_string(),
                    name: claim,
                    first,
                    second: label.clone(),
                });
            } else {
                claimed.insert(claim, label.clone());
            }
        }
    }
}

/// The named fields as claimants (the fields of tuples have no names and are left out).
fn named_fields(fields: &[FieldInfo]) -> impl Iterator<Item = Claimant> + '_ {
    fields.iter().filter_map(|field| {
        field
            .name()
            .map(|name| (name.to_string(), name, field.aliases()))
    })
}

impl TypeInfo {
    /// Checks the names inside this description: the path and aliases of the type, the names and aliases of the
    /// fields of a struct, of the variants of an enum, and of the fields of each struct variant. Every name has to
    /// be used once. Derived types cannot fail this (the derive refuses duplicates at compile time); descriptions
    /// written by hand can.
    pub fn validate_names(&self) -> Vec<ValidationIssue> {
        let owner = self.path();
        let mut issues = Vec::new();
        check_scope(
            owner,
            "the names of the type",
            std::iter::once((owner.to_string(), owner, self.aliases())),
            &mut issues,
        );
        match self {
            Self::Struct(info) => {
                check_scope(
                    owner,
                    "the fields",
                    named_fields(info.fields()),
                    &mut issues,
                );
            }
            Self::Enum(info) => {
                check_scope(
                    owner,
                    "the variants",
                    info.variants().iter().map(|variant| {
                        (
                            variant.name().to_string(),
                            variant.name(),
                            variant.aliases(),
                        )
                    }),
                    &mut issues,
                );
                for variant in info.variants() {
                    let scope = format!("the fields of variant `{}`", variant.name());
                    check_scope(owner, &scope, named_fields(variant.fields()), &mut issues);
                }
            }
            _ => {}
        }
        issues
    }
}

/// The places where a description names another type, with a text for each place.
fn dependency_sites(info: &TypeInfo) -> Vec<(String, TypeRef)> {
    match info {
        TypeInfo::Struct(info) => field_sites(info.fields(), ""),
        TypeInfo::TupleStruct(info) => field_sites(info.fields(), ""),
        TypeInfo::Tuple(info) => field_sites(info.fields(), ""),
        TypeInfo::Enum(info) => info
            .variants()
            .iter()
            .flat_map(|variant| {
                field_sites(variant.fields(), &format!("variant `{}`, ", variant.name()))
            })
            .collect(),
        TypeInfo::List(info) => vec![("item type".to_string(), info.item())],
        TypeInfo::Array(info) => vec![("item type".to_string(), info.item())],
        TypeInfo::Map(info) => vec![
            ("key type".to_string(), info.key_type()),
            ("value type".to_string(), info.value_type()),
        ],
        TypeInfo::Set(info) => vec![("item type".to_string(), info.item())],
        TypeInfo::Opaque(_) => Vec::new(),
    }
}

fn field_sites(fields: &[FieldInfo], prefix: &str) -> Vec<(String, TypeRef)> {
    fields
        .iter()
        .map(|field| {
            let what = match field.name() {
                Some(name) => format!("field `{name}`"),
                None => format!("field {}", field.index()),
            };
            (format!("{prefix}{what}"), field.ty())
        })
        .collect()
}

impl TypeRegistry {
    /// Looks for mistakes in the registered descriptions: types a registered type is made of that are not
    /// registered, and names that are used twice (see [`TypeInfo::validate_names`]). The registry already refuses
    /// two types with the same path, alias or hash when they are registered, so those are not repeated here.
    ///
    /// The list is ordered by the path of the type and then by position, so the same registry gives the same list
    /// every time. It is empty when nothing was found. With the `logging` feature
    /// `validate_diagnostics` turns it into diagnostics.
    ///
    /// ```
    /// use reflection::{Reflect, TypeRegistry};
    ///
    /// #[derive(Reflect)]
    /// struct Inner {
    ///     value: u32,
    /// }
    ///
    /// #[derive(Reflect)]
    /// struct Outer {
    ///     inner: Inner,
    /// }
    ///
    /// let mut registry = TypeRegistry::new();
    /// registry.register_without_dependencies::<Outer>().unwrap();
    /// assert_eq!(registry.validate().len(), 1); // `Inner` is missing
    /// registry.register_dependencies().unwrap();
    /// assert!(registry.validate().is_empty());
    /// ```
    pub fn validate(&self) -> Vec<ValidationIssue> {
        let mut issues = Vec::new();
        for registration in self.sorted() {
            let info = registration.info();
            issues.extend(info.validate_names());
            for (location, dependency) in dependency_sites(info) {
                if self.get(dependency.std_type_id()).is_none() {
                    issues.push(ValidationIssue::UnregisteredType {
                        owner: info.path(),
                        location,
                        dependency: dependency.info().path(),
                    });
                }
            }
        }
        issues
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::info::{EnumInfo, FieldInfo, StructInfo, TypeRef, VariantInfo};
    use crate::key::TypeKey;

    struct Marker;

    fn field(name: &'static str, index: usize) -> FieldInfo {
        FieldInfo::named(name, index, TypeRef::of::<u32>())
    }

    fn struct_info(fields: Vec<FieldInfo>) -> TypeInfo {
        TypeInfo::Struct(StructInfo::new::<Marker>(TypeKey::new("t::S"), fields))
    }

    #[test]
    fn unique_names_pass() {
        let info = struct_info(vec![field("a", 0), field("b", 1).with_aliases(&["c"])]);
        assert!(info.validate_names().is_empty());
    }

    #[test]
    fn two_fields_with_one_name_are_reported() {
        let info = struct_info(vec![field("a", 0), field("a", 1)]);
        assert_eq!(
            info.validate_names(),
            [ValidationIssue::DuplicateName {
                owner: "t::S",
                scope: "the fields".to_string(),
                name: "a",
                first: "a".to_string(),
                second: "a".to_string(),
            }]
        );
    }

    #[test]
    fn an_alias_that_is_another_fields_name_is_reported() {
        let info = struct_info(vec![field("hp", 0), field("mana", 1).with_aliases(&["hp"])]);
        let issues = info.validate_names();
        assert_eq!(issues.len(), 1);
        assert_eq!(
            issues[0].to_string(),
            "`t::S`: in the fields, `hp` is claimed by `hp` and by `mana`"
        );
    }

    #[test]
    fn an_alias_listed_twice_by_one_field_is_reported() {
        let info = struct_info(vec![field("a", 0).with_aliases(&["x", "x"])]);
        let issues = info.validate_names();
        assert_eq!(issues.len(), 1);
        assert_eq!(
            issues[0].to_string(),
            "`t::S`: in the fields, `x` is listed twice under `a`"
        );
    }

    #[test]
    fn the_type_may_not_be_its_own_alias() {
        let info = TypeInfo::Struct(
            StructInfo::new::<Marker>(TypeKey::new("t::S"), vec![]).with_aliases(&["t::S"]),
        );
        let issues = info.validate_names();
        assert_eq!(issues.len(), 1);
        assert!(issues[0].to_string().contains("the names of the type"));
    }

    #[test]
    fn variants_and_variant_fields_are_checked_in_their_own_scopes() {
        let variants = vec![
            VariantInfo::unit("A", 0),
            VariantInfo::with_named_fields("B", 1, vec![field("x", 0), field("x", 1)]),
            VariantInfo::with_named_fields("C", 2, vec![field("x", 0)]).with_aliases(&["A"]),
        ];
        let info = TypeInfo::Enum(EnumInfo::new::<Marker>(TypeKey::new("t::E"), variants));
        let texts: Vec<String> = info
            .validate_names()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            texts,
            [
                "`t::E`: in the variants, `A` is claimed by `A` and by `C`",
                "`t::E`: in the fields of variant `B`, `x` is listed twice under `x`",
            ]
        );
    }

    #[test]
    fn tuple_fields_have_no_names_to_clash() {
        let info = TypeInfo::Tuple(crate::info::TupleInfo::new::<Marker>(
            TypeKey::new("(u32, u32)"),
            vec![
                FieldInfo::unnamed(0, TypeRef::of::<u32>()),
                FieldInfo::unnamed(1, TypeRef::of::<u32>()),
            ],
        ));
        assert!(info.validate_names().is_empty());
    }
}
