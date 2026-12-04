# Serialization

`engine/rust/crates/serialization` writes reflected values to data and reads them back. It is being built in
milestones **S1 to S8**; this page describes what exists (**S1**, the data model, the errors and the limits) and
what is planned. It builds on [`reflection`](reflection.md): reflection describes types and gives access to
values, this crate owns every format. The crate uses `std`, `ccore` (both error types convert into `CoreError`)
and `reflection`, and contains no `unsafe` code. `log-core` is an optional dependency (feature `logging`,
reserved for S7).

> **Verification status.** S1 was written in a sandbox without a Rust toolchain and has not been compiled,
> linted or run yet. Run `cargo fmt --all`, `cargo clippy --workspace --all-features --all-targets -- -D
> warnings`, `cargo test -p serialization`, `cargo test -p serialization --all-features` and `cargo doc -p serialization
> --no-deps --all-features` before merging. Its `Cargo.lock` change (`ccore`, `log-core`, `reflection` for
> `serialization`) was made by hand.

## The pipeline

```text
&dyn Reflect --(S2)--> Value --(S4 JSON, S5 binary)--> bytes
Box<dyn Reflect> <--(S3)-- Value <--(S4, S5)-- bytes
```

`Value` is the hub. The formats know nothing about reflection and reflection knows nothing about the formats;
migrations (S6) change old data in the `Value` form before it is bound to a type; tests compare `Value`s.

## What is there (S1)

| Item | Purpose |
|:-----|:--------|
| `Value` | The format-neutral tree: `Null`, `Bool`, `Int`/`UInt` (64 bit), `Int128`/`UInt128`, `F32`/`F64` (apart, so a value prints the way it was written), `String`, `Bytes`, `Seq`, `Map` (pairs in order, any key), `Struct` (named fields in order), `Enum`. `kind()`, typed readers (`as_i64`, `as_u64`, `as_i128`, `as_u128`, `as_f64`, `as_str`, ...), `get(name)`, `depth()`, `node_count()`, `From` conversions. |
| `EnumValue`, `EnumData` | One variant: its name and `Unit`, `Tuple(items)` or `Struct(fields)`. |
| `ValueKind` | The kind of a `Value` without its content; used in error messages. |
| `SerializeError`, `DeserializeError` | `#[non_exhaustive]` error enums that wrap `ReflectError` and `LimitError`, can say where the problem is (`at(path)`, `path()`, `without_path()`) and convert into `CoreError`. `SerializeResult<T>`, `DeserializeResult<T>`. |
| `Limits`, `LimitError`, `LimitKind` | Maximum depth, collection length, string/blob length and total number of values. `Limits::DEFAULT` (128 levels, 16 Mi items, 1 GiB, 64 Mi values), `UNLIMITED`, builders, single checks and `check_value(&Value)`. |

How the kinds of reflection map onto `Value` (used from S2 on): integers to `Int`/`UInt`/`Int128`/`UInt128`,
floats to `F32`/`F64`, `bool` to `Bool`, `()` and `None` to `Null`, `String` and `char` to `String`, `Vec<u8>` and
`[u8; N]` to `Bytes`, lists, arrays, sets, tuples and tuple structs to `Seq`, maps to `Map`, structs to `Struct`,
enums to `Enum`.

Nothing is written or read yet: S1 is the vocabulary the other milestones speak.

## Decisions

| | Decision |
|:--|:--|
| D1 | `Value` is the hub (see above). The price is a second copy of the data in memory; S8 measures it and decides whether the binary format also gets a direct, streaming writer. |
| D2 | **Open:** the JSON format (S4) is planned with its own writer and a strict parser (no dependency, exact control over 64-bit integers, key order and `NaN`; the parser is security-sensitive code), with `serde_json` only as a dev-dependency to cross-check. The alternative is `serde_json` as the tokenizer. Decided before S4. |
| D3 | Enums: a unit variant is a plain string in text, other variants are `{"Variant": data}`. `Option<T>` is `null` or the value; `Option<Option<T>>` falls back to the tagged form. |
| D4 | `Box<T>` and `Arc<T>` are transparent: the inner value is written. |
| D5 | No shared references or cycles in v1: a shared `Arc` is written once per use. Assets are referred to by `UuidId`. |
| D6 | Unknown fields are ignored but reported (`LoadReport`); a strict option makes them an error. |
| D7 | `transient` fields are not written; reading needs `has_default()` or a registered `ReflectDefault` for them, else it is an error. `readonly` and `range` are information; an optional clamp applies `range` on load. |
| D8 | Output is deterministic: map and set entries are sorted by their written key. |
| D9 | Runtime ids (`GenerationId`, `Handle`) are not persistable (`NotPersistable`); `UuidId` is. |
| D10 | The reader takes names from the `TypeInfo`, never from the data (dynamic names are interned for the life of the program). |

## Planned

| Milestone | Content |
|:----------|:--------|
| S1 | **Done.** Skeleton, `Value`, errors, `Limits`. |
| S2 | Writing: `Reflect` to `Value` through the visitor; `ReflectCodec` type data and the codecs of the standard opaque types; the type-tagged envelope; `Bytes` for `Vec<u8>`. |
| S3 | Reading: `Value` to `Reflect` guided by `TypeInfo`; aliases, defaults, `LoadReport`, limit checks before allocation. |
| S4 | JSON text format: writer, strict parser, envelope with `format` and `version`. |
| S5 | Binary format: magic and version, LEB128 integers, string table, checksum. |
| S6 | Versioning and migrations on `Value`. |
| S7 | VFS save/load and `CV-SERIAL-*` diagnostics. |
| S8 | Hardening, benchmarks, Miri commands, closing documentation. |

Not planned for now: an `ffi_serialization_*` surface (the C++ side reads the JSON), shared-reference graphs,
streaming/mmap reading, and the scene, prefab and project formats (they belong to `ecs`, `asset` and
`project-system` and use this crate).
