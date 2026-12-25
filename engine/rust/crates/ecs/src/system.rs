//! Systems: ordinary functions whose parameters say what they need from the world.
//!
//! ```ignore
//! fn movement(mut movers: Query<(&mut Position, &Velocity)>, frame: Frame) {
//!     for (position, velocity) in movers.iter_mut() {
//!         position.x += velocity.dx * frame.delta_seconds;
//!     }
//! }
//! ```
//!
//! A system function takes up to eight parameters, each a [`SystemParam`]: [`Query`] (with the same data and
//! filters as [`World::query`](crate::World::query)), [`SystemCommands`] (this system's own queue of deferred
//! [`Commands`]), [`Frame`] (what [`Scene::update`](object_system::Scene::update) was told about the frame),
//! [`Res`] and [`ResMut`] (a resource of the world, or `Option` of them), and [`EventReader`] and [`EventWriter`]
//! (the events of one type). The parameter types are all a [`Schedule`](crate::Schedule) needs to know what a system touches, so it can run
//! systems that touch different things at the same time.
//!
//! A system never sees the world as a whole. For each run the scheduler gives it only the columns its queries
//! asked for, taken apart from the world (see [`ColumnSet`]); two systems that run at the same time hold different
//! columns, or only share ones that both read. That is how this is parallel in safe code.

use std::any::TypeId;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use object_system::FrameContext;

use crate::access::{Access, QueryError};
use crate::commands::Commands;
use crate::events::{EventReader, EventWriter, Events};
use crate::hierarchy::{Hierarchy, HierarchyView};
use crate::query::{
    ArchetypeView, ColumnNeed, ColumnSet, Prepare, QueryData, QueryFilter, QueryIter,
    ReadOnlyQueryData, merge_needs,
};
use crate::resource::{
    Plain, Res, ResMut, Resource, ResourceAccess, ResourceFeed, ResourceKey, ResourceUse, Resources,
};
use crate::world::World;

mod sealed {
    pub trait SealedParam {}
    pub trait SealedParams {}
}

/// The entities a system visits with one query, taken apart from the world for this run.
///
/// Made by the scheduler for a [`Query`] parameter; it can be walked any number of times during the run.
pub struct Query<'w, D: QueryData, F: QueryFilter = ()> {
    sets: Vec<ColumnSet<'w>>,
    data: D::State,
    filter: F::State,
}

impl<D: QueryData, F: QueryFilter> Query<'_, D, F> {
    /// Visits the entities, reading. Only for data that only reads; see [`iter_mut`](Self::iter_mut).
    ///
    /// The order is that of [`World::query`](crate::World::query): archetypes in creation order, rows in order.
    pub fn iter(&self) -> QueryIter<'_, D, F>
    where
        D: ReadOnlyQueryData,
    {
        QueryIter::from_sets(
            self.sets.iter().map(ColumnSet::reborrow_shared).collect(),
            self.data.clone(),
            self.filter.clone(),
        )
    }

    /// Visits the entities; the data may change components.
    pub fn iter_mut(&mut self) -> QueryIter<'_, D, F> {
        QueryIter::from_sets(
            self.sets.iter_mut().map(ColumnSet::reborrow).collect(),
            self.data.clone(),
            self.filter.clone(),
        )
    }

    /// The number of entities the query visits (rows that [`Added`](crate::Added) and [`Changed`](crate::Changed)
    /// filters let through are counted, the others are not).
    #[must_use]
    pub fn len(&self) -> usize {
        self.sets
            .iter()
            .map(|set| match F::row_mask(&self.filter, set) {
                Some(mask) => mask.iter().filter(|keep| **keep).count(),
                None => set.len(),
            })
            .sum()
    }

    /// Whether the query visits no entity.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<'a, D: ReadOnlyQueryData, F: QueryFilter> IntoIterator for &'a Query<'_, D, F> {
    type Item = D::Item<'a>;
    type IntoIter = QueryIter<'a, D, F>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a, D: QueryData, F: QueryFilter> IntoIterator for &'a mut Query<'_, D, F> {
    type Item = D::Item<'a>;
    type IntoIter = QueryIter<'a, D, F>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

