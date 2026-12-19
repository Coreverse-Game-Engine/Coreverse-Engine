//! Queries: visiting every entity that has some components, and handing out those components.
//!
//! A query is described by two types: the **data** it hands out ([`QueryData`]: `&T`, `&mut T`, [`Entity`],
//! `Option<&T>`, `Option<&mut T>`, and tuples of up to eight of these) and an optional **filter**
//! ([`QueryFilter`]: [`With`], [`Without`], and tuples of them). It visits the archetypes that match, in the
//! order they were created, and the rows of each in row order, so the same sequence of operations always gives
//! the same order of visits.
//!
//! It is all safe code. An archetype's columns are separate objects, so a query takes the ones it needs apart
//! (shared or unique) and walks them in step with ordinary slice iterators.

use std::iter::Copied;
use std::slice;

use object_system::Component;

use crate::access::RawAccess;
use crate::archetype::Archetype;
use crate::column::{Column, TypedColumn};
use crate::component::{ComponentId, Components};
use crate::entity::Entity;

mod sealed {
    pub trait SealedData {}
    pub trait SealedFilter {}
}

/// Resolves component types to the ids of one world.
pub struct Prepare<'a>(pub(crate) &'a Components);

impl Prepare<'_> {
    /// The id of `T` in the world, `None` if the world has not registered it (no entity can have it then).
    #[must_use]
    pub fn id<T: Component>(&self) -> Option<ComponentId> {
        self.0.id_of(T::static_type_info().key())
    }
}

/// The component types of an archetype, for deciding whether a query visits it.
pub struct ArchetypeView<'a>(pub(crate) &'a [ComponentId]);

impl ArchetypeView<'_> {
    /// Whether the archetype has the component type `id`.
    #[must_use]
    pub fn has(&self, id: Option<ComponentId>) -> bool {
        id.is_some_and(|id| self.0.binary_search(&id).is_ok())
    }
}

pub(crate) enum ColumnRef<'w> {
    Shared(&'w dyn Column),
    Unique(&'w mut dyn Column),
    Taken,
}

/// The columns of one archetype, taken apart for one query: each can be taken once as unique, or any number of
/// times as shared.
pub struct ColumnSet<'w> {
    pub(crate) components: &'w [ComponentId],
    pub(crate) columns: Vec<ColumnRef<'w>>,
    pub(crate) entities: &'w [Entity],
}

/// One column a query is going to take from an archetype, and whether it changes it. A scheduler uses these to
/// give each of several systems exactly the columns it needs, and nothing it shares with a conflicting one.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ColumnNeed {
    pub(crate) component: ComponentId,
    pub(crate) write: bool,
}

impl ColumnNeed {
    /// The component type needed.
    #[must_use]
    pub fn component(&self) -> ComponentId {
        self.component
    }

    /// Whether the query changes it.
    #[must_use]
    pub fn is_write(&self) -> bool {
        self.write
    }
}

