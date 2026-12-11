//! `serialization` — writing reflected values to data and reading them back, for the Coreverse Engine.
//!
//! The crate is built in milestones (see `docs/src/serialization.md`). This is **S8**, the last one: the
//! format-neutral data model, the error types and the limits (S1), writing a reflected value as a [`Value`]
//! (S2), reading a reflected value from a [`Value`] (S3), the JSON text format (S4), the binary format (S5),
//! versions and migrations (S6), files of the virtual file system with diagnostics (S7) and hardening with
//! benchmarks (S8).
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
//! * [`from_value`] and [`from_value_with`] ([`ReadOptions`], [`LoadReport`]): read a value of a known type
//!   from a [`Value`]; [`from_value_dyn`] and [`from_tagged_value`] find the type by name. Fields are found by
//!   name or alias, missing fields are filled from their defaults, unknown fields are reported (or an error
//!   in strict mode), numbers are range-checked, and the limits are checked before anything is built.
//! * [`ReflectDecode`]: the reading counterpart of [`ReflectEncode`].
//! * The [`json`] module: the JSON text format. A strict reader (RFC 8259, with line and column in the errors and
//!   the [`Limits`] checked while reading) and a deterministic writer (pretty or compact) between text and
//!   [`Value`], and [`json::write_document`] / [`json::read_document`] for whole files with a `format` and a
//!   `version` header.
//! * The [`binary`] module: the compact binary format. A header with magic and version, a table of the names
//!   of fields and variants, LEB128 integers, exact floats and a CRC-32 checksum; a reader that refuses damaged
//!   or lying data before it allocates, and [`binary::write_document`] / [`binary::read_document`] for whole
//!   files.
//! * The [`migrate`] module: data written by an older version of a type. [`migrate::Migrations`] holds the
//!   functions that bring old data up to date, [`migrate::to_versioned_value`] saves the version of the type with
//!   the data and [`migrate::from_versioned_value_as`] reads it back, migrating what is old and refusing what is
//!   newer than the program; helpers ([`migrate::rename_field`], [`migrate::walk_mut`], ...) make the migrations
//!   short, and [`migrate::write_json_document`] and [`migrate::write_binary_document`] put it all into files.
//! * With the `vfs` feature, the `store` module: `store::Store` saves a reflected value as a JSON or binary
//!   file of the virtual file system (crash-safe on the operating system's file system) and loads it back, finding
//!   the format of the file by itself, plain, tagged with its type or versioned with migrations.
//! * [`to_tagged_value`] and the [`envelope`] module: a value wrapped together with the path of its type
//!   (`$type`, `$value`), for places that hold values of different types.
//! * Hardening (S8, in `tests/` and `benches/`, not in the API): fuzz-style tests that damage JSON, binary files
//!   (with a checksum that is made right again) and `Value`s and require that every reader refuses instead of
//!   panicking, files crafted to lie about their size or nesting, a test with one registry shared by many
//!   threads (the same bytes whatever thread produced them), a test that measures the memory cost of the
//!   [`Value`] hub and checks that nothing leaks (`memory_cost`), and criterion benchmarks
//!   (`cargo bench -p serialization`).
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
//! Reading it back:
//!
//! ```
//! use reflection::{Reflect, TypeRegistry};
//! use serialization::{Value, from_value};
//!
//! #[derive(Reflect, PartialEq, Debug)]
//! struct Player {
//!     name: String,
//!     level: u32,
//! }
//!
//! let registry = TypeRegistry::new();
//! let value = Value::Struct(vec![
//!     ("name".to_string(), Value::from("Ada")),
//!     ("level".to_string(), Value::from(7_u32)),
//! ]);
//! let player: Player = from_value(&registry, &value).unwrap();
//! assert_eq!(player, Player { name: "Ada".to_string(), level: 7 });
//! ```
//!
//! To and from a JSON file:
//!
//! ```
//! use reflection::{Reflect, TypeRegistry};
//! use serialization::json::{self, JsonOptions};
//!
//! #[derive(Reflect, PartialEq, Debug)]
//! struct Player {
//!     name: String,
//!     level: u32,
//! }
//!
//! let registry = TypeRegistry::new();
//! let player = Player { name: "Ada".to_string(), level: 7 };
//!
//! let text = json::write_document(&registry, &player, &JsonOptions::default()).unwrap();
//! assert!(text.contains("\"format\": \"coreverse-data\""));
//!
//! let loaded = json::read_document::<Player>(&registry, &text, &JsonOptions::default()).unwrap();
//! assert_eq!(loaded.value, player);
//! assert!(loaded.report.is_clean());
//! ```
//!
//! Or to the binary format:
//!
//! ```
//! use reflection::{Reflect, TypeRegistry};
//! use serialization::binary::{self, BinaryOptions};
//!
//! #[derive(Reflect, PartialEq, Debug)]
//! struct Player {
//!     name: String,
//!     level: u32,
//! }
//!
//! let registry = TypeRegistry::new();
//! let player = Player { name: "Ada".to_string(), level: 7 };
//!
//! let bytes = binary::write_document(&registry, &player, &BinaryOptions::default()).unwrap();
//! assert_eq!(&bytes[..4], b"CVBF");
//!
//! let loaded = binary::read_document::<Player>(&registry, &bytes, &BinaryOptions::default()).unwrap();
//! assert_eq!(loaded.value, player);
//! ```
//!
//! # Features
//!
//! * `math`: turns on `reflection/math` and the `math` crate, so the `math` types can be registered and
//!   written (`F16` is written as an `F32`).
//! * `logging`: the `CV-SERIAL-*` diagnostics of the logging core: `to_diagnostic` of [`SerializeError`],
//!   [`DeserializeError`], [`LoadWarning`] and [`migrate::MigrationSetupError`], and
//!   `LoadReport::to_diagnostics` (also turns on `reflection/logging`).
//! * `vfs`: the `store` module, saving and loading through the virtual file system.
//!
//! The crate contains no `unsafe` code. Dropping a [`Value`] is recursive, so a very deeply nested one is
//! only safe to build when its depth was limited with [`Limits`] first; readers do that.

mod base64;
pub mod binary;
mod crc32;
mod decode;
#[cfg(feature = "logging")]
mod diagnostics;
mod encode;
pub mod envelope;
mod error;
pub mod json;
mod limits;
pub mod migrate;
mod read;
#[cfg(feature = "vfs")]
pub mod store;
mod value;
mod write;

pub use decode::ReflectDecode;
pub use encode::ReflectEncode;
pub use error::{
    DeserializeError, DeserializeResult, LimitError, LimitKind, SerializeError, SerializeResult,
};
pub use limits::Limits;
pub use read::{
    LoadReport, LoadWarning, Loaded, ReadOptions, from_tagged_value, from_tagged_value_with,
    from_value, from_value_dyn, from_value_dyn_with, from_value_with,
};
pub use value::{EnumData, EnumValue, Value, ValueKind};
pub use write::{WriteOptions, to_tagged_value, to_tagged_value_with, to_value, to_value_with};