/// A parameter that gives a system its own queue of deferred [`Commands`]. At the end of the stage the queues of
/// all its systems are applied, in the order the systems were added. A system can take it once.
pub struct SystemCommands<'w>(&'w mut Commands);

impl Deref for SystemCommands<'_> {
    type Target = Commands;

    fn deref(&self) -> &Commands {
        self.0
    }
}

impl DerefMut for SystemCommands<'_> {
    fn deref_mut(&mut self) -> &mut Commands {
        self.0
    }
}

/// A parameter that gives a system what [`Scene::update`](object_system::Scene::update) was told about the frame.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Frame(pub FrameContext);

impl Deref for Frame {
    type Target = FrameContext;

    fn deref(&self) -> &FrameContext {
        &self.0
    }
}

/// What a system gets while it runs: the sets chosen for its queries, the frame and its command queue.
pub struct RunContext<'w> {
    feeds: std::vec::IntoIter<Vec<ColumnSet<'w>>>,
    frame: FrameContext,
    commands: Option<&'w mut Commands>,
    resources: ResourceFeed<'w>,
    hierarchy: HierarchyView<'w>,
    /// The tick changes of this run are recorded at, and the tick of the system's run before.
    this_run: u64,
    last_run: u64,
}

impl<'w> RunContext<'w> {
    fn next_feed(&mut self) -> Vec<ColumnSet<'w>> {
        self.feeds
            .next()
            .expect("the scheduler gives a system one feed for each of its parameters")
    }
}

/// One parameter of a system function. Implemented for [`Query`], [`SystemCommands`], [`Frame`], [`Res`],
/// [`ResMut`], `Option` of the last two, [`EventReader`], [`EventWriter`] and [`Hierarchy`]; it cannot be
/// implemented elsewhere.
pub trait SystemParam: sealed::SealedParam {
    /// What the parameter keeps between the scheduler's preparation and the run (resolved component ids).
    type State: Send + 'static;
    /// What the system function receives.
    type Item<'w>;

    /// Resolves the parameter's component types in a world; called when the system is made.
    fn init(prepare: &Prepare<'_>) -> Self::State;
    /// Resolves the parameter's component types again in a world; called before every wave. The default makes
    /// the state anew; a parameter whose state has to last (the cursor of an event reader) keeps it.
    fn refresh(state: &mut Self::State, prepare: &Prepare<'_>) {
        *state = Self::init(prepare);
    }
    /// Adds the resources the parameter uses.
    fn resources(_uses: &mut Vec<ResourceUse>) {}
    /// Makes what the parameter needs in the world's resources, if it can (an event queue); called before a run.
    fn ensure(_resources: &mut Resources) {}
    /// Adds the access of the parameter's queries.
    ///
    /// # Errors
    ///
    /// [`QueryError::ConflictingAccess`] for a query that accesses one type twice with a write.
    fn access(queries: &mut Vec<Access>) -> Result<(), QueryError>;
    /// Whether the parameter takes part in an archetype; if so, adds the columns it needs.
    fn select(
        state: &Self::State,
        archetype: &ArchetypeView<'_>,
        needs: &mut Vec<ColumnNeed>,
    ) -> bool;
    /// Builds what the system function receives from the sets chosen for this parameter.
    fn fetch<'w>(
        state: &Self::State,
        feed: Vec<ColumnSet<'w>>,
        run: &mut RunContext<'w>,
    ) -> Self::Item<'w>;
    /// The name of the parameter if a system can have only one of it.
    #[must_use]
    fn exclusive() -> Option<&'static str> {
        None
    }
}

impl<D: QueryData, F: QueryFilter> sealed::SealedParam for Query<'_, D, F> {}

