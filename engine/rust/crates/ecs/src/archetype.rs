//! Archetypes: the entities that have exactly the same set of components, stored column by column.

use std::collections::HashMap;

use crate::column::Column;
use crate::component::ComponentId;
use crate::entity::Entity;

/// The position of an archetype in the world's list. The archetype without components is always 0.
pub(crate) type ArchetypeId = usize;

/// The archetype of an entity that has no components.
pub(crate) const EMPTY: ArchetypeId = 0;

pub(crate) struct Archetype {
    /// The component types, sorted, without repeats. `columns[i]` stores `components[i]`.
    pub(crate) components: Vec<ComponentId>,
    pub(crate) columns: Vec<Box<dyn Column>>,
    /// The entity in each row, the same length as every column.
    pub(crate) entities: Vec<Entity>,
}

impl Archetype {
    /// The index of the column of `component`, if the archetype has it.
    pub(crate) fn column_index(&self, component: ComponentId) -> Option<usize> {
        self.components.binary_search(&component).ok()
    }

    /// Removes `row` (the last row takes its place) and drops its components. Returns the entity that moved
    /// into `row`, if any.
    pub(crate) fn remove_row(&mut self, row: usize) -> Option<Entity> {
        for column in &mut self.columns {
            column.swap_remove_drop(row);
        }
        self.entities.swap_remove(row);
        self.entities.get(row).copied()
    }
}

pub(crate) struct Archetypes {
    list: Vec<Archetype>,
    by_components: HashMap<Vec<ComponentId>, ArchetypeId>,
}

impl Archetypes {
    pub(crate) fn new() -> Self {
        let mut by_components = HashMap::new();
        by_components.insert(Vec::new(), EMPTY);
        Self {
            list: vec![Archetype {
                components: Vec::new(),
                columns: Vec::new(),
                entities: Vec::new(),
            }],
            by_components,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.list.len()
    }

    pub(crate) fn as_slice(&self) -> &[Archetype] {
        &self.list
    }

    pub(crate) fn as_mut_slice(&mut self) -> &mut [Archetype] {
        &mut self.list
    }

    pub(crate) fn get(&self, id: ArchetypeId) -> &Archetype {
        &self.list[id]
    }

    pub(crate) fn get_mut(&mut self, id: ArchetypeId) -> &mut Archetype {
        &mut self.list[id]
    }

    /// The archetype with the components of `from` and `component` too, made if it does not exist.
    /// `new_column` makes the empty column for `component`.
    pub(crate) fn with(
        &mut self,
        from: ArchetypeId,
        component: ComponentId,
        new_column: impl FnOnce() -> Box<dyn Column>,
    ) -> ArchetypeId {
        let source = &self.list[from];
        let mut components = source.components.clone();
        let position = components.binary_search(&component).unwrap_err();
        components.insert(position, component);
        if let Some(&id) = self.by_components.get(&components) {
            return id;
        }
        let mut columns: Vec<Box<dyn Column>> =
            source.columns.iter().map(|c| c.new_empty()).collect();
        columns.insert(position, new_column());
        self.add(components, columns)
    }

    /// The archetype with exactly the components `components` (sorted, without repeats), made if it does not exist,
    /// without making the archetypes in between. `new_column` makes the empty column of a component.
    pub(crate) fn for_components(
        &mut self,
        components: &[ComponentId],
        mut new_column: impl FnMut(ComponentId) -> Box<dyn Column>,
    ) -> ArchetypeId {
        if let Some(&id) = self.by_components.get(components) {
            return id;
        }
        let columns = components.iter().map(|&id| new_column(id)).collect();
        self.add(components.to_vec(), columns)
    }

    /// The archetype with the components of `from` without `component`, made if it does not exist.
    pub(crate) fn without(&mut self, from: ArchetypeId, component: ComponentId) -> ArchetypeId {
        let source = &self.list[from];
        let position = source
            .column_index(component)
            .expect("the source archetype has the component");
        let mut components = source.components.clone();
        components.remove(position);
        if let Some(&id) = self.by_components.get(&components) {
            return id;
        }
        let mut columns: Vec<Box<dyn Column>> =
            source.columns.iter().map(|c| c.new_empty()).collect();
        columns.remove(position);
        self.add(components, columns)
    }

    fn add(&mut self, components: Vec<ComponentId>, columns: Vec<Box<dyn Column>>) -> ArchetypeId {
        let id = self.list.len();
        self.by_components.insert(components.clone(), id);
        self.list.push(Archetype {
            components,
            columns,
            entities: Vec::new(),
        });
        id
    }

    /// Moves `entity` from `row` of archetype `from` to the end of archetype `to`, carrying the components
    /// both have and dropping those only `from` has. Returns the new row, and the entity that moved into
    /// `row` of `from` to fill the hole, if any.
    ///
    /// The columns of `to` that `from` does not have are left one value short: the caller pushes it.
    pub(crate) fn move_entity(
        &mut self,
        entity: Entity,
        from: ArchetypeId,
        row: usize,
        to: ArchetypeId,
    ) -> (usize, Option<Entity>) {
        assert_ne!(from, to, "an entity moves between two archetypes");
        let (source, dest) = if from < to {
            let (head, tail) = self.list.split_at_mut(to);
            (&mut head[from], &mut tail[0])
        } else {
            let (head, tail) = self.list.split_at_mut(from);
            (&mut tail[0], &mut head[to])
        };
        for (index, component) in source.components.iter().enumerate() {
            match dest.column_index(*component) {
                Some(target) => {
                    source.columns[index].swap_remove_into(row, &mut *dest.columns[target])
                }
                None => source.columns[index].swap_remove_drop(row),
            }
        }
        source.entities.swap_remove(row);
        let moved = source.entities.get(row).copied();
        dest.entities.push(entity);
        (dest.entities.len() - 1, moved)
    }
}
