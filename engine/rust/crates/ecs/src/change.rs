//! Change detection: ticks, and the wrappers that record a change when you make one.
//!
//! The world keeps a counter, the **change tick**. Every component value remembers the tick at which it was added
//! and the tick at which it was last changed (see `column`), and every system remembers the tick at which it last
//! ran. A value is **added** for a system if it was added after the system's last run, and **changed** if it was
//! changed after it (an add counts as a change). The filters [`Added`](crate::Added) and [`Changed`](crate::Changed)
//! ask exactly that, row by row, and [`Ref`] and [`Mut`] answer it for the value in hand.
//!
//! * A system gets a tick of its own for every run, so two systems never share one: whatever a system changes is
//!   newer than what ran before it and older than what runs after it, and a system that reads a change made by an
//!   earlier system in the same frame, or by a later one in the frame before, sees it once.
//! * **Changing means asking for the value mutably.** [`Mut`] records the change when it is dereferenced mutably
//!   (`*value = ...`, `value.x += 1.0`), not when it is made, so a query over `&mut T` that only reads some rows
//!   marks only the rows it wrote. A system does not see its own changes as changes on its next run.
//! * Code with `&mut World` marks a change when it asks for the value: [`World::get_mut`](crate::World::get_mut),
//!   inserting, and the object-model calls that change a component all do.
//! * Removal is not tracked (there is nothing left to carry a tick); a system that needs to know about removals
//!   watches for the events of the scene instead.

use std::ops::{Deref, DerefMut};

/// A moment in the life of a world, counted in changes. Later moments compare greater.
///
/// [`Tick::ZERO`] is before everything: against it every value that ever was added or changed is new.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tick(pub(crate) u64);

impl Tick {
    /// The moment before any change.
    pub const ZERO: Self = Self(0);

    /// The number of the tick, for logging.
    #[must_use]
    pub fn get(self) -> u64 {
        self.0
    }
}

/// A shared reference to a component that also knows whether it is new: what a query of `Ref<T>` hands out. It
/// derefs to the value.
pub struct Ref<'w, T> {
    pub(crate) value: &'w T,
    pub(crate) added: u64,
    pub(crate) changed: u64,
    pub(crate) last_run: u64,
}

impl<T> Ref<'_, T> {
    /// Whether the value was added after the last run of the system (or after the tick the query was made with).
    #[must_use]
    pub fn is_added(&self) -> bool {
        self.added > self.last_run
    }

    /// Whether the value was changed or added after the last run.
    #[must_use]
    pub fn is_changed(&self) -> bool {
        self.changed > self.last_run
    }

    /// The tick at which the value was added.
    #[must_use]
    pub fn added(&self) -> Tick {
        Tick(self.added)
    }

    /// The tick at which the value was last changed.
    #[must_use]
    pub fn last_changed(&self) -> Tick {
        Tick(self.changed)
    }
}

impl<T> Deref for Ref<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value
    }
}

/// A unique reference to a component that records a change when it is used to change the value: what a query of
/// `&mut T` hands out. It derefs to the value, and dereferencing it mutably marks the value as changed.
pub struct Mut<'w, T> {
    pub(crate) value: &'w mut T,
    pub(crate) added: u64,
    pub(crate) changed: &'w mut u64,
    pub(crate) this_run: u64,
    pub(crate) last_run: u64,
}

impl<'w, T> Mut<'w, T> {
    /// Whether the value was added after the last run of the system (or after the tick the query was made with).
    #[must_use]
    pub fn is_added(&self) -> bool {
        self.added > self.last_run
    }

    /// Whether the value was changed or added after the last run (changes made through this `Mut` count).
    #[must_use]
    pub fn is_changed(&self) -> bool {
        *self.changed > self.last_run
    }

    /// Marks the value as changed without touching it, for a change that was made some other way.
    pub fn set_changed(&mut self) {
        *self.changed = self.this_run;
    }

    /// The value for changing **without** marking it: for a change that must not wake the systems that watch it.
    pub fn bypass_change_detection(&mut self) -> &mut T {
        self.value
    }

    /// The plain reference, marking the value as changed (it can be used to change it).
    #[must_use]
    pub fn into_inner(self) -> &'w mut T {
        *self.changed = self.this_run;
        self.value
    }
}

impl<T> Deref for Mut<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value
    }
}

impl<T> DerefMut for Mut<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        *self.changed = self.this_run;
        self.value
    }
}
