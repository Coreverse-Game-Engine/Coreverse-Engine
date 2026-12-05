//! `serialization` — writing reflected values to data and reading them back, for the Coreverse Engine.
//!
//! The crate is built in milestones (see `docs/src/serialization.md`). This is **S2**: the format-neutral
//! data model, the error types and the limits (S1), and writing a reflected value as a [`Value`] (S2).
//! Reading ([`Value`] to reflected value, S3) comes next, then the JSON (S4) and binary (S5) formats.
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
//! * [`to_value`] and [`to_value_with`] ([`WriteOptions`]): write any reflected value as a [`Value`]. Structs,
//!   enums, tuples, lists, maps and sets are walked through their reflection; `transient` fields are left
//!   out; maps and sets come out in a fixed order; `Vec<u8>` becomes bytes; `Option<T>` becomes `null` or
//!   the value. Errors say where the problem is (`player.items[2]`).
//! * [`ReflectEncode`]: type data that teaches the writer how to write an opaque type of your own. The
//!   standard opaque types (numbers, strings, paths, ids, byte sizes, ...) are built in.
//! * [`to_tagged_value`] and the [`envelope`] module: a value wrapped together with the path of its type
//!   (`$type`, `$value`), for places that hold values of different types.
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
//! Writing a reflected type:
//!
//! ```
//! use reflection::{Reflect, TypeRegistry};
//! use serialization::{Value, to_value};
//!
//! #[derive(Reflect)]
//! struct Player {
//!     name: String,
//!     level: u32,
//! }
//!
//! let mut registry = TypeRegistry::new();
//! registry.register::<Player>().unwrap();
//!
//! let player = Player { name: "Ada".to_string(), level: 7 };
//! let value = to_value(&registry, &player).unwrap();
//! assert_eq!(value.get("name"), Some(&Value::from("Ada")));
//! assert_eq!(value.get("level"), Some(&Value::UInt(7)));
//! ```
//!
//! # Features
//!
//! * `math`: turns on `reflection/math` and the `math` crate, so the `math` types can be registered and
//!   written (`F16` is written as an `F32`).
//! * `logging`: reserved for the `CV-SERIAL-*` diagnostics of S7; in S1 it only turns on `log-core` and
//!   `reflection/logging`.
//!
//! The crate contains no `unsafe` code. Dropping a [`Value`] is recursive, so a very deeply nested one is
//! only safe to build when its depth was limited with [`Limits`] first; readers do that.

mod encode;
pub mod envelope;
mod error;
mod limits;
mod value;
mod write;

pub use encode::ReflectEncode;
pub use error::{
    DeserializeError, DeserializeResult, LimitError, LimitKind, SerializeError, SerializeResult,
};
pub use limits::Limits;
pub use value::{EnumData, EnumValue, Value, ValueKind};
pub use write::{WriteOptions, to_tagged_value, to_tagged_value_with, to_value, to_value_with};