impl<D: QueryData, F: QueryFilter> SystemParam for Query<'_, D, F> {
    type State = (D::State, F::State);
    type Item<'w> = Query<'w, D, F>;

    fn init(prepare: &Prepare<'_>) -> Self::State {
        (D::prepare(prepare), F::prepare(prepare))
    }

    fn access(queries: &mut Vec<Access>) -> Result<(), QueryError> {
        queries.push(Access::of::<D, F>()?);
        Ok(())
    }

    fn select(
        state: &Self::State,
        archetype: &ArchetypeView<'_>,
        needs: &mut Vec<ColumnNeed>,
    ) -> bool {
        if !(D::matches(&state.0, archetype) && F::matches(&state.1, archetype)) {
            return false;
        }
        D::columns(&state.0, needs);
        F::columns(&state.1, needs);
        merge_needs(needs);
        true
    }

    fn fetch<'w>(
        state: &Self::State,
        feed: Vec<ColumnSet<'w>>,
        _: &mut RunContext<'w>,
    ) -> Query<'w, D, F> {
        Query {
            sets: feed,
            data: state.0.clone(),
            filter: state.1.clone(),
        }
    }
}

impl sealed::SealedParam for SystemCommands<'_> {}

impl SystemParam for SystemCommands<'_> {
    type State = ();
    type Item<'w> = SystemCommands<'w>;

    fn init(_: &Prepare<'_>) {}

    fn access(_: &mut Vec<Access>) -> Result<(), QueryError> {
        Ok(())
    }

    fn select(_: &(), _: &ArchetypeView<'_>, _: &mut Vec<ColumnNeed>) -> bool {
        false
    }

    fn fetch<'w>(_: &(), _: Vec<ColumnSet<'w>>, run: &mut RunContext<'w>) -> SystemCommands<'w> {
        SystemCommands(
            run.commands
                .take()
                .expect("a system takes SystemCommands once; this is checked when it is added"),
        )
    }

    fn exclusive() -> Option<&'static str> {
        Some("SystemCommands")
    }
}

impl sealed::SealedParam for Frame {}

impl SystemParam for Frame {
    type State = ();
    type Item<'w> = Frame;

    fn init(_: &Prepare<'_>) {}

    fn access(_: &mut Vec<Access>) -> Result<(), QueryError> {
        Ok(())
    }

    fn select(_: &(), _: &ArchetypeView<'_>, _: &mut Vec<ColumnNeed>) -> bool {
        false
    }

    fn fetch<'w>(_: &(), _: Vec<ColumnSet<'w>>, run: &mut RunContext<'w>) -> Frame {
        Frame(run.frame)
    }

    fn exclusive() -> Option<&'static str> {
        Some("Frame")
    }
}

impl<T: Resource> sealed::SealedParam for Res<'_, T> {}

impl<T: Resource> SystemParam for Res<'_, T> {
    type State = ();
    type Item<'w> = Res<'w, T>;

    fn init(_: &Prepare<'_>) {}

    fn resources(uses: &mut Vec<ResourceUse>) {
        uses.push(ResourceUse::read(ResourceKey::of::<T>(), true));
    }

    fn access(_: &mut Vec<Access>) -> Result<(), QueryError> {
        Ok(())
    }

    fn select(_: &(), _: &ArchetypeView<'_>, _: &mut Vec<ColumnNeed>) -> bool {
        false
    }

    fn fetch<'w>(_: &(), _: Vec<ColumnSet<'w>>, run: &mut RunContext<'w>) -> Res<'w, T> {
        let plain = run
            .resources
            .shared::<Plain<T>>(TypeId::of::<T>())
            .expect("the scheduler skips a system whose required resource is missing");
        Res {
            value: &plain.0,
            added: plain.1,
            changed: plain.2,
            last_run: run.last_run,
        }
    }
}

impl<T: Resource> sealed::SealedParam for ResMut<'_, T> {}

impl<T: Resource> SystemParam for ResMut<'_, T> {
    type State = ();
    type Item<'w> = ResMut<'w, T>;

    fn init(_: &Prepare<'_>) {}

    fn resources(uses: &mut Vec<ResourceUse>) {
        uses.push(ResourceUse::write(ResourceKey::of::<T>(), true));
    }

    fn access(_: &mut Vec<Access>) -> Result<(), QueryError> {
        Ok(())
    }

    fn select(_: &(), _: &ArchetypeView<'_>, _: &mut Vec<ColumnNeed>) -> bool {
        false
    }

    fn fetch<'w>(_: &(), _: Vec<ColumnSet<'w>>, run: &mut RunContext<'w>) -> ResMut<'w, T> {
        let plain = run
            .resources
            .unique::<Plain<T>>(TypeId::of::<T>())
            .expect("the scheduler skips a system whose required resource is missing");
        let (this_run, last_run) = (run.this_run, run.last_run);
        let Plain(value, added, changed) = plain;
        ResMut {
            value,
            added: *added,
            changed,
            this_run,
            last_run,
        }
    }
}