impl<'w> ColumnSet<'w> {
    /// The same columns for a shorter time: each unique column is lent, so the set can be walked again.
    pub(crate) fn reborrow<'a>(&'a mut self) -> ColumnSet<'a>
    where
        'w: 'a,
    {
        ColumnSet {
            components: self.components,
            columns: self
                .columns
                .iter_mut()
                .map(|column| match column {
                    ColumnRef::Shared(column) => ColumnRef::Shared(*column),
                    ColumnRef::Unique(column) => ColumnRef::Unique(&mut **column),
                    ColumnRef::Taken => ColumnRef::Taken,
                })
                .collect(),
            entities: self.entities,
        }
    }

    /// The same columns for a shorter time, all as shared: for walking a set that only reads.
    pub(crate) fn reborrow_shared<'a>(&'a self) -> ColumnSet<'a>
    where
        'w: 'a,
    {
        ColumnSet {
            components: self.components,
            columns: self
                .columns
                .iter()
                .map(|column| match column {
                    ColumnRef::Shared(column) => ColumnRef::Shared(*column),
                    ColumnRef::Unique(column) => ColumnRef::Shared(&**column),
                    ColumnRef::Taken => ColumnRef::Taken,
                })
                .collect(),
            entities: self.entities,
        }
    }

    pub(crate) fn shared(archetype: &'w Archetype) -> Self {
        Self {
            components: &archetype.components,
            columns: archetype
                .columns
                .iter()
                .map(|column| ColumnRef::Shared(&**column))
                .collect(),
            entities: &archetype.entities,
        }
    }

    pub(crate) fn unique(archetype: &'w mut Archetype) -> Self {
        let Archetype {
            components,
            columns,
            entities,
        } = archetype;
        Self {
            components,
            columns: columns
                .iter_mut()
                .map(|column| ColumnRef::Unique(&mut **column))
                .collect(),
            entities,
        }
    }

    /// The number of entities in the archetype.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    /// Whether the archetype has no entities.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    fn index_of(&self, id: Option<ComponentId>) -> Option<usize> {
        self.components.binary_search(&id?).ok()
    }

    /// The values of `id` for reading, if the archetype has them.
    pub fn take_shared<T: Component>(&mut self, id: Option<ComponentId>) -> Option<&'w [T]> {
        let index = self.index_of(id)?;
        let slot = &mut self.columns[index];
        let column: &'w dyn Column = match std::mem::replace(slot, ColumnRef::Taken) {
            ColumnRef::Shared(column) => column,
            ColumnRef::Unique(column) => column,
            ColumnRef::Taken => {
                unreachable!("a type accessed twice with a write is refused up front")
            }
        };
        *slot = ColumnRef::Shared(column);
        Some(
            column
                .as_any()
                .downcast_ref::<TypedColumn<T>>()
                .expect("a column holds the type it is registered for")
                .0
                .as_slice(),
        )
    }

    /// The values of `id` for changing, if the archetype has them. Only a set made for a query that may change
    /// things has unique columns; the types of the query methods guarantee that.
    pub fn take_unique<T: Component>(&mut self, id: Option<ComponentId>) -> Option<&'w mut [T]> {
        let index = self.index_of(id)?;
        match std::mem::replace(&mut self.columns[index], ColumnRef::Taken) {
            ColumnRef::Unique(column) => Some(
                column
                    .as_any_mut()
                    .downcast_mut::<TypedColumn<T>>()
                    .expect("a column holds the type it is registered for")
                    .0
                    .as_mut_slice(),
            ),
            ColumnRef::Shared(_) | ColumnRef::Taken => {
                unreachable!("a mutable fetch runs on a unique set, once per type")
            }
        }
    }
}

/// What a query hands out for each entity it visits. Implemented for `&T`, `&mut T`, [`Entity`],
/// `Option<&T>`, `Option<&mut T>` and tuples of up to eight of these; it cannot be implemented elsewhere.
pub trait QueryData: sealed::SealedData {
    /// What one visit yields.
    type Item<'w>;
    /// Walks the rows of one archetype.
    type Iter<'w>: Iterator<Item = Self::Item<'w>>;
    /// The component ids this data needs, resolved in one world.
    type State: Clone + Send + 'static;

    /// Resolves the component types in a world.
    fn prepare(prepare: &Prepare<'_>) -> Self::State;
    /// Whether an archetype has what the data needs.
    fn matches(state: &Self::State, archetype: &ArchetypeView<'_>) -> bool;
    /// Walks one archetype that matches.
    fn iter<'w>(state: &Self::State, columns: &mut ColumnSet<'w>) -> Self::Iter<'w>;
    /// Records what the data touches.
    fn access(access: &mut RawAccess);
    /// Lists the columns [`iter`](Self::iter) takes from an archetype that has them.
    fn columns(state: &Self::State, needs: &mut Vec<ColumnNeed>);
}

/// A [`QueryData`] that only reads, so a query of it needs only a shared borrow of the world.
pub trait ReadOnlyQueryData: QueryData {}

/// Narrows a query to entities that have, or do not have, some component types without handing them out.
/// Implemented for `()`, [`With`], [`Without`] and tuples of up to eight filters; it cannot be implemented
/// elsewhere.
pub trait QueryFilter: sealed::SealedFilter {
    /// The component ids this filter needs, resolved in one world.
    type State: Clone + Send + 'static;

