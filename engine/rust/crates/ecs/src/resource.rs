//! Resources: values that exist once per world, not once per entity.
//!
//! A resource is any `Send + Sync + 'static` value: a clock, an input snapshot, a configuration. A world holds at
//! most one resource of each type. Code with `&mut World` reaches them with [`World::insert_resource`],
//! [`World::resource`] and [`World::resource_mut`]; a system asks for them with the parameters [`Res`] and
//! [`ResMut`] (or `Option<Res<T>>` / `Option<ResMut<T>>` when the resource may be missing), and the scheduler
//! treats them like components: a system that changes a resource never runs at the same time as another system
//! that uses it.
//!
//! Resources are not reflected and do not take part in scene files (D21). Like components they remember when they
//! were added and last changed (E8): [`Res`] and [`ResMut`] answer `is_added` and `is_changed` for the system that
//! asks, and [`ResMut`] records a change when it is dereferenced mutably (see [`Tick`](crate::Tick)).

use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut};

use crate::world::World;

/// A value that a world can hold once: anything `Send + Sync + 'static`. There is nothing to implement.
pub trait Resource: Send + Sync + 'static {}

impl<T: Send + Sync + 'static> Resource for T {}

/// What the store keeps behind one type id. Resources are wrapped in [`Plain`]; event queues implement it
/// themselves so that they can move on to the next frame.
pub(crate) trait Stored: Any + Send + Sync {
    /// Called once at the start of every frame (see [`World::advance_events`]).
    fn advance(&mut self) {}
}

/// A resource in the store, with the tick it was added at and the tick it was last changed at.
pub(crate) struct Plain<T>(pub(crate) T, pub(crate) u64, pub(crate) u64);

impl<T: Resource> Stored for Plain<T> {}

/// A resource type, by identity, with its name for messages.
#[derive(Copy, Clone, Debug)]
pub struct ResourceKey {
    pub(crate) id: TypeId,
    name: &'static str,
}

impl ResourceKey {
    /// The key of the type `T`.
    #[must_use]
    pub fn of<T: 'static>() -> Self {
        Self {
            id: TypeId::of::<T>(),
            name: std::any::type_name::<T>(),
        }
    }

    /// The name of the type, for messages.
    #[must_use]
    pub fn name(&self) -> &'static str {
        self.name
    }
}

impl PartialEq for ResourceKey {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for ResourceKey {}

/// One use of a resource by a system parameter, as collected when a system is made.
#[derive(Copy, Clone, Debug)]
pub struct ResourceUse {
    pub(crate) key: ResourceKey,
    pub(crate) write: bool,
    pub(crate) required: bool,
}

impl ResourceUse {
    /// A use that only reads. `required` says whether the system cannot run without the resource.
    #[must_use]
    pub fn read(key: ResourceKey, required: bool) -> Self {
        Self {
            key,
            write: false,
            required,
        }
    }

    /// A use that changes the resource.
    #[must_use]
    pub fn write(key: ResourceKey, required: bool) -> Self {
        Self {
            key,
            write: true,
            required,
        }
    }
}

/// The resources a system reads, changes and cannot run without. Like [`Access`](crate::Access) it depends on
/// the types of the system's parameters only, so a scheduler can compute it once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResourceAccess {
    reads: Vec<ResourceKey>,
    writes: Vec<ResourceKey>,
    required: Vec<ResourceKey>,
}

impl ResourceAccess {
    /// Collects the uses of one system, or says which resource is used twice with a write.
    ///
    /// # Errors
    ///
    /// The key of a resource that is used more than once, one of the uses being a write.
    pub(crate) fn collect(uses: &[ResourceUse]) -> Result<Self, ResourceKey> {
        let mut access = Self::default();
        for (index, usage) in uses.iter().enumerate() {
            let clash = uses[..index]
                .iter()
                .any(|earlier| earlier.key == usage.key && (earlier.write || usage.write));
            if clash {
                return Err(usage.key);
            }
            let list = if usage.write {
                &mut access.writes
            } else {
                &mut access.reads
            };
            if !list.contains(&usage.key) {
                list.push(usage.key);
            }
            if usage.required && !access.required.contains(&usage.key) {
                access.required.push(usage.key);
            }
        }
        Ok(access)
    }

    /// The resources the system only reads.
    #[must_use]
    pub fn reads(&self) -> &[ResourceKey] {
        &self.reads
    }

    /// The resources the system changes.
    #[must_use]
    pub fn writes(&self) -> &[ResourceKey] {
        &self.writes
    }

    /// The resources that must exist for the system to run; a system whose required resource is missing is
    /// skipped and reported (D23).
    #[must_use]
    pub fn required(&self) -> &[ResourceKey] {
        &self.required
    }