impl<T: Resource> sealed::SealedParam for Option<Res<'_, T>> {}

impl<T: Resource> SystemParam for Option<Res<'_, T>> {
    type State = ();
    type Item<'w> = Option<Res<'w, T>>;

    fn init(_: &Prepare<'_>) {}

    fn resources(uses: &mut Vec<ResourceUse>) {
        uses.push(ResourceUse::read(ResourceKey::of::<T>(), false));
    }

    fn access(_: &mut Vec<Access>) -> Result<(), QueryError> {
        Ok(())
    }

    fn select(_: &(), _: &ArchetypeView<'_>, _: &mut Vec<ColumnNeed>) -> bool {
        false
    }

    fn fetch<'w>(_: &(), _: Vec<ColumnSet<'w>>, run: &mut RunContext<'w>) -> Option<Res<'w, T>> {
        let last_run = run.last_run;
        run.resources
            .shared::<Plain<T>>(TypeId::of::<T>())
            .map(|plain| Res {
                value: &plain.0,
                added: plain.1,
                changed: plain.2,
                last_run,
            })
    }
}

impl<T: Resource> sealed::SealedParam for Option<ResMut<'_, T>> {}

impl<T: Resource> SystemParam for Option<ResMut<'_, T>> {
    type State = ();
    type Item<'w> = Option<ResMut<'w, T>>;

    fn init(_: &Prepare<'_>) {}

    fn resources(uses: &mut Vec<ResourceUse>) {
        uses.push(ResourceUse::write(ResourceKey::of::<T>(), false));
    }

    fn access(_: &mut Vec<Access>) -> Result<(), QueryError> {
        Ok(())
    }

    fn select(_: &(), _: &ArchetypeView<'_>, _: &mut Vec<ColumnNeed>) -> bool {
        false
    }

    fn fetch<'w>(_: &(), _: Vec<ColumnSet<'w>>, run: &mut RunContext<'w>) -> Option<ResMut<'w, T>> {
        let (this_run, last_run) = (run.this_run, run.last_run);
        run.resources
            .unique::<Plain<T>>(TypeId::of::<T>())
            .map(|plain| {
                let Plain(value, added, changed) = plain;
                ResMut {
                    value,
                    added: *added,
                    changed,
                    this_run,
                    last_run,
                }
            })
    }
}

impl<E: Send + Sync + 'static> sealed::SealedParam for EventWriter<'_, E> {}

impl<E: Send + Sync + 'static> SystemParam for EventWriter<'_, E> {
    type State = ();
    type Item<'w> = EventWriter<'w, E>;

    fn init(_: &Prepare<'_>) {}

    fn resources(uses: &mut Vec<ResourceUse>) {
        uses.push(ResourceUse::write(ResourceKey::of::<Events<E>>(), true));
    }

    fn ensure(resources: &mut Resources) {
        resources.stored_or_insert_with(TypeId::of::<Events<E>>(), Events::<E>::default);
    }

    fn access(_: &mut Vec<Access>) -> Result<(), QueryError> {
        Ok(())
    }

    fn select(_: &(), _: &ArchetypeView<'_>, _: &mut Vec<ColumnNeed>) -> bool {
        false
    }

    fn fetch<'w>(_: &(), _: Vec<ColumnSet<'w>>, run: &mut RunContext<'w>) -> EventWriter<'w, E> {
        EventWriter(
            run.resources
                .unique::<Events<E>>(TypeId::of::<Events<E>>())
                .expect("the scheduler skips a system whose required resource is missing"),
        )
    }
}

impl<E: Send + Sync + 'static> sealed::SealedParam for EventReader<'_, E> {}

impl<E: Send + Sync + 'static> SystemParam for EventReader<'_, E> {
    /// What the reader has read: the index of the next event it will see.
    type State = Arc<AtomicU64>;
    type Item<'w> = EventReader<'w, E>;