    /// Resolves the component types in a world.
    fn prepare(prepare: &Prepare<'_>) -> Self::State;
    /// Whether an archetype passes the filter.
    fn matches(state: &Self::State, archetype: &ArchetypeView<'_>) -> bool;
    /// Records what the filter requires and excludes.
    fn access(access: &mut RawAccess);
}

/// A filter: only entities that have a `T` (which is not handed out).
pub struct With<T>(std::marker::PhantomData<fn() -> T>);

/// A filter: only entities that do not have a `T`.
pub struct Without<T>(std::marker::PhantomData<fn() -> T>);

impl<T> sealed::SealedFilter for With<T> {}
impl<T> sealed::SealedFilter for Without<T> {}
impl sealed::SealedFilter for () {}
impl<T> sealed::SealedData for &T {}
impl<T> sealed::SealedData for &mut T {}
impl<T> sealed::SealedData for Option<&T> {}
impl<T> sealed::SealedData for Option<&mut T> {}
impl sealed::SealedData for Entity {}

impl QueryFilter for () {
    type State = ();
    fn prepare(_: &Prepare<'_>) {}
    fn matches((): &(), _: &ArchetypeView<'_>) -> bool {
        true
    }
    fn access(_: &mut RawAccess) {}
}

impl<T: Component> QueryFilter for With<T> {
    type State = Option<ComponentId>;
    fn prepare(prepare: &Prepare<'_>) -> Self::State {
        prepare.id::<T>()
    }
    fn matches(state: &Self::State, archetype: &ArchetypeView<'_>) -> bool {
        archetype.has(*state)
    }
    fn access(access: &mut RawAccess) {
        access.require::<T>();
    }
}

impl<T: Component> QueryFilter for Without<T> {
    type State = Option<ComponentId>;
    fn prepare(prepare: &Prepare<'_>) -> Self::State {
        prepare.id::<T>()
    }
    fn matches(state: &Self::State, archetype: &ArchetypeView<'_>) -> bool {
        !archetype.has(*state)
    }
    fn access(access: &mut RawAccess) {
        access.exclude::<T>();
    }
}

impl QueryData for Entity {
    type Item<'w> = Entity;
    type Iter<'w> = Copied<slice::Iter<'w, Entity>>;
    type State = ();
    fn prepare(_: &Prepare<'_>) {}
    fn matches((): &(), _: &ArchetypeView<'_>) -> bool {
        true
    }
    fn iter<'w>((): &(), columns: &mut ColumnSet<'w>) -> Self::Iter<'w> {
        columns.entities.iter().copied()
    }
    fn access(_: &mut RawAccess) {}
    fn columns((): &(), _: &mut Vec<ColumnNeed>) {}
}
impl ReadOnlyQueryData for Entity {}

impl<T: Component> QueryData for &T {
    type Item<'w> = &'w T;
    type Iter<'w> = slice::Iter<'w, T>;
    type State = Option<ComponentId>;
    fn prepare(prepare: &Prepare<'_>) -> Self::State {
        prepare.id::<T>()
    }
    fn matches(state: &Self::State, archetype: &ArchetypeView<'_>) -> bool {
        archetype.has(*state)
    }
    fn iter<'w>(state: &Self::State, columns: &mut ColumnSet<'w>) -> Self::Iter<'w> {
        columns
            .take_shared::<T>(*state)
            .expect("the archetype matched, so it has the column")
            .iter()
    }
    fn access(access: &mut RawAccess) {
        access.read::<T>(true);
    }
    fn columns(state: &Self::State, needs: &mut Vec<ColumnNeed>) {
        push_need(needs, *state, false);
    }
}
impl<T: Component> ReadOnlyQueryData for &T {}

impl<T: Component> QueryData for &mut T {
    type Item<'w> = &'w mut T;
    type Iter<'w> = slice::IterMut<'w, T>;
    type State = Option<ComponentId>;
    fn prepare(prepare: &Prepare<'_>) -> Self::State {
        prepare.id::<T>()
    }
    fn matches(state: &Self::State, archetype: &ArchetypeView<'_>) -> bool {
        archetype.has(*state)
    }
    fn iter<'w>(state: &Self::State, columns: &mut ColumnSet<'w>) -> Self::Iter<'w> {
        columns
            .take_unique::<T>(*state)
            .expect("the archetype matched, so it has the column")
            .iter_mut()
    }
    fn access(access: &mut RawAccess) {
        access.write::<T>(true);
    }
    fn columns(state: &Self::State, needs: &mut Vec<ColumnNeed>) {
        push_need(needs, *state, true);
    }
}

fn push_need(needs: &mut Vec<ColumnNeed>, component: Option<ComponentId>, write: bool) {
    if let Some(component) = component {
        needs.push(ColumnNeed { component, write });
    }
}

