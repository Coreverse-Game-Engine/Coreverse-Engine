//! The hierarchy as systems see it: a read-only view of who is whose parent.
//!
//! Parents and children are part of the object-model contract and live in the world's entity table, not in
//! components (D3, kept in E6: a parent change is one list edit, the contract's own tests check it, and a scene file
//! stores it as part of the object). [`HierarchyView`] is the way to read that table without `&World`: a handle that
//! borrows the table and nothing else, so it can be given to systems that run in parallel. The table changes only
//! between waves (by commands, or by code with `&mut World`), never while a system runs, so a system sees a hierarchy
//! that does not change under it, and a parameter of this type never conflicts with anything.

use crate::entity::Entity;
use crate::world::{Record, Slot, World};

/// A read-only view of the hierarchy of a world: [`World::hierarchy`], or the [`Hierarchy`] parameter of a system.
///
/// It is `Copy`. Entities that are not alive have no parent and no children, and are not part of any walk.
#[derive(Copy, Clone)]
pub struct HierarchyView<'w> {
    slots: &'w [Slot],
    roots: &'w [Entity],
}

impl<'w> HierarchyView<'w> {
    pub(crate) fn new(slots: &'w [Slot], roots: &'w [Entity]) -> Self {
        Self { slots, roots }
    }

    fn record(&self, entity: Entity) -> Option<&'w Record> {
        self.slots
            .get(entity.index() as usize)
            .filter(|slot| slot.generation == entity.generation())
            .and_then(|slot| slot.record.as_ref())
    }

    /// Whether `entity` is alive.
    #[must_use]
    pub fn contains(&self, entity: Entity) -> bool {
        self.record(entity).is_some()
    }

    /// The parent of `entity`; `None` for a root and for an entity that is not alive.
    #[must_use]
    pub fn parent(&self, entity: Entity) -> Option<Entity> {
        self.record(entity)?.parent
    }

    /// The children of `entity` in the order they were added; empty for an entity that is not alive.
    #[must_use]
    pub fn children(&self, entity: Entity) -> &'w [Entity] {
        self.record(entity).map_or(&[], |record| &record.children)
    }

    /// The entities without a parent, in the order they became roots.
    #[must_use]
    pub fn roots(&self) -> &'w [Entity] {
        self.roots
    }

    /// The parent, the parent's parent, and so on up to a root.
    #[must_use]
    pub fn ancestors(&self, entity: Entity) -> Ancestors<'w> {
        Ancestors {
            view: *self,
            next: self.parent(entity),
        }
    }

    /// Every entity below `entity` (not `entity` itself), parents before their children, siblings in order.
    #[must_use]
    pub fn descendants(&self, entity: Entity) -> Descendants<'w> {
        Descendants {
            view: *self,
            stack: self.children(entity).iter().rev().copied().collect(),
        }
    }

    /// The number of ancestors of `entity` (zero for a root); `None` if it is not alive.
    #[must_use]
    pub fn depth(&self, entity: Entity) -> Option<usize> {
        self.contains(entity)
            .then(|| self.ancestors(entity).count())
    }

    /// The root `entity` hangs under (`entity` itself for a root); `None` if it is not alive.
    #[must_use]
    pub fn root_of(&self, entity: Entity) -> Option<Entity> {
        self.contains(entity)
            .then(|| self.ancestors(entity).last().unwrap_or(entity))
    }

    /// Whether `ancestor` is a (strict) ancestor of `entity`.
    #[must_use]
    pub fn is_ancestor_of(&self, ancestor: Entity, entity: Entity) -> bool {
        self.ancestors(entity).any(|other| other == ancestor)
    }

    /// Whether `entity` itself is enabled; `false` if it is not alive.
    #[must_use]
    pub fn is_enabled(&self, entity: Entity) -> bool {
        self.record(entity).is_some_and(|record| record.enabled)
    }

    /// Whether `entity` takes part in the world: it and all its ancestors are enabled (the same as
    /// [`Scene::is_active`](object_system::Scene::is_active)); `false` if it is not alive.
    #[must_use]
    pub fn is_active(&self, entity: Entity) -> bool {
        self.is_enabled(entity)
            && self
                .ancestors(entity)
                .all(|ancestor| self.is_enabled(ancestor))
    }
}

/// The iterator of [`HierarchyView::ancestors`].
pub struct Ancestors<'w> {
    view: HierarchyView<'w>,
    next: Option<Entity>,
}

impl Iterator for Ancestors<'_> {
    type Item = Entity;

    fn next(&mut self) -> Option<Entity> {
        let current = self.next?;
        self.next = self.view.parent(current);
        Some(current)
    }
}

/// The iterator of [`HierarchyView::descendants`].
pub struct Descendants<'w> {
    view: HierarchyView<'w>,
    stack: Vec<Entity>,
}

impl Iterator for Descendants<'_> {
    type Item = Entity;

    fn next(&mut self) -> Option<Entity> {
        let current = self.stack.pop()?;
        self.stack
            .extend(self.view.children(current).iter().rev().copied());
        Some(current)
    }
}

/// A system parameter: the [`HierarchyView`] of the world. It derefs to the view.
pub struct Hierarchy<'w>(pub(crate) HierarchyView<'w>);

impl<'w> std::ops::Deref for Hierarchy<'w> {
    type Target = HierarchyView<'w>;

    fn deref(&self) -> &HierarchyView<'w> {
        &self.0
    }
}

impl World {
    /// A read-only view of the hierarchy, for walking parents and children without going through the
    /// [`Scene`](object_system::Scene) trait.
    #[must_use]
    pub fn hierarchy(&self) -> HierarchyView<'_> {
        HierarchyView::new(&self.slots, &self.roots)
    }
}