    fn init(_: &Prepare<'_>) -> Arc<AtomicU64> {
        Arc::new(AtomicU64::new(0))
    }

    fn refresh(_: &mut Arc<AtomicU64>, _: &Prepare<'_>) {}

    fn resources(uses: &mut Vec<ResourceUse>) {
        uses.push(ResourceUse::read(ResourceKey::of::<Events<E>>(), true));
    }

    fn ensure(resources: &mut Resources) {
        resources.stored_or_insert_with(TypeId::of::<Events<E>>(), Events::<E>::default);
    }

    fn access(_: &mut Vec<Access>) -> Result<(), QueryError> {
        Ok(())
    }

    fn select(_: &Arc<AtomicU64>, _: &ArchetypeView<'_>, _: &mut Vec<ColumnNeed>) -> bool {
        false
    }

    fn fetch<'w>(
        state: &Arc<AtomicU64>,
        _: Vec<ColumnSet<'w>>,
        run: &mut RunContext<'w>,
    ) -> EventReader<'w, E> {
        EventReader {
            events: run
                .resources
                .shared::<Events<E>>(TypeId::of::<Events<E>>())
                .expect("the scheduler skips a system whose required resource is missing"),
            cursor: Arc::clone(state),
        }
    }
}

impl sealed::SealedParam for Hierarchy<'_> {}

impl SystemParam for Hierarchy<'_> {
    type State = ();
    type Item<'w> = Hierarchy<'w>;

    fn init(_: &Prepare<'_>) {}

    fn access(_: &mut Vec<Access>) -> Result<(), QueryError> {
        Ok(())
    }

    fn select(_: &(), _: &ArchetypeView<'_>, _: &mut Vec<ColumnNeed>) -> bool {
        false
    }

    fn fetch<'w>(_: &(), _: Vec<ColumnSet<'w>>, run: &mut RunContext<'w>) -> Hierarchy<'w> {
        Hierarchy(run.hierarchy)
    }
}

/// The parameters of a system function, as a tuple of up to eight [`SystemParam`]s.
pub trait SystemParams: sealed::SealedParams {
    /// The states of the parameters.
    type State: Send + 'static;
    /// What the system function receives.
    type Item<'w>;

    /// Resolves the parameters in a world.
    fn init(prepare: &Prepare<'_>) -> Self::State;
    /// Resolves the parameters in a world again, keeping the state that has to last.
    fn refresh(state: &mut Self::State, prepare: &Prepare<'_>);
    /// Every use of a resource among the parameters.
    fn resources() -> Vec<ResourceUse>;
    /// Makes what the parameters need in the world's resources.
    fn ensure(resources: &mut Resources);
    /// The access of every query among the parameters.
    ///
    /// # Errors
    ///
    /// [`QueryError::ConflictingAccess`].
    fn access() -> Result<Vec<Access>, QueryError>;
    /// The names of the parameters that a system can have only once.
    fn exclusives() -> Vec<&'static str>;
    /// For one archetype: for each parameter, the columns it needs, or `None` if it does not take part.
    fn plan(state: &Self::State, archetype: &ArchetypeView<'_>) -> Vec<Option<Vec<ColumnNeed>>>;
    /// The number of parameters.
    fn count() -> usize;
    /// Builds what the system function receives.
    fn fetch<'w>(state: &Self::State, run: &mut RunContext<'w>) -> Self::Item<'w>;
}

macro_rules! tuple_params {
    ($(($($p:ident $v:ident),+))+) => {$(
        impl<$($p: SystemParam),+> sealed::SealedParams for ($($p,)+) {}

        impl<$($p: SystemParam),+> SystemParams for ($($p,)+) {
            type State = ($($p::State,)+);
            type Item<'w> = ($($p::Item<'w>,)+);

            fn init(prepare: &Prepare<'_>) -> Self::State {
                ($($p::init(prepare),)+)
            }

            fn refresh(state: &mut Self::State, prepare: &Prepare<'_>) {
                let ($($v,)+) = state;
                $($p::refresh($v, prepare);)+
            }

            fn resources() -> Vec<ResourceUse> {
                let mut uses = Vec::new();
                $($p::resources(&mut uses);)+
                uses
            }

            fn ensure(resources: &mut Resources) {
                $($p::ensure(resources);)+
            }

            fn access() -> Result<Vec<Access>, QueryError> {
                let mut queries = Vec::new();
                $($p::access(&mut queries)?;)+
                Ok(queries)
            }

            fn exclusives() -> Vec<&'static str> {
                let mut names = Vec::new();
                $(if let Some(name) = $p::exclusive() { names.push(name); })+
                names
            }

            fn plan(state: &Self::State, archetype: &ArchetypeView<'_>) -> Vec<Option<Vec<ColumnNeed>>> {
                let ($($v,)+) = state;
                vec![$({
                    let mut needs = Vec::new();
                    $p::select($v, archetype, &mut needs).then_some(needs)
                }),+]
            }

            fn count() -> usize {
                [$(stringify!($p)),+].len()
            }

            fn fetch<'w>(state: &Self::State, run: &mut RunContext<'w>) -> Self::Item<'w> {
                let ($($v,)+) = state;
                ($({
                    let feed = run.next_feed();
                    $p::fetch($v, feed, run)
                },)+)
            }
        }

        impl<Func, $($p: SystemParam),+> SystemParamFunction<fn($($p,)+)> for Func
        where
            Func: Send + 'static,
            for<'a> &'a mut Func:
                FnMut($($p),+) + FnMut($(<$p as SystemParam>::Item<'_>),+),
        {
            type Params = ($($p,)+);

            fn run(&mut self, items: <Self::Params as SystemParams>::Item<'_>) {
                // The helper makes the compiler pick the call with the parameters' items (the second `FnMut`
                // bound) instead of the one with the parameter types themselves.
                #[allow(clippy::too_many_arguments)]
                fn call_inner<$($p,)+>(mut f: impl FnMut($($p,)+), $($v: $p,)+) {
                    f($($v,)+);
                }
                let ($($v,)+) = items;
                call_inner(self, $($v),+);
            }
        }
    )+};
}