/// Walks an archetype for a query that has an optional component: the values if the archetype has them,
/// `None` for every row if not.
pub struct OptionalIter<I> {
    inner: Option<I>,
    missing: usize,
}

impl<I: Iterator> Iterator for OptionalIter<I> {
    type Item = Option<I::Item>;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.inner {
            Some(inner) => inner.next().map(Some),
            None if self.missing > 0 => {
                self.missing -= 1;
                Some(None)
            }
            None => None,
        }
    }

    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        match &mut self.inner {
            Some(inner) => inner.nth(n).map(Some),
            None if n < self.missing => {
                self.missing -= n + 1;
                Some(None)
            }
            None => {
                self.missing = 0;
                None
            }
        }
    }
}

impl<T: Component> QueryData for Option<&T> {
    type Item<'w> = Option<&'w T>;
    type Iter<'w> = OptionalIter<slice::Iter<'w, T>>;
    type State = Option<ComponentId>;
    fn prepare(prepare: &Prepare<'_>) -> Self::State {
        prepare.id::<T>()
    }
    fn matches(_: &Self::State, _: &ArchetypeView<'_>) -> bool {
        true
    }
    fn iter<'w>(state: &Self::State, columns: &mut ColumnSet<'w>) -> Self::Iter<'w> {
        OptionalIter {
            inner: columns.take_shared::<T>(*state).map(<[T]>::iter),
            missing: columns.len(),
        }
    }
    fn access(access: &mut RawAccess) {
        access.read::<T>(false);
    }
    fn columns(state: &Self::State, needs: &mut Vec<ColumnNeed>) {
        push_need(needs, *state, false);
    }
}
impl<T: Component> ReadOnlyQueryData for Option<&T> {}

impl<T: Component> QueryData for Option<&mut T> {
    type Item<'w> = Option<&'w mut T>;
    type Iter<'w> = OptionalIter<slice::IterMut<'w, T>>;
    type State = Option<ComponentId>;
    fn prepare(prepare: &Prepare<'_>) -> Self::State {
        prepare.id::<T>()
    }
    fn matches(_: &Self::State, _: &ArchetypeView<'_>) -> bool {
        true
    }
    fn iter<'w>(state: &Self::State, columns: &mut ColumnSet<'w>) -> Self::Iter<'w> {
        OptionalIter {
            inner: columns.take_unique::<T>(*state).map(<[T]>::iter_mut),
            missing: columns.len(),
        }
    }
    fn access(access: &mut RawAccess) {
        access.write::<T>(false);
    }
    fn columns(state: &Self::State, needs: &mut Vec<ColumnNeed>) {
        push_need(needs, *state, true);
    }
}

macro_rules! tuple_queries {
    ($(($iter:ident; $($t:ident $v:ident),+))+) => {$(
        #[doc = "Walks the rows of one archetype for a tuple query, one item from each part in step."]
        pub struct $iter<$($t),+> {
            $($v: $t),+
        }

        impl<$($t: Iterator),+> Iterator for $iter<$($t),+> {
            type Item = ($($t::Item,)+);

            fn next(&mut self) -> Option<Self::Item> {
                Some(($(self.$v.next()?,)+))
            }

            fn nth(&mut self, n: usize) -> Option<Self::Item> {
                Some(($(self.$v.nth(n)?,)+))
            }
        }

        impl<$($t: QueryData),+> sealed::SealedData for ($($t,)+) {}

        impl<$($t: QueryData),+> QueryData for ($($t,)+) {
            type Item<'w> = ($($t::Item<'w>,)+);
            type Iter<'w> = $iter<$($t::Iter<'w>),+>;
            type State = ($($t::State,)+);

            fn prepare(prepare: &Prepare<'_>) -> Self::State {
                ($($t::prepare(prepare),)+)
            }

            fn matches(state: &Self::State, archetype: &ArchetypeView<'_>) -> bool {
                let ($($v,)+) = state;
                true $(&& $t::matches($v, archetype))+
            }

            fn iter<'w>(state: &Self::State, columns: &mut ColumnSet<'w>) -> Self::Iter<'w> {
                let ($($v,)+) = state;
                $iter { $($v: $t::iter($v, columns)),+ }
            }

            fn access(access: &mut RawAccess) {
                $($t::access(access);)+
            }

            fn columns(state: &Self::State, needs: &mut Vec<ColumnNeed>) {
                let ($($v,)+) = state;
                $($t::columns($v, needs);)+
            }
        }

        impl<$($t: ReadOnlyQueryData),+> ReadOnlyQueryData for ($($t,)+) {}

        impl<$($t: QueryFilter),+> sealed::SealedFilter for ($($t,)+) {}

        impl<$($t: QueryFilter),+> QueryFilter for ($($t,)+) {
            type State = ($($t::State,)+);

            fn prepare(prepare: &Prepare<'_>) -> Self::State {
                ($($t::prepare(prepare),)+)
            }

            fn matches(state: &Self::State, archetype: &ArchetypeView<'_>) -> bool {
                let ($($v,)+) = state;
                true $(&& $t::matches($v, archetype))+
            }

            fn access(access: &mut RawAccess) {
                $($t::access(access);)+
            }
        }
    )+};
}

