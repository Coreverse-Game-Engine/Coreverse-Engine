//! What a query touches, as data: the access set a scheduler needs, and the errors of building a query.

use object_system::Component;
use reflection::TypeKey;

use crate::entity::Entity;
use crate::query::{QueryData, QueryFilter};

/// Why a query could not be built or run.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum QueryError {
    /// The query asks for a component type twice and at least one of the two asks to change it, for example
    /// `(&mut A, &A)` or `(&mut A, &mut A)`. Two shared accesses of one type are fine.
    #[error(
        "the query accesses the component type `{type_path}` more than once, and one access is mutable"
    )]
    ConflictingAccess {
        /// The path of the type.
        type_path: String,
    },
    /// The entity does not exist.
    #[error("no entity {entity} in the world")]
    UnknownEntity {
        /// The entity that was not found.
        entity: Entity,
    },
}

/// The component types a query reads, writes, requires and excludes. It depends on the types of the query only,
/// not on a world, so a scheduler can compute it once and compare it with the access of other queries.
///
/// * [`reads`](Self::reads) and [`writes`](Self::writes) are the types whose values the query hands out
///   (`Option<&T>` and `Option<&mut T>` count) or, for reads, whose change ticks it looks at ([`Added`](crate::Added),
///   [`Changed`](crate::Changed)): a writer of the type changes those ticks;
/// * [`required`](Self::required) are the types an entity must have to be visited (the non-optional data and
///   the [`With`](crate::With) filters);
/// * [`excluded`](Self::excluded) are the types an entity must not have ([`Without`](crate::Without)).
///
/// Each list holds a type once. [`Access::of`] refuses a query that accesses one type twice with a write.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Access {
    reads: Vec<TypeKey>,
    writes: Vec<TypeKey>,
    required: Vec<TypeKey>,
    excluded: Vec<TypeKey>,
}

fn contains(list: &[TypeKey], key: TypeKey) -> bool {
    list.contains(&key)
}

fn push_unique(list: &mut Vec<TypeKey>, key: TypeKey) {
    if !contains(list, key) {
        list.push(key);
    }
}

impl Access {
    /// The access of the query with data `D` and filter `F`.
    ///
    /// # Errors
    ///
    /// [`QueryError::ConflictingAccess`] if one type is accessed twice and one of the accesses is a write.
    pub fn of<D: QueryData, F: QueryFilter>() -> Result<Self, QueryError> {
        let mut raw = RawAccess::default();
        D::access(&mut raw);
        F::access(&mut raw);
        raw.finish()
    }

    /// The types the query reads (only reads, not those it also writes).
    #[must_use]
    pub fn reads(&self) -> &[TypeKey] {
        &self.reads
    }

    /// The types the query changes.
    #[must_use]
    pub fn writes(&self) -> &[TypeKey] {
        &self.writes
    }

    /// The types an entity needs to be visited by the query.
    #[must_use]
    pub fn required(&self) -> &[TypeKey] {
        &self.required
    }

    /// The types an entity must not have to be visited by the query.
    #[must_use]
    pub fn excluded(&self) -> &[TypeKey] {
        &self.excluded
    }

    /// Whether the query only reads.
    #[must_use]
    pub fn is_read_only(&self) -> bool {
        self.writes.is_empty()
    }

    /// Whether two queries can run at the same time on one world without one seeing the other's changes.
    ///
    /// They can if they do not touch one type with a write on either side, or if no entity can be visited by
    /// both: one needs a type (data or `With`) that the other excludes (`Without`).
    #[must_use]
    pub fn is_compatible(&self, other: &Self) -> bool {
        let touches = |a: &Self, b: &Self| {
            a.writes
                .iter()
                .any(|&key| contains(&b.reads, key) || contains(&b.writes, key))
        };
        if !touches(self, other) && !touches(other, self) {
            return true;
        }
        let disjoint =
            |a: &Self, b: &Self| a.required.iter().any(|&key| contains(&b.excluded, key));
        disjoint(self, other) || disjoint(other, self)
    }
}

/// The access of a query while it is being collected, with every occurrence kept.
#[derive(Default)]
pub struct RawAccess {
    reads: Vec<TypeKey>,
    tick_reads: Vec<TypeKey>,
    writes: Vec<TypeKey>,
    required: Vec<TypeKey>,
    excluded: Vec<TypeKey>,
}

impl RawAccess {
    /// Records a read of `T`; `required` says whether an entity needs `T` to be visited.
    pub fn read<T: Component>(&mut self, required: bool) {
        let key = T::static_type_info().key();
        self.reads.push(key);
        if required {
            push_unique(&mut self.required, key);
        }
    }

    /// Records a write of `T`; `required` says whether an entity needs `T` to be visited.
    pub fn write<T: Component>(&mut self, required: bool) {
        let key = T::static_type_info().key();
        self.writes.push(key);
        if required {
            push_unique(&mut self.required, key);
        }
    }

    /// Records that the query looks at the change ticks of `T` (an `Added` or `Changed` filter). That is a read of
    /// `T` as far as other queries go, but it does not clash with a write of `T` in the same query.
    pub fn read_ticks<T: Component>(&mut self) {
        push_unique(&mut self.tick_reads, T::static_type_info().key());
    }

    /// Records that an entity needs `T` (a `With` filter).
    pub fn require<T: Component>(&mut self) {
        push_unique(&mut self.required, T::static_type_info().key());
    }

    /// Records that an entity must not have `T` (a `Without` filter).
    pub fn exclude<T: Component>(&mut self) {
        push_unique(&mut self.excluded, T::static_type_info().key());
    }

    fn finish(self) -> Result<Access, QueryError> {
        for (index, &key) in self.writes.iter().enumerate() {
            let twice = self.writes[index + 1..].contains(&key) || contains(&self.reads, key);
            if twice {
                return Err(QueryError::ConflictingAccess {
                    type_path: key.path().to_owned(),
                });
            }
        }
        let mut access = Access {
            required: self.required,
            excluded: self.excluded,
            ..Access::default()
        };
        for key in self.reads {
            push_unique(&mut access.reads, key);
        }
        for key in self.writes {
            push_unique(&mut access.writes, key);
        }
        for key in self.tick_reads {
            if !contains(&access.writes, key) {
                push_unique(&mut access.reads, key);
            }
        }
        Ok(access)
    }
}
