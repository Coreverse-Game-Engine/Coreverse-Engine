//! Limits for the data that is written or read.

use crate::error::{LimitError, LimitKind};
use crate::value::Value;

/// How deep, how long and how big data may be.
///
/// Readers (S3 and the formats of S4/S5) check a limit *before* they allocate for what it limits, so a
/// hostile or damaged file cannot make the engine run out of memory (a collection that claims a billion
/// items) or of stack (a nesting of a million levels). [`Limits::DEFAULT`] is generous for real game data;
/// [`Limits::UNLIMITED`] is for trusted data in tests and tools.
///
/// "Depth" counts the value itself: a scalar has depth 1, a sequence of scalars depth 2 (see
/// [`Value::depth`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The deepest nesting allowed.
    pub max_depth: usize,
    /// The most items one collection (sequence, map, struct or variant fields) may hold.
    pub max_collection_len: usize,
    /// The most bytes one string or one byte blob may hold.
    pub max_blob_len: usize,
    /// The most values a whole tree may hold (see [`Value::node_count`]).
    pub max_total_nodes: usize,
}

impl Limits {
    /// The default limits: 128 levels, 16 Mi items per collection, 1 GiB per string or blob, 64 Mi values
    /// in all.
    pub const DEFAULT: Limits = Limits {
        max_depth: 128,
        max_collection_len: 1 << 24,
        max_blob_len: 1 << 30,
        max_total_nodes: 1 << 26,
    };

    /// No limit at all. Never use it for data from outside the program.
    pub const UNLIMITED: Limits = Limits {
        max_depth: usize::MAX,
        max_collection_len: usize::MAX,
        max_blob_len: usize::MAX,
        max_total_nodes: usize::MAX,
    };

    /// The same limits with another [`max_depth`](Limits::max_depth).
    #[must_use]
    pub const fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    /// The same limits with another [`max_collection_len`](Limits::max_collection_len).
    #[must_use]
    pub const fn with_max_collection_len(mut self, max_collection_len: usize) -> Self {
        self.max_collection_len = max_collection_len;
        self
    }

    /// The same limits with another [`max_blob_len`](Limits::max_blob_len).
    #[must_use]
    pub const fn with_max_blob_len(mut self, max_blob_len: usize) -> Self {
        self.max_blob_len = max_blob_len;
        self
    }

    /// The same limits with another [`max_total_nodes`](Limits::max_total_nodes).
    #[must_use]
    pub const fn with_max_total_nodes(mut self, max_total_nodes: usize) -> Self {
        self.max_total_nodes = max_total_nodes;
        self
    }

    /// Checks a nesting depth (the root has depth 1).
    pub fn check_depth(&self, depth: usize) -> Result<(), LimitError> {
        if depth > self.max_depth {
            Err(LimitError::new(LimitKind::Depth, self.max_depth, depth))
        } else {
            Ok(())
        }
    }

    /// Checks the number of items one collection claims to hold.
    pub fn check_collection_len(&self, len: usize) -> Result<(), LimitError> {
        if len > self.max_collection_len {
            Err(LimitError::new(
                LimitKind::CollectionLen,
                self.max_collection_len,
                len,
            ))
        } else {
            Ok(())
        }
    }

    /// Checks the length in bytes of one string or byte blob.
    pub fn check_blob_len(&self, len: usize) -> Result<(), LimitError> {
        if len > self.max_blob_len {
            Err(LimitError::new(LimitKind::BlobLen, self.max_blob_len, len))
        } else {
            Ok(())
        }
    }

    /// Checks the number of values of a whole tree.
    pub fn check_total_nodes(&self, nodes: usize) -> Result<(), LimitError> {
        if nodes > self.max_total_nodes {
            Err(LimitError::new(
                LimitKind::TotalNodes,
                self.max_total_nodes,
                nodes,
            ))
        } else {
            Ok(())
        }
    }

    /// Checks a whole tree against every limit. The walk is iterative, so it is safe on any value that
    /// exists, and it stops at the first violation. Use it on values that were built without the checks
    /// of a reader.
    pub fn check_value(&self, value: &Value) -> Result<(), LimitError> {
        let mut stack = vec![(value, 1_usize)];
        let mut nodes = 0_usize;
        while let Some((node, depth)) = stack.pop() {
            nodes += 1;
            self.check_total_nodes(nodes)?;
            self.check_depth(depth)?;
            if let Some(len) = node.collection_len() {
                self.check_collection_len(len)?;
            }
            if let Some(len) = node.blob_len() {
                self.check_blob_len(len)?;
            }
            node.extend_children(depth, &mut stack);
        }
        Ok(())
    }
}

impl Default for Limits {
    /// [`Limits::DEFAULT`].
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::EnumValue;