tuple_params! {
    (P0 p0)
    (P0 p0, P1 p1)
    (P0 p0, P1 p1, P2 p2)
    (P0 p0, P1 p1, P2 p2, P3 p3)
    (P0 p0, P1 p1, P2 p2, P3 p3, P4 p4)
    (P0 p0, P1 p1, P2 p2, P3 p3, P4 p4, P5 p5)
    (P0 p0, P1 p1, P2 p2, P3 p3, P4 p4, P5 p5, P6 p6)
    (P0 p0, P1 p1, P2 p2, P3 p3, P4 p4, P5 p5, P6 p6, P7 p7)
}

/// A function that can be a system. Implemented for functions and closures of one to eight [`SystemParam`]s; the
/// `Marker` type is there for the compiler only.
pub trait SystemParamFunction<Marker>: Send + 'static {
    /// The parameters of the function.
    type Params: SystemParams;

    /// Calls the function.
    fn run(&mut self, items: <Self::Params as SystemParams>::Item<'_>);
}

/// Something that can be added to a [`Schedule`](crate::Schedule) as a system: a function of
/// [`SystemParam`]s.
pub trait IntoSystem<Marker> {
    /// Makes the system.
    ///
    /// # Errors
    ///
    /// [`SystemError`] if the function's parameters conflict with each other.
    fn into_system(self) -> Result<System, SystemError>;
}

/// Why a function cannot be a system.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SystemError {
    /// One of the queries among the parameters accesses a type twice with a write.
    #[error("system `{system}`: {source}")]
    Query {
        /// The system.
        system: String,
        /// The problem.
        source: QueryError,
    },
    /// Two queries among the parameters would change data the other one uses, so the system could not hold both.
    #[error(
        "system `{system}`: its queries {first} and {second} conflict (one changes a component type that the other uses)"
    )]
    ConflictingParams {
        /// The system.
        system: String,
        /// The position of the first query among the query parameters, from 0.
        first: usize,
        /// The position of the second.
        second: usize,
    },
    /// A resource is used twice by one system and one of the uses changes it (`Res<T>` with `ResMut<T>`, two
    /// `ResMut<T>`, or an event reader with a writer of the same type).
    #[error("system `{system}`: the resource `{resource}` is used twice and one use changes it")]
    ConflictingResource {
        /// The system.
        system: String,
        /// The name of the resource type.
        resource: &'static str,
    },
    /// A parameter that a system can have only once is there twice.
    #[error("system `{system}`: more than one `{param}` parameter")]
    DuplicateParam {
        /// The system.
        system: String,
        /// The parameter.
        param: &'static str,
    },
}