tuple_queries! {
    (Zip1; A a)
    (Zip2; A a, B b)
    (Zip3; A a, B b, C c)
    (Zip4; A a, B b, C c, D d)
    (Zip5; A a, B b, C c, D d, E e)
    (Zip6; A a, B b, C c, D d, E e, F f)
    (Zip7; A a, B b, C c, D d, E e, F f, G g)
    (Zip8; A a, B b, C c, D d, E e, F f, G g, H h)
}

enum Source<'w> {
    Shared(slice::Iter<'w, Archetype>),
    Unique(slice::IterMut<'w, Archetype>),
    /// Column sets that were chosen beforehand (the ones a scheduler gave a system); no matching is needed.
    Sets(std::vec::IntoIter<ColumnSet<'w>>),
}

/// The visits of one query: an iterator over what [`QueryData`] `D` hands out for every entity that has the
/// components `D` needs and passes the filter `F`. Made by [`World::query`](crate::World::query) and its
/// siblings.
pub struct QueryIter<'w, D: QueryData, F: QueryFilter = ()> {
    source: Source<'w>,
    data: D::State,
    filter: F::State,
    current: Option<D::Iter<'w>>,
}

impl<'w, D: QueryData, F: QueryFilter> QueryIter<'w, D, F> {
    pub(crate) fn shared(archetypes: &'w [Archetype], components: &Components) -> Self {
        let prepare = Prepare(components);
        Self {
            source: Source::Shared(archetypes.iter()),
            data: D::prepare(&prepare),
            filter: F::prepare(&prepare),
            current: None,
        }
    }

    pub(crate) fn unique(archetypes: &'w mut [Archetype], components: &Components) -> Self {
        let prepare = Prepare(components);
        Self {
            source: Source::Unique(archetypes.iter_mut()),
            data: D::prepare(&prepare),
            filter: F::prepare(&prepare),
            current: None,
        }
    }

    /// A walk over column sets that were chosen beforehand, with the resolved state of the query.
    pub(crate) fn from_sets(sets: Vec<ColumnSet<'w>>, data: D::State, filter: F::State) -> Self {
        Self {
            source: Source::Sets(sets.into_iter()),
            data,
            filter,
            current: None,
        }
    }

    /// The columns of the next archetype this query visits.
    fn next_columns(&mut self) -> Option<ColumnSet<'w>> {
        loop {
            match &mut self.source {
                Source::Shared(archetypes) => {
                    let archetype = archetypes.next()?;
                    let view = ArchetypeView(&archetype.components);
                    if !archetype.entities.is_empty()
                        && D::matches(&self.data, &view)
                        && F::matches(&self.filter, &view)
                    {
                        return Some(ColumnSet::shared(archetype));
                    }
                }
                Source::Unique(archetypes) => {
                    let archetype = archetypes.next()?;
                    let view = ArchetypeView(&archetype.components);
                    if !archetype.entities.is_empty()
                        && D::matches(&self.data, &view)
                        && F::matches(&self.filter, &view)
                    {
                        return Some(ColumnSet::unique(archetype));
                    }
                }
                Source::Sets(sets) => return sets.next(),
            }
        }
    }
}

impl<'w, D: QueryData, F: QueryFilter> Iterator for QueryIter<'w, D, F> {
    type Item = D::Item<'w>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(rows) = &mut self.current {
                if let Some(item) = rows.next() {
                    return Some(item);
                }
                self.current = None;
            }
            let mut columns = self.next_columns()?;
            self.current = Some(D::iter(&self.data, &mut columns));
        }
    }
}