    /// Whether the system uses no resource.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.reads.is_empty() && self.writes.is_empty()
    }

    /// Whether two systems can run at the same time as far as resources go: neither changes one that the other
    /// uses.
    #[must_use]
    pub fn is_compatible(&self, other: &Self) -> bool {
        let touches = |a: &Self, b: &Self| {
            a.writes
                .iter()
                .any(|key| b.reads.contains(key) || b.writes.contains(key))
        };
        !touches(self, other) && !touches(other, self)
    }

    /// The names of the required resources that `store` does not have.
    pub(crate) fn missing(&self, store: &Resources) -> Vec<&'static str> {
        self.required
            .iter()
            .filter(|key| !store.map.contains_key(&key.id))
            .map(ResourceKey::name)
            .collect()
    }

    fn keys(&self) -> impl Iterator<Item = &ResourceKey> {
        self.writes.iter().chain(&self.reads)
    }
}

/// The resources of a world: one value per type.
#[derive(Default)]
pub struct Resources {
    pub(crate) map: HashMap<TypeId, Box<dyn Stored>>,
}

impl Resources {
    /// Puts `value` in the store as added (or, if it replaces one, changed) at `tick`; returns the value replaced.
    pub(crate) fn insert<T: Resource>(&mut self, value: T, tick: u64) -> Option<T> {
        let old = self
            .map
            .insert(TypeId::of::<T>(), Box::new(Plain(value, tick, tick)));
        let old: Box<dyn Any> = old?;
        let old = old.downcast::<Plain<T>>().ok()?;
        // A replaced resource keeps the tick it was first added at.
        if let Some(stored) = self.map.get_mut(&TypeId::of::<T>()) {
            let stored: &mut dyn Any = &mut **stored;
            if let Some(stored) = stored.downcast_mut::<Plain<T>>() {
                stored.1 = old.1;
            }
        }
        Some(old.0)
    }

    pub(crate) fn remove<T: Resource>(&mut self) -> Option<T> {
        let old: Box<dyn Any> = self.map.remove(&TypeId::of::<T>())?;
        old.downcast::<Plain<T>>().ok().map(|plain| plain.0)
    }

    pub(crate) fn get<T: Resource>(&self) -> Option<&T> {
        let stored: &dyn Any = &**self.map.get(&TypeId::of::<T>())?;
        stored.downcast_ref::<Plain<T>>().map(|plain| &plain.0)
    }

    /// The resource for changing; counts as a change at `tick`.
    pub(crate) fn get_mut<T: Resource>(&mut self, tick: u64) -> Option<&mut T> {
        let stored: &mut dyn Any = &mut **self.map.get_mut(&TypeId::of::<T>())?;
        stored.downcast_mut::<Plain<T>>().map(|plain| {
            plain.2 = tick;
            &mut plain.0
        })
    }

    /// The stored value under `id`, if it is an `S`.
    pub(crate) fn get_stored<S: Stored>(&self, id: TypeId) -> Option<&S> {
        let stored: &dyn Any = &**self.map.get(&id)?;
        stored.downcast_ref::<S>()
    }

    /// The stored value under `id`, made by `make` if there is none yet.
    pub(crate) fn stored_or_insert_with<S: Stored>(
        &mut self,
        id: TypeId,
        make: impl FnOnce() -> S,
    ) -> &mut S {
        let stored: &mut dyn Any = &mut **self.map.entry(id).or_insert_with(|| Box::new(make()));
        stored
            .downcast_mut::<S>()
            .expect("a type id is stored with one kind of value")
    }

    pub(crate) fn advance(&mut self) {
        for stored in self.map.values_mut() {
            stored.advance();
        }
    }
}

pub(crate) enum ResourceRef<'w> {
    Shared(&'w dyn Stored),
    Unique(&'w mut dyn Stored),
    Taken,
}

/// The resources taken apart for one system run: each can be taken once as unique, or any number of times as
/// shared. Made by the scheduler.
pub struct ResourceFeed<'w> {
    map: HashMap<TypeId, ResourceRef<'w>>,
}

impl<'w> ResourceFeed<'w> {
    pub(crate) fn shared<S: Stored>(&self, id: TypeId) -> Option<&'w S> {
        let ResourceRef::Shared(stored) = self.map.get(&id)? else {
            return None;
        };
        let stored: &'w dyn Any = *stored;
        stored.downcast_ref::<S>()
    }

    pub(crate) fn unique<S: Stored>(&mut self, id: TypeId) -> Option<&'w mut S> {
        let slot = self.map.get_mut(&id)?;
        match std::mem::replace(slot, ResourceRef::Taken) {
            ResourceRef::Unique(stored) => {
                let stored: &'w mut dyn Any = stored;
                stored.downcast_mut::<S>()
            }
            other => {
                *slot = other;
                None
            }
        }
    }
}