/// The function of an exclusive system.
pub(crate) type ExclusiveFn = Box<dyn FnMut(&mut World) + Send>;

/// The parameters of an exclusive system: none, it gets the world itself.
struct ExclusiveSystem;

impl ErasedSystem for ExclusiveSystem {
    fn refresh(&mut self, _: &Prepare<'_>) {}

    fn ensure(&self, _: &mut Resources) {}

    fn plan(&self, _: &ArchetypeView<'_>) -> Vec<Option<Vec<ColumnNeed>>> {
        Vec::new()
    }

    fn param_count(&self) -> usize {
        0
    }

    fn last_run(&self) -> u64 {
        0
    }

    fn run<'w>(
        &mut self,
        _: Vec<Vec<ColumnSet<'w>>>,
        _: ResourceFeed<'w>,
        _: HierarchyView<'w>,
        _: FrameContext,
        _: &'w mut Commands,
        _: u64,
    ) {
    }
}

/// A system, ready to be added to a [`Schedule`](crate::Schedule): a function with the state of its parameters.
pub struct System {
    pub(crate) name: String,
    pub(crate) queries: Vec<Access>,
    pub(crate) resources: ResourceAccess,
    pub(crate) inner: Box<dyn ErasedSystem>,
    /// For a system that takes `&mut World`: the function; it conflicts with every other system.
    pub(crate) exclusive: Option<ExclusiveFn>,
}

impl System {
    /// The name: the type of the function unless [`named`](Self::named) gave another.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Gives the system a name, for reports and messages.
    #[must_use]
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// The access of each of the system's query parameters.
    #[must_use]
    pub fn queries(&self) -> &[Access] {
        &self.queries
    }

    /// A system that takes the whole world, for work that cannot be split into queries (propagating transforms,
    /// rebuilding an index). It runs alone: every system added before it is finished and every system added after
    /// it waits, so it is a barrier inside its stage, and it needs no parameters. Its changes take effect at
    /// once, not at the end of the stage.
    #[must_use]
    pub fn exclusive(
        name: impl Into<String>,
        function: impl FnMut(&mut World) + Send + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            queries: Vec::new(),
            resources: ResourceAccess::default(),
            inner: Box::new(ExclusiveSystem),
            exclusive: Some(Box::new(function)),
        }
    }

    /// Whether the system takes the whole world (see [`exclusive`](Self::exclusive)).
    #[must_use]
    pub fn is_exclusive(&self) -> bool {
        self.exclusive.is_some()
    }

    /// The resources the system reads, changes and cannot run without.
    #[must_use]
    pub fn resources(&self) -> &ResourceAccess {
        &self.resources
    }

    /// Whether this system and `other` can run at the same time: no query of one conflicts with a query of the
    /// other (see [`Access::is_compatible`]) and neither changes a resource that the other uses.
    #[must_use]
    pub fn is_compatible(&self, other: &Self) -> bool {
        if self.exclusive.is_some() || other.exclusive.is_some() {
            return false;
        }
        self.queries
            .iter()
            .all(|a| other.queries.iter().all(|b| a.is_compatible(b)))
            && self.resources.is_compatible(&other.resources)
    }

    /// The tick of the system's last run: [`Added`](crate::Added), [`Changed`](crate::Changed) and `is_changed`
    /// compare against it. [`Tick::ZERO`](crate::Tick::ZERO) before the first run.
    #[must_use]
    pub fn last_run(&self) -> crate::Tick {
        crate::Tick(self.inner.last_run())
    }

    /// The names of the required resources that `store` lacks.
    pub(crate) fn missing(&self, store: &Resources) -> Vec<&'static str> {
        self.resources.missing(store)
    }
}

