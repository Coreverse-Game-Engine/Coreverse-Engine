//! Type-erased storage of one component type: a column of an archetype.
//!
//! A column is a `Vec<T>` behind an object-safe trait, so an archetype can hold columns of different types
//! without knowing them, and an entity can move from one archetype to another by moving one value per column.
//! Everything is safe code: the typed work happens inside the monomorphised implementation, found again with
//! `Any` downcasts, and the only price is one dynamic call per column per move.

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
    /// Appends a value. It must be a value of the column's type (the registry builds it that way).
    fn push(&mut self, value: Box<dyn Reflect>);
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

pub(crate) struct TypedColumn<T>(pub(crate) Vec<T>);

impl<T: Component> TypedColumn<T> {
    pub(crate) fn boxed() -> Box<dyn Column> {
        Box::new(Self(Vec::new()))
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

    fn push(&mut self, value: Box<dyn Reflect>) {
        let value = value
            .take::<T>()
            .unwrap_or_else(|_| unreachable!("the registry builds values of the column's type"));
        self.0.push(value);
    }

    fn swap_remove_drop(&mut self, row: usize) {
        drop(self.0.swap_remove(row));
    }

    fn swap_remove_into(&mut self, row: usize, dest: &mut dyn Column) {
        let value = self.0.swap_remove(row);
        dest.as_any_mut()
            .downcast_mut::<Self>()
            .expect("columns of one component type have one type")
            .0
            .push(value);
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
            column.push(Box::new(Number(value)));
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
    fn reflection_reads_and_writes_in_place() {
        let mut column = filled(&[5]);
        column.reflect_mut(0).downcast_mut::<Number>().unwrap().0 = 6;
        assert_eq!(contents(&*column), [6]);
    }
}
