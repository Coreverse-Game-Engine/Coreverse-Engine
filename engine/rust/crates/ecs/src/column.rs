//! Type-erased storage of one component type: a column of an archetype.
//!
//! A column is a `Vec<T>` behind an object-safe trait, so an archetype can hold columns of different types
//! without knowing them, and an entity can move from one archetype to another by moving one value per column.
//! Everything is safe code: the typed work happens inside the monomorphised implementation, found again with
//! `Any` downcasts, and the only price is one dynamic call per column per move.
//!
//! Next to the values a column keeps two ticks per row (E8): when the value was **added** to its entity and when it
//! was last **changed** (an add counts as a change). They are plain `u64`s in two parallel `Vec`s, move with the
//! value when an entity changes archetype, and are what the `Added` and `Changed` filters compare.

use std::any::Any;

use object_system::Component;
use reflection::Reflect;

pub(crate) trait Column: Send + Sync {
    /// The number of values.
    fn len(&self) -> usize;
    /// The value in `row`, for reading through reflection.
    fn reflect(&self, row: usize) -> &dyn Reflect;
    /// The value in `row`, for changing through reflection.
    fn reflect_mut(&mut self, row: usize) -> &mut dyn Reflect;
    /// Appends a value, added and changed at `tick`. It must be a value of the column's type (the registry builds
    /// it that way).
    fn push(&mut self, value: Box<dyn Reflect>, tick: u64);
    /// The tick at which each value was added.
    fn added_ticks(&self) -> &[u64];
    /// The tick at which each value was last changed.
    fn changed_ticks(&self) -> &[u64];
    /// Records that the value in `row` changed at `tick`.
    fn set_changed(&mut self, row: usize, tick: u64);
    /// Removes the value in `row` (the last one takes its place) and drops it.
    fn swap_remove_drop(&mut self, row: usize);
    /// Removes the value in `row` (the last one takes its place) and appends it to `dest`, a column of the same
    /// type.
    fn swap_remove_into(&mut self, row: usize, dest: &mut dyn Column);
    /// An empty column of the same type.
    fn new_empty(&self) -> Box<dyn Column>;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// The values, the tick each was added at, the tick each was last changed at.
pub(crate) struct TypedColumn<T>(pub(crate) Vec<T>, pub(crate) Vec<u64>, pub(crate) Vec<u64>);

impl<T: Component> TypedColumn<T> {
    pub(crate) fn boxed() -> Box<dyn Column> {
        Box::new(Self(Vec::new(), Vec::new(), Vec::new()))
    }
}

impl<T: Component> Column for TypedColumn<T> {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn reflect(&self, row: usize) -> &dyn Reflect {
        &self.0[row]
    }

    fn reflect_mut(&mut self, row: usize) -> &mut dyn Reflect {
        &mut self.0[row]
    }

    fn push(&mut self, value: Box<dyn Reflect>, tick: u64) {
        let value = value
            .take::<T>()
            .unwrap_or_else(|_| unreachable!("the registry builds values of the column's type"));
        self.0.push(value);
        self.1.push(tick);
        self.2.push(tick);
    }

    fn added_ticks(&self) -> &[u64] {
        &self.1
    }

    fn changed_ticks(&self) -> &[u64] {
        &self.2
    }

    fn set_changed(&mut self, row: usize, tick: u64) {
        self.2[row] = tick;
    }

    fn swap_remove_drop(&mut self, row: usize) {
        drop(self.0.swap_remove(row));
        self.1.swap_remove(row);
        self.2.swap_remove(row);
    }

    fn swap_remove_into(&mut self, row: usize, dest: &mut dyn Column) {
        let value = self.0.swap_remove(row);
        let added = self.1.swap_remove(row);
        let changed = self.2.swap_remove(row);
        let dest = dest
            .as_any_mut()
            .downcast_mut::<Self>()
            .expect("columns of one component type have one type");
        dest.0.push(value);
        dest.1.push(added);
        dest.2.push(changed);
    }

    fn new_empty(&self) -> Box<dyn Column> {
        Self::boxed()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reflection::Reflect;

    #[derive(Clone, Debug, PartialEq, Reflect)]
    #[reflect(name = "ecs_tests::column::Number")]
    struct Number(u32);

    fn filled(values: &[u32]) -> Box<dyn Column> {
        let mut column = TypedColumn::<Number>::boxed();
        for &value in values {
            column.push(Box::new(Number(value)), 1);
        }
        column
    }

    fn contents(column: &dyn Column) -> Vec<u32> {
        (0..column.len())
            .map(|row| column.reflect(row).downcast_ref::<Number>().unwrap().0)
            .collect()
    }

    #[test]
    fn swap_remove_moves_the_last_value_into_the_hole() {
        let mut column = filled(&[10, 11, 12, 13]);
        column.swap_remove_drop(1);
        assert_eq!(contents(&*column), [10, 13, 12]);
        column.swap_remove_drop(2);
        assert_eq!(contents(&*column), [10, 13]);
    }

    #[test]
    fn a_value_moves_between_columns_of_one_type() {
        let mut source = filled(&[1, 2, 3]);
        let mut dest = source.new_empty();
        source.swap_remove_into(0, &mut *dest);
        assert_eq!(contents(&*source), [3, 2]);
        assert_eq!(contents(&*dest), [1]);
    }

    #[test]
    fn ticks_follow_their_values() {
        let mut source = TypedColumn::<Number>::boxed();
        for (value, tick) in [(1, 10), (2, 20), (3, 30)] {
            source.push(Box::new(Number(value)), tick);
        }
        source.set_changed(0, 99);
        assert_eq!(source.added_ticks(), [10, 20, 30]);
        assert_eq!(source.changed_ticks(), [99, 20, 30]);
        // The last row takes the place of a removed one, with its own ticks.
        let mut dest = source.new_empty();
        source.swap_remove_into(0, &mut *dest);
        assert_eq!(source.added_ticks(), [30, 20]);
        assert_eq!(source.changed_ticks(), [30, 20]);
        assert_eq!(
            (dest.added_ticks(), dest.changed_ticks()),
            (&[10][..], &[99][..])
        );
        source.swap_remove_drop(0);
        assert_eq!(source.added_ticks(), [20]);
        assert_eq!(source.changed_ticks(), [20]);
    }

    #[test]
    fn reflection_reads_and_writes_in_place() {
        let mut column = filled(&[5]);
        column.reflect_mut(0).downcast_mut::<Number>().unwrap().0 = 6;
        assert_eq!(contents(&*column), [6]);
    }
}