/// Takes the resources of `store` apart for the systems of one wave: for each system, what it uses. A resource
/// that one system changes goes to that system alone; one that several only read goes to all of them as a
/// shared reference. The systems of a wave never conflict, so this cannot fail.
pub(crate) fn split_resources<'w>(
    store: &'w mut Resources,
    accesses: &[&ResourceAccess],
) -> Vec<ResourceFeed<'w>> {
    let wanted: HashSet<TypeId> = accesses
        .iter()
        .flat_map(|access| access.keys().map(|key| key.id))
        .collect();
    let mut slots: HashMap<TypeId, ResourceRef<'w>> = store
        .map
        .iter_mut()
        .filter(|(id, _)| wanted.contains(id))
        .map(|(id, stored)| (*id, ResourceRef::Unique(&mut **stored)))
        .collect();
    let mut feeds: Vec<ResourceFeed<'w>> = accesses
        .iter()
        .map(|_| ResourceFeed {
            map: HashMap::new(),
        })
        .collect();
    for (feed, access) in feeds.iter_mut().zip(accesses) {
        for key in access.writes() {
            let Some(slot) = slots.get_mut(&key.id) else {
                continue;
            };
            let ResourceRef::Unique(stored) = std::mem::replace(slot, ResourceRef::Taken) else {
                unreachable!("systems of one wave never change what another uses");
            };
            feed.map.insert(key.id, ResourceRef::Unique(stored));
        }
        for key in access.reads() {
            let Some(slot) = slots.get_mut(&key.id) else {
                continue;
            };
            let shared: &'w dyn Stored = match std::mem::replace(slot, ResourceRef::Taken) {
                ResourceRef::Unique(stored) => stored,
                ResourceRef::Shared(stored) => stored,
                ResourceRef::Taken => {
                    unreachable!("systems of one wave never change what another uses")
                }
            };
            *slot = ResourceRef::Shared(shared);
            feed.map.insert(key.id, ResourceRef::Shared(shared));
        }
    }
    feeds
}

/// A system parameter: shared access to the resource `T`. The system is skipped (and reported) when the world has
/// no `T`; take `Option<Res<T>>` to run without it.
pub struct Res<'w, T: Resource> {
    pub(crate) value: &'w T,
    pub(crate) added: u64,
    pub(crate) changed: u64,
    pub(crate) last_run: u64,
}

impl<T: Resource> Res<'_, T> {
    /// Whether the resource was added after the last run of this system.
    #[must_use]
    pub fn is_added(&self) -> bool {
        self.added > self.last_run
    }

    /// Whether the resource was added or changed after the last run of this system.
    #[must_use]
    pub fn is_changed(&self) -> bool {
        self.changed > self.last_run
    }
}

impl<T: Resource> Deref for Res<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value
    }
}

/// A system parameter: unique access to the resource `T`; dereferencing it mutably records a change. The system is
/// skipped (and reported) when the world has no `T`; take `Option<ResMut<T>>` to run without it.
pub struct ResMut<'w, T: Resource> {
    pub(crate) value: &'w mut T,
    pub(crate) added: u64,
    pub(crate) changed: &'w mut u64,
    pub(crate) this_run: u64,
    pub(crate) last_run: u64,
}

impl<T: Resource> ResMut<'_, T> {
    /// Whether the resource was added after the last run of this system.
    #[must_use]
    pub fn is_added(&self) -> bool {
        self.added > self.last_run
    }

    /// Whether the resource was added or changed after the last run (changes made through this parameter count).
    #[must_use]
    pub fn is_changed(&self) -> bool {
        *self.changed > self.last_run
    }

    /// Marks the resource as changed without touching it.
    pub fn set_changed(&mut self) {
        *self.changed = self.this_run;
    }

    /// The resource for changing **without** marking it.
    pub fn bypass_change_detection(&mut self) -> &mut T {
        self.value
    }
}

impl<T: Resource> Deref for ResMut<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value
    }
}

impl<T: Resource> DerefMut for ResMut<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        *self.changed = self.this_run;
        self.value
    }
}

impl World {
    /// Puts `value` in the world as the resource of its type and returns the one it replaces.
    pub fn insert_resource<T: Resource>(&mut self, value: T) -> Option<T> {
        let tick = self.change_tick;
        self.resources.insert(value, tick)
    }

    /// Makes the resource `T` from its default if the world has none.
    pub fn init_resource<T: Resource + Default>(&mut self) {
        if !self.contains_resource::<T>() {
            let tick = self.change_tick;
            self.resources.insert(T::default(), tick);
        }
    }

    /// Takes the resource `T` out of the world.
    pub fn remove_resource<T: Resource>(&mut self) -> Option<T> {
        self.resources.remove()
    }

    /// The resource `T`, if the world has one.
    #[must_use]
    pub fn resource<T: Resource>(&self) -> Option<&T> {
        self.resources.get()
    }

    /// The resource `T` for changing, if the world has one. Counts as a change of the resource.
    pub fn resource_mut<T: Resource>(&mut self) -> Option<&mut T> {
        let tick = self.change_tick;
        self.resources.get_mut(tick)
    }

    /// Whether the resource `T` was added or changed after `since` (see [`World::checkpoint`]); `false` if the
    /// world has none.
    #[must_use]
    pub fn is_resource_changed<T: Resource>(&self, since: crate::Tick) -> bool {
        self.resources
            .get_stored::<Plain<T>>(TypeId::of::<T>())
            .is_some_and(|plain| plain.2 > since.0)
    }

    /// Whether the world has a resource of type `T`.
    #[must_use]
    pub fn contains_resource<T: Resource>(&self) -> bool {
        self.resources.map.contains_key(&TypeId::of::<T>())
    }
}
