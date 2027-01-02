//! Interned names of zones, events and counters.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

#[derive(Default)]
struct Names {
    ids: HashMap<&'static str, NameId>,
    names: Vec<&'static str>,
}

static NAMES: LazyLock<Mutex<Names>> = LazyLock::new(Mutex::default);

fn names() -> MutexGuard<'static, Names> {
    NAMES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A name, as a small number that is cheap to copy into an event and to hand
/// across a C ABI. Ids are unique within the process and shared by all
/// profilers.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NameId(u32);

impl NameId {
    /// The id of `name`; the same text always gives the same id.
    ///
    /// A new name is copied and **kept until the process ends**, so use a
    /// bounded set of names (no frame numbers or object ids in them).
    ///
    /// # Panics
    ///
    /// When more than `u32::MAX` different names are interned.
    #[must_use]
    pub fn intern(name: &str) -> Self {
        let mut names = names();
        if let Some(&id) = names.ids.get(name) {
            return id;
        }
        let id = Self(u32::try_from(names.names.len()).expect("too many profiler names"));
        let stored: &'static str = Box::leak(name.into());
        names.names.push(stored);
        names.ids.insert(stored, id);
        id
    }

    /// The text of the name.
    #[must_use]
    pub fn name(self) -> &'static str {
        // An id only comes from `intern`, so the entry exists.
        names().names[self.0 as usize]
    }

    /// The number behind the id.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}