    fn nested(levels: usize) -> Value {
        let mut value = Value::Null;
        for _ in 0..levels {
            value = Value::Seq(vec![value]);
        }
        value
    }

    #[test]
    fn defaults_are_the_documented_ones() {
        let limits = Limits::default();
        assert_eq!(limits, Limits::DEFAULT);
        assert_eq!(limits.max_depth, 128);
        assert_eq!(limits.max_collection_len, 16 * 1024 * 1024);
        assert_eq!(limits.max_blob_len, 1024 * 1024 * 1024);
        assert_eq!(limits.max_total_nodes, 64 * 1024 * 1024);
        assert_eq!(Limits::UNLIMITED.max_depth, usize::MAX);
    }

    #[test]
    fn builders_change_one_limit_each() {
        let limits = Limits::DEFAULT
            .with_max_depth(3)
            .with_max_collection_len(4)
            .with_max_blob_len(5)
            .with_max_total_nodes(6);
        assert_eq!(limits.max_depth, 3);
        assert_eq!(limits.max_collection_len, 4);
        assert_eq!(limits.max_blob_len, 5);
        assert_eq!(limits.max_total_nodes, 6);
    }

    #[test]
    fn single_checks_allow_the_limit_itself() {
        let limits = Limits::DEFAULT
            .with_max_depth(2)
            .with_max_collection_len(2)
            .with_max_blob_len(2)
            .with_max_total_nodes(2);
        assert!(limits.check_depth(2).is_ok());
        assert!(limits.check_collection_len(2).is_ok());
        assert!(limits.check_blob_len(2).is_ok());
        assert!(limits.check_total_nodes(2).is_ok());

        let depth = limits.check_depth(3).unwrap_err();
        assert_eq!(depth.kind, LimitKind::Depth);
        assert_eq!((depth.max, depth.actual), (2, 3));
        assert_eq!(
            limits.check_collection_len(3).unwrap_err().kind,
            LimitKind::CollectionLen
        );
        assert_eq!(
            limits.check_blob_len(3).unwrap_err().kind,
            LimitKind::BlobLen
        );
        assert_eq!(
            limits.check_total_nodes(3).unwrap_err().kind,
            LimitKind::TotalNodes
        );
    }

    #[test]
    fn a_tree_within_the_limits_passes() {
        let value = Value::Struct(vec![
            ("name".to_string(), Value::from("Ada")),
            ("tags".to_string(), Value::from(vec![Value::from(1_u8)])),
        ]);
        assert!(Limits::DEFAULT.check_value(&value).is_ok());
        assert!(Limits::UNLIMITED.check_value(&nested(100)).is_ok());
    }

    #[test]
    fn a_tree_that_is_too_deep_is_refused() {
        let limits = Limits::DEFAULT.with_max_depth(3);
        assert!(limits.check_value(&nested(2)).is_ok());
        let err = limits.check_value(&nested(3)).unwrap_err();
        assert_eq!(err.kind, LimitKind::Depth);
        assert_eq!((err.max, err.actual), (3, 4));
    }

    #[test]
    fn a_collection_that_is_too_long_is_refused() {
        let limits = Limits::DEFAULT.with_max_collection_len(2);
        let seq = Value::from(vec![Value::Null, Value::Null, Value::Null]);
        let err = limits.check_value(&seq).unwrap_err();
        assert_eq!(err.kind, LimitKind::CollectionLen);
        assert_eq!((err.max, err.actual), (2, 3));

        let fields = vec![
            ("a".to_string(), Value::Null),
            ("b".to_string(), Value::Null),
            ("c".to_string(), Value::Null),
        ];
        let record = Value::from(EnumValue::structure("V", fields));
        assert_eq!(
            limits.check_value(&record).unwrap_err().kind,
            LimitKind::CollectionLen
        );
    }

    #[test]
    fn a_blob_that_is_too_long_is_refused() {
        let limits = Limits::DEFAULT.with_max_blob_len(3);
        assert!(limits.check_value(&Value::from("abc")).is_ok());
        let err = limits.check_value(&Value::from("abcd")).unwrap_err();
        assert_eq!(err.kind, LimitKind::BlobLen);
        assert_eq!(
            limits
                .check_value(&Value::Bytes(vec![0; 4]))
                .unwrap_err()
                .kind,
            LimitKind::BlobLen
        );
    }

    #[test]
    fn a_tree_with_too_many_values_is_refused() {
        let limits = Limits::DEFAULT.with_max_total_nodes(5);
        let five = Value::from(vec![Value::Null; 4]);
        assert!(limits.check_value(&five).is_ok());
        let six = Value::from(vec![Value::Null; 5]);
        let err = limits.check_value(&six).unwrap_err();
        assert_eq!(err.kind, LimitKind::TotalNodes);
        assert_eq!((err.max, err.actual), (5, 6));
    }
}