/// A system with its parameter types erased.
pub(crate) trait ErasedSystem: Send {
    /// Resolves the parameters in a world.
    fn refresh(&mut self, prepare: &Prepare<'_>);
    /// Makes what the parameters need in the world's resources.
    fn ensure(&self, resources: &mut Resources);
    /// For one archetype: for each parameter, the columns it needs, or `None`.
    fn plan(&self, archetype: &ArchetypeView<'_>) -> Vec<Option<Vec<ColumnNeed>>>;
    /// The number of parameters.
    fn param_count(&self) -> usize;
    /// The tick of the system's last run (zero before the first).
    fn last_run(&self) -> u64;
    /// Runs the function with the sets chosen for its parameters; changes it makes are recorded at `this_run`.
    fn run<'w>(
        &mut self,
        feeds: Vec<Vec<ColumnSet<'w>>>,
        resources: ResourceFeed<'w>,
        hierarchy: HierarchyView<'w>,
        frame: FrameContext,
        commands: &'w mut Commands,
        this_run: u64,
    );
}

struct FunctionSystem<Marker, F: SystemParamFunction<Marker>> {
    function: F,
    state: <F::Params as SystemParams>::State,
    last_run: u64,
    _marker: PhantomData<fn() -> Marker>,
}

impl<Marker, F> ErasedSystem for FunctionSystem<Marker, F>
where
    Marker: 'static,
    F: SystemParamFunction<Marker>,
{
    fn refresh(&mut self, prepare: &Prepare<'_>) {
        <F::Params as SystemParams>::refresh(&mut self.state, prepare);
    }

    fn ensure(&self, resources: &mut Resources) {
        <F::Params as SystemParams>::ensure(resources);
    }

    fn plan(&self, archetype: &ArchetypeView<'_>) -> Vec<Option<Vec<ColumnNeed>>> {
        <F::Params as SystemParams>::plan(&self.state, archetype)
    }

    fn param_count(&self) -> usize {
        <F::Params as SystemParams>::count()
    }

    fn last_run(&self) -> u64 {
        self.last_run
    }

    fn run<'w>(
        &mut self,
        mut feeds: Vec<Vec<ColumnSet<'w>>>,
        resources: ResourceFeed<'w>,
        hierarchy: HierarchyView<'w>,
        frame: FrameContext,
        commands: &'w mut Commands,
        this_run: u64,
    ) {
        let last_run = self.last_run;
        for set in feeds.iter_mut().flatten() {
            set.this_run = this_run;
            set.last_run = last_run;
        }
        let mut run = RunContext {
            feeds: feeds.into_iter(),
            frame,
            commands: Some(commands),
            resources,
            hierarchy,
            this_run,
            last_run,
        };
        let items = <F::Params as SystemParams>::fetch(&self.state, &mut run);
        self.function.run(items);
        self.last_run = this_run;
    }
}

impl<Marker, F> IntoSystem<Marker> for F
where
    Marker: 'static,
    F: SystemParamFunction<Marker>,
{
    fn into_system(self) -> Result<System, SystemError> {
        let name = std::any::type_name::<F>().to_owned();
        let queries =
            <F::Params as SystemParams>::access().map_err(|source| SystemError::Query {
                system: name.clone(),
                source,
            })?;
        for (second, later) in queries.iter().enumerate() {
            if let Some(first) = queries[..second]
                .iter()
                .position(|earlier| !earlier.is_compatible(later))
            {
                return Err(SystemError::ConflictingParams {
                    system: name,
                    first,
                    second,
                });
            }
        }
        let resources = ResourceAccess::collect(&<F::Params as SystemParams>::resources())
            .map_err(|key| SystemError::ConflictingResource {
                system: name.clone(),
                resource: key.name(),
            })?;
        let mut seen: Vec<&'static str> = Vec::new();
        for param in <F::Params as SystemParams>::exclusives() {
            if seen.contains(&param) {
                return Err(SystemError::DuplicateParam {
                    system: name,
                    param,
                });
            }
            seen.push(param);
        }
        let state =
            <F::Params as SystemParams>::init(&Prepare(&crate::component::Components::default()));
        Ok(System {
            name,
            queries,
            resources,
            exclusive: None,
            inner: Box::new(FunctionSystem::<Marker, F> {
                function: self,
                state,
                last_run: 0,
                _marker: PhantomData,
            }),
        })
    }
}
