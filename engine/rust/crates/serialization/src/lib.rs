//! `serialization` — writing reflected values to data and reading them back, for the Coreverse Engine.
//!
//! The crate is built in milestones (see `docs/src/serialization.md`). This is **S1**: the format-neutral
//! data model, the error types and the limits. Nothing is written or read yet; S2 (reflected value to
//! [`Value`]) and S3 ([`Value`] to reflected value) come next, then the JSON (S4) and binary (S5) formats.
//!
//! # What is here today
//!
//! * [`Value`]: a tree that holds any data the engine saves, independent of every file format: `null`,
//!   booleans, integers (`i64`, `u64`, `i128`, `u128`), floats (`f32` and `f64` apart, so a value prints the
//!   way it was written), strings, bytes, sequences, maps with any key, structs (named fields in order) and
//!   enums ([`EnumValue`] with [`EnumData`]). Typed readers (`as_i64`, `as_str`, `get`, ...), [`Value::kind`],
//!   [`Value::depth`] and [`Value::node_count`] work on it.
//! * [`SerializeError`] and [`DeserializeError`]: why writing or reading failed. Both are
//!   `#[non_exhaustive]`, wrap a [`reflection::ReflectError`], can say where in the data the problem is
//!   ([`SerializeError::at`]) and convert into `ccore::CoreError`.
//! * [`Limits`]: how deep, how long and how big data may be. Readers check them *before* they allocate,
//!   so hostile files cannot make the engine run out of memory or stack.
//!
//! # Example
//!
//! ```
//! use serialization::{Limits, Value};
//!
//! let player = Value::Struct(vec![
//!     ("name".to_string(), Value::from("Ada")),
//!     ("level".to_string(), Value::from(7_u32)),
//! ]);
//! assert_eq!(player.get("level").and_then(Value::as_u64), Some(7));
//! assert!(Limits::DEFAULT.check_value(&player).is_ok());
//! ```
//!
//! # Features
//!
//! * `math`: turns on `reflection/math`, so the `math` types can be registered and serialized.
//! * `logging`: reserved for the `CV-SERIAL-*` diagnostics of S7; in S1 it only turns on `log-core` and
//!   `reflection/logging`.
//!
//! The crate contains no `unsafe` code. Dropping a [`Value`] is recursive, so a very deeply nested one is
//! only safe to build when its depth was limited with [`Limits`] first; readers do that.

mod error;
mod limits;
mod value;

pub use error::{
    DeserializeError, DeserializeResult, LimitError, LimitKind, SerializeError, SerializeResult,
};
pub use limits::Limits;
pub use value::{EnumData, EnumValue, Value, ValueKind};
