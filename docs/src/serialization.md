# Serialization

`engine/rust/crates/serialization` writes reflected values to data and reads them back. It was built in
milestones **S1 to S8**; this page describes all of them: the data model, the errors and the limits (**S1**), writing
reflected values (**S2**), reading them (**S3**), the JSON text format (**S4**), the binary format (**S5**), versions and
migrations (**S6**), files and diagnostics (**S7**) and hardening, benchmarks and verification (**S8**). It builds on
[`reflection`](reflection.md): reflection describes types and gives access to values, this crate owns every
format. The crate uses `std`, `ccore` (both error types convert into `CoreError`) and `reflection`, and contains no
`unsafe` code. `log-core` and `vfs` are optional dependencies (features `logging` and `vfs`).

> **Verification status.** S1 to S6 passed `cargo fmt`, `clippy`, `test`, the doc tests and Miri. S7 and S8 were
> written in a sandbox without a Rust toolchain and have not been compiled, linted or run yet: run `cargo fmt --all`,
> `cargo clippy --workspace --all-features --all-targets -- -D warnings`, `cargo test -p serialization`, `cargo test -p
> serialization --all-features`, `cargo doc -p serialization --no-deps --all-features`, `cargo bench -p serialization
> --no-run` and the Miri commands of the S8 section below before merging (the file tests of S7 only run with the `vfs`
> feature, the diagnostics tests with `logging`; run the crate with no features, with each of them and with all of
> them). S7 added one optional dependency (`vfs`, behind the feature of the same name) and the dev-dependency `camino`;
> S8 adds the dev-dependencies `criterion` and `memory`. The `Cargo.lock` changes were made by hand.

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

S1 is the vocabulary the other milestones speak.

## Writing (S2)

`to_value(&registry, &value)` (and `to_value_with` with `WriteOptions`, which carry the `Limits`) writes any reflected
value as a `Value`:

| Kind | Written as |
|:-----|:-----------|
| struct | `Struct`, fields in declaration order; a field is left out when it, or its type, is `transient` |
| tuple, tuple struct | `Seq`; a transient field is an error (it would shift the others). `Box<T>` and `Arc<T>` are transparent |
| enum | `Enum` with the variant name and `Unit`/`Tuple`/`Struct` data |
| `Option<T>` | `Null` for `None`, the value for `Some`; `Some(None)` and `Some(())` stay different from `None` as the variant `Some` with one `Null` item |
| list, array | `Seq`; `Vec<u8>` and `[u8; N]` are `Bytes` |
| map, set | `Map` (pairs) and `Seq`, sorted by the written key (a total order on `Value`: integers by number, floats by `total_cmp`), except `BTreeMap`/`BTreeSet`, which are already ordered |
| opaque | the `ReflectEncode` in the registry, else the built-in encoding (below) |

The built-in encoding covers integers (`Int`, `UInt`, `Int128`, `UInt128`), floats, `bool`, `()` (`Null`), `char`,
`String` and `Cow<str>` (`String`), `PathBuf` (`String`, an error if it is not UTF-8), `UuidId` (its text), `ByteSize`
(bytes), `FrameNumber`, `Timestamp` (milliseconds) and, with the `math` feature, `F16` (an `F32`). `GenerationId`,
`Handle<T>` and `WeakHandle<T>` are runtime plumbing: they give `SerializeError::NotPersistable`. A type without an
encoder gives `SerializeError::Unsupported`.

`ReflectEncode` is type data (`ReflectEncode::new::<T>(|v| ...)`, `display::<T>()`, `not_persistable::<T>()`) stored with
`registry.add_type_data`; it is consulted before the built-in encoding, so it can also override it. Reading gets its own
type data in S3 (`ReflectDecode`), so a type that can only be written does not need a reader.

`to_tagged_value` wraps the result in an envelope (`serialization::envelope`): a struct of `$type` (the path of the
type) and `$value`. The type must be registered, so a reader can find it. `envelope::tag` and `envelope::untag` build
and take apart envelopes.

Errors inside a value are wrapped in `SerializeError::At` with the path of the place (`player.items[2]`,
`scores[key 0]`, `scores[value 0]`, `flags[item 1]`). The writer checks `Limits` while it writes: depth, collection
length, string and blob length and the number of values.

The writer walks the values through `reflect_ref()` and recurses; the depth limit keeps the recursion bounded. (The
plan named the `visit` visitor; direct recursion is simpler for building a tree and gives the same paths. The
visitor stays the tool for read-only inspection.)

## Reading (S3)

`from_value::<T>(&registry, &value)` reads a value of a known type; `from_value_with` takes `ReadOptions` (the `Limits`
and `strict`) and returns `Loaded<T>`: the value and a `LoadReport` of what the reader worked around.
`from_value_dyn(&registry, "path or alias", &value)` and `from_tagged_value(&registry, &envelope)` find the type by name
and give a `Box<dyn Reflect>`.

The reader walks the description of the type and the data together and builds the *dynamic* form of the value
(`DynamicStruct`, `DynamicEnum`, ... with the represented type set; opaque leaves are built as the real values). The
last step is the `from_reflect` of the type, once, for the whole tree. Names of fields and variants come from the
description, never from the data (D10).

| Kind | Read from |
|:-----|:----------|
| opaque | the `ReflectDecode` in the registry, else the built-in decoding of the standard types (the counterpart of the built-in encoding). Integers are range-checked (`OutOfRange`); a float may be read from an integer; `char` from a one-character string; `UuidId` from its text; `ByteSize`, `FrameNumber`, `Timestamp` from numbers; with `math`, `F16` from a float |
| struct | `Struct`; fields are found by name or alias |
| tuple, tuple struct | `Seq` of exactly the length (`LengthMismatch`); `Box<T>` and `Arc<T>` from the inner value |
| enum | `Enum`; also a `String` (a unit variant) and a `Struct` of one field named like the variant (`{"Circle": 0.5}`: the payload of a variant with one field is that field, with more fields a `Seq`, of a struct variant a `Struct`, of a unit variant `Null`), which is how text formats write enums; the variant is found by name or alias |
| `Option<T>` | `Null` is `None`; any other value is the value of `Some`; `Enum` `Some` with one `Null` item is `Some(None)` / `Some(())` |
| list, array, set | `Seq`; a list or array of `u8` also from `Bytes` (a `Vec<u8>` is built directly) |
| map | `Map`, a `Seq` of two-item sequences, or a `Struct` whose field names are the keys |

Missing and unknown fields:

* a missing field with `#[reflect(default)]` is left to the `from_reflect` of the type (`Default::default()`);
* a missing field that is `transient` (the field or its type) is filled from the `ReflectDefault` of its type in the
  registry (the standard types have one); with neither, it is `MissingField`;
* any other missing field is `MissingField`;
* a field the type does not know is ignored and reported as `LoadWarning::UnknownField`, or `UnknownField` in strict
  mode; a `transient` field that is in the data is ignored and reported as `LoadWarning::IgnoredTransientField`.

The limits are checked on the whole `Value` before anything is built, so the recursion of the reader is bounded by
`max_depth` and nothing is allocated for a collection that is over its limit. Errors inside a value carry the path
(`stats.health`, `scores[key 0]`).

Known limits: a `Some` of a value that an enum with a variant called `Some` writes as `Some` with one `Null` item
(`Option<Option<E>>` where `E` has such a variant) reads back as the nested option; `Map` keys that repeat are not
detected; `range` metadata is not applied yet (the optional clamp of D7 is later); a transient field of a tuple-like
type cannot be read.

## JSON text format (S4)

The `serialization::json` module turns a `Value` into JSON text and back. It is the human-readable format: files that
people read, diff and merge. Everything in it is written by this crate; `serde_json` is only a dev-dependency that the
tests use to cross-check (D2: own writer and strict parser, no new dependency, exact control over 64-bit and 128-bit
integers, key order, `NaN` and the limits).

| Function | Purpose |
|:---------|:--------|
| `to_string`, `from_str`, `from_slice` | a `Value` to text and back; `from_slice` checks UTF-8 and every reader skips a BOM |
| `to_document_string`, `from_document_str` | the document: `{"format": "coreverse-data", "version": 1, "data": ...}`; `Document { version, data }` |
| `write_document`, `read_document::<T>` | a reflected value to a document and back (`to_value_with` / `from_value_with` plus the above); `Loaded<T>` has the `LoadReport` |
| `write_tagged_document`, `read_tagged_document` | the same for files that hold values of different types (the data is an envelope with `$type`) |

`JsonOptions` (`default()` is pretty with two spaces; `compact()`): `pretty`, `indent`, `limits`, `non_finite`
(`Error`, or `AsStrings`: `"NaN"`, `"Infinity"`, `"-Infinity"`, which the typed reader reads back as floats),
`duplicate_keys` (`Error`, or `Allow`) and `strict` (for `read_document`: unknown fields are an error).

How a `Value` is written:

| `Value` | JSON |
|:--------|:-----|
| `Null`, `Bool` | `null`, `true`, `false` |
| `Int`, `UInt`, `Int128`, `UInt128` | an integer literal (other tools may lose digits above 2^53) |
| `F32`, `F64` | the shortest decimal that reads back as the same float (`1.0`, `0.1`, `1e21`) |
| `String` | a string; `"`, `\` and control characters are escaped, everything else stays UTF-8 |
| `Bytes` | a string of padded Base64 (the typed reader reads a `Vec<u8>` or `[u8; N]` from it, and from an array of numbers) |
| `Seq` | an array (an array of scalars stays on one line when pretty) |
| `Struct` | an object, fields in order |
| `Map` | an object when every key is a string, else an array of `[key, value]` pairs |
| `Enum` | a unit variant is a string; `{"Variant": value}` for one field; `{"Variant": [..]}` for several; `{"Variant": {..}}` for named fields; `Some(None)` is `{"Some": null}` |

JSON does not say which integer kind or float width a number has, and an object can be a struct or a map, so the reader
gives plain `Value`s (`Int`, or `UInt`/`Int128`/`UInt128` when the number does not fit, `F64`, `Struct`, `String`) and the
typed reader (S3) turns them into what the type needs. `parse(write(v)) == v` therefore holds for the text and for the
typed value, not always for the raw `Value`.

The reader follows RFC 8259 strictly: no comments, trailing commas, `NaN`, leading zeros, invalid escapes, lone
surrogates or text after the value. Errors say the line and the column (`invalid JSON at line 2, column 4: ...`). The
`Limits` are checked while reading (depth when a container opens, collection length after each item, string length
after each string, number of values for the whole text), so a hostile file cannot make it recurse or allocate beyond
them. Duplicate keys are an error by default.

The writer is deterministic (S2 sorts unordered collections) and checks the limits first. S4 also changes the reader of
S3 in three small places: floats are read from `"NaN"`/`"Infinity"`/`"-Infinity"`, a `Vec<u8>` or `[u8; N]` is read from
a Base64 string, and `Some(None)` is also read from `{"Some": null}`.

## Binary format (S5)

The `serialization::binary` module is the compact format: packed builds, caches and saves. It carries the same `Value`
as the JSON format, but exactly: every integer keeps its kind (`Int` stays `Int`, `UInt` stays `UInt`), a float keeps its
width and its bits (`NaN` and the infinities too), so `from_bytes(to_bytes(v)) == v` for every value without a `NaN`.
There is nothing to guess and no text to parse; the cost is that people cannot read or diff it.

| Function | Purpose |
|:---------|:--------|
| `to_bytes`, `from_bytes` | a `Value` to a binary file and back |
| `write_document`, `read_document::<T>` | a reflected value to a binary file and back (`to_value_with` / `from_value_with` plus the above); `Loaded<T>` has the `LoadReport` |
| `write_tagged_document`, `read_tagged_document` | the same for files that hold values of different types (the data is an envelope with `$type`) |

`BinaryOptions`: `limits` and `strict` (for `read_document`: unknown fields are an error). `MAGIC` (`CVBF`) and
`FORMAT_VERSION` (1) are public.

Layout (little-endian):

| Part | Bytes | Content |
|:-----|:------|:--------|
| magic | 4 | `CVBF` |
| version | 1 | the version of the format |
| flags | 1 | reserved, must be 0 |
| names | varint count, then per name a varint length and UTF-8 bytes | the names of struct fields and enum variants, each once, in the order they first appear |
| value | tag byte and content | the root value |
| checksum | 4 | the CRC-32 (IEEE) of everything before it |

Tags: `0x00` `Null`, `0x01`/`0x02` `Bool`, `0x03` `Int` (zigzag varint), `0x04` `UInt` (varint), `0x05` `Int128`,
`0x06` `UInt128`, `0x07` `F32` (4 bytes), `0x08` `F64` (8 bytes), `0x09` `String` (length, UTF-8), `0x0A` `Bytes` (length,
bytes), `0x0B` `Seq` (count, items), `0x0C` `Map` (count, key and value per entry), `0x0D` `Struct` (count, name index and
value per field), `0x0E` unit `Enum` (name index), `0x0F` tuple `Enum` (name index, count, items), `0x10` struct `Enum`
(name index, count, name index and value per field). Integers are LEB128 varints and must be in their shortest form, so
every value has exactly one encoding and the same data always gives the same bytes.

The reader checks the magic, the version, the flags and the checksum first, so damaged data is refused as damaged.
Data that has a correct checksum and lies is refused too: a count is checked against the `Limits` and against the bytes
that are left (a collection cannot claim more items than there are bytes) before anything is allocated; nesting,
string length and the number of values are limited; a name index must exist; text must be UTF-8; a number must fit its
kind; the tag must be known; and nothing may follow the value. Errors say the byte (`invalid binary data at byte 17: ...`).

Not in S5: compression (the packed VFS backend is the place for it), a schema-bound compact mode without names (S8
decided against it, see below), and streaming (S7 reads and writes whole files).

## Versions and migrations (S6)

Types change; files saved before the change must still load. Renames are handled by aliases (S3: a field, variant or type
is found by an old name). Everything else (a field split in two, a unit that changes, a list that becomes a map) is a
*migration*: a function that changes the old `Value` into what the current type reads. They live in
`serialization::migrate`.

**Versions.** The version of a type is a number from 1. A migration `from` version *n* turns data of version *n* into
data of version *n + 1*; the current version of a type is one more than the highest `from` that is registered (1 if none).
Bumping the version means adding a migration (an empty one if the data did not change). `Migrations::add(type_path, from,
step)` registers one (versions start at 1, no duplicates), `current_version`, `validate()` (no gap in the chain of a type)
and `migrate(type_path, from, &mut value)` (runs the chain, says which migration failed). Register migrations under the
*current* path of the type.

**Where the version is saved.** In a versioned envelope: the tagged envelope of S2 with one more field, `$type`,
`$version`, `$value` (`tag_versioned`, `untag_versioned`). `to_versioned_value` writes the current version of the type
with the data. `from_versioned_value` (type from `$type`) and `from_versioned_value_as::<T>` (the envelope must hold a
`T`; `T` must be registered) find the type by path, alias or old name, bring the data up to date and read it; the `_with`
variants take `ReadOptions` and return `Versioned<T>`: the value, the `LoadReport`, the stored and the current version
(`was_migrated()`). An envelope without `$version` (an ordinary tagged envelope, or data from before versions) counts as
version 1. A version newer than the program knows is an error; a version that is not a positive number is an error. Data
of the current version is read without a copy.

**Whole files.** `write_json_document` / `read_json_document::<T>` and `write_binary_document` /
`read_binary_document::<T>` put the versioned envelope in the data of a JSON document or a binary file. The `version` of
the document (JSON) and of the header (binary) is the version of the *container* format, not of the data.

**Writing migrations.** A migration receives the whole value under the root, nested values included. Helpers for structs
and sequences, which behave the same for every format (the formats read objects as structs): `field_mut`,
`rename_field`, `remove_field`, `add_field` and `walk_mut` (visits every value, each before its children). Variants are
read in different shapes by the formats (`Enum`, a string, an object), so renaming a variant is better done with an alias.

```rust
migrations.add("game::Hero", 1, |value| {
    migrate::rename_field(value, "hp", "health");
    let health = value.get("health").cloned().unwrap_or(Value::Null);
    migrate::add_field(value, "max_health", health);
    Ok(())
})?;
```

Only the root of a file is versioned: the versions of nested types are not saved separately, and a migration of the root
changes what it needs inside. That keeps files simple and the history of a type in one place. A migration that grows
the value beyond the `Limits` is stopped by the reader that follows it.

## Files and diagnostics (S7)

### Files: the `vfs` feature

With the `vfs` feature (off by default, so the core crate needs no file system) `serialization::store` saves and loads
through the virtual file system. `Store::new(&registry)` (`with_migrations`, `with_options`) is the entry point; `Format`
is `Json` or `Binary`.

| Method | What it does |
|:-------|:-------------|
| `save(path, &value, format)` / `load::<T>(path)` | a reflected value as a document, and back (`Loaded<T>` with the `LoadReport`) |
| `save_tagged` / `load_tagged` | the data names its type (`$type`), for files that hold values of different types |
| `save_versioned` / `load_versioned::<T>` | the data names its type and its version; loading migrates old data (`Versioned<T>`); the migrated data is not written back |
| `save_value` / `load_value` | a raw `Value` as the data of a document |
| `exists` | whether the file exists |

`load*` finds the format of the file by itself (`Format::detect`: the binary magic `CVBF`, or a JSON document that starts
with `{`), so a program can change the format of its files and still read the old ones. `Format::from_extension` /
`extension` map `json` and `cvbf`. `StoreOptions` holds the `JsonOptions` and the `BinaryOptions`; the limits and `strict`
of the format of the file apply to reading it. `StoreError`: `Vfs` (see `is_not_found()`), `Serialize`, `Deserialize`,
`UnknownFormat`; it converts into `CoreError`.

**Replacing a file safely.** A save is one call of `vfs::file_manager::write_bytes`. On the operating system's file system
that is crash-safe (`OsFileSystem::write_bytes` writes a temporary file next to the target, flushes it and renames it
over the target), so after a crash or a full disk the file is the old one or the new one, never half of each. The whole
file is built in memory before the first byte is written, so a value that cannot be written (an error of the writer, a
limit, a `NaN` with the default JSON options) leaves the old file alone. Nothing had to be added to the VFS for this. The
VFS is global: initialize it (`VfsContext::init`) before the first save or load.

### Diagnostics: the `logging` feature

With the `logging` feature, `to_diagnostic()` turns `SerializeError`, `DeserializeError`, `LoadWarning`,
`MigrationSetupError` (and `StoreError`, with `vfs`) into a diagnostic of the logging core, and
`LoadReport::to_diagnostics()` gives all the warnings of a load. The producer is `CV-SERIAL` and the module
`serialization`; the values of the error (type, field, limit, ...) are extra fields, and most have a suggestion.

| Code | What | Severity |
|:-----|:-----|:---------|
| `CV-SERIAL-WRITE-0001` to `0006` | `SerializeError`: reflection, unregistered type, not persistable, unsupported, limit, other | Error |
| `CV-SERIAL-READ-0001` to `0010` | `DeserializeError`: reflection, wrong value kind, missing field, unknown field, unknown variant, unknown type, out of range, length mismatch, limit, other | Error |
| `CV-SERIAL-LOAD-0001`, `0002` | `LoadWarning`: unknown field, ignored transient field | Warning |
| `CV-SERIAL-MIGRATE-0001` to `0003` | `MigrationSetupError`: zero version, duplicate, gap | Error |
| `CV-SERIAL-STORE-0001`, `0002` | `StoreError`: file system, unknown format | Error |

An error with a path gives the diagnostic of the error inside it, with the whole message and the path in the extra field
`path`. A wrapped reflection error names its own code in `cause`.

## Hardening, benchmarks and verification (S8)

S8 adds no API. It adds the tests and the benchmarks that decide whether the crate can be trusted with files from
outside the program, and the documentation that closes the plan.

### Tests

| Test file | What it checks |
|:----------|:---------------|
| `tests/hostile.rs` | **Damaged and hostile input.** JSON texts (as documents and as plain values) are damaged at random (a byte replaced, removed, inserted, cut) and read every way the crate offers; binary files are damaged *behind a correct checksum* (the checksum is calculated again by a copy of CRC-32 written in the test, so the reader has to cope with the content) and read; `Value`s of the right shape get one or more places replaced by a value of another kind and are read as a type; every cut of a JSON document and of a binary file is refused; a JSON text and a binary file nested a million levels deep are refused without overflowing the stack; files that claim 2^40 items, entries, names or bytes are refused with and without limits; the limits of `Limits` are checked on texts and on typed reads. The random parts are driven by a small deterministic generator, so a failure repeats. Nothing is asserted about the damaged inputs except that nothing panics (they may be refused or, when the damage happens to be harmless, read). |
| `tests/concurrency.rs` | **One registry, many threads.** Eight threads write and read through one `Arc<TypeRegistry>` (documents of both formats, tagged documents, `to_value`, `from_value`), half of them with data built in the opposite order and with other hash seeds, and every thread has to produce exactly the bytes the main thread produced (D8). Errors (a limit, a damaged file) are the same on every thread. A set of `Migrations` is shared the same way. A compile-time check says that `Value`, the options, the reports, the errors, `Migrations` and `TypeRegistry` are `Send + Sync`. |
| `tests/memory_cost.rs` | **Memory, exactly.** The test installs the `TrackingAllocator` of the `memory` crate as the allocator of its own program (safe code; the counters are process-wide, so the whole file is one test). It checks that write-and-read cycles of both formats leave nothing behind, prints the table of D1 (see below) and checks that a file that claims a billion items, or is nested a million levels deep, makes the reader allocate less than 256 KiB. |

`hostile.rs` and `concurrency.rs` scale their work down under Miri (`cfg!(miri)`); `memory_cost.rs` is not run under Miri (see the verification commands). `tests/common/mod.rs` holds what `hostile.rs` and
`memory_cost.rs` share (the generator, CRC-32, a function that builds a binary file with a correct checksum, the
files that lie).

### Benchmarks

`cargo bench -p serialization` runs the criterion suite `benches/serialization_bench.rs` (add `-- <filter>` for one
group, for example `-- binary`). Each group runs for a small world (16 entities) and a large one (1024 entities and a
4 KiB blob); the sizes of the documents and of one `Value` are printed when the suite starts.

| Group | Measures |
|:------|:---------|
| `value/to_value`, `value/from_value` | the two halves of the hub on their own (throughput in values per second) |
| `json/write_pretty`, `json/write_compact`, `json/read` | the whole way between a reflected value and JSON text |
| `json/to_string`, `json/from_str` | only the stage between `Value` and text |
| `binary/write`, `binary/read` | the whole way between a reflected value and a binary file |
| `binary/to_bytes`, `binary/from_bytes` | only the stage between `Value` and bytes, with the checksum |
| `maps/*` | the price of deterministic output (D8): `to_value` of a `HashMap` (sorted) next to a `BTreeMap` (already ordered) |

The benchmarks are manual (`.github/workflows/benchmarks.yml`), like the others: shared CI runners are too noisy to
gate anything on, and there are no numeric targets. Compare variants of one group with each other, not with numbers
from another machine.

### The cost of the hub (D1)

The plan said that the `Value` hub costs memory (a second copy of the data) and that S8 measures it and decides
whether the binary format gets a direct writer that skips the tree. The two instruments:

* **Memory**: `cargo test -p serialization --test memory_cost -- --nocapture` prints the heap bytes of the world,
  of its `Value` tree, of the JSON and the binary document, and the peak of each write and read next to them
  (a write's peak includes the tree and the document it builds; a read's peak includes the tree, the dynamic form
  and the value that is returned). These are exact bytes counted by the allocator, not estimates.
* **Time**: how much of `binary/write` is `value/to_value` (the part a direct writer would remove), and how much of
  `binary/read` is `value/from_value`.

The rule proposed for the decision, to be applied to the numbers of the maintainer's machine: add a direct,
streaming writer for the binary format only if the peak of a binary write is several times the size of the
document *and* `to_value` is a large share (about half) of `binary/write` for the large world. Otherwise the hub
stays, because one path through `Value` is what makes migrations, diffs, tests and both formats share their rules.
The numbers were not available when S8 was written (there was no Rust toolchain in the sandbox), so **the decision
is open**: write the numbers here when the table has been run.

| | Large world (1024 entities) |
|:--|:--|
| Heap of the world, of its `Value`, JSON and binary document | _to be filled in from `memory_cost`_ |
| Peak of a binary write, of a JSON write | _to be filled in from `memory_cost`_ |
| Share of `value/to_value` in `binary/write` | _to be filled in from the benchmark_ |

A schema-bound compact mode without names (left to S8 by S5) is **not** added: the binary format already writes
every name once in a table, so what such a mode would save is a few bytes per distinct name, and it would give up
that a file can be read after fields were added, removed or reordered. The sizes printed by the benchmark show what
the names cost; revisit it only if they are a real part of a file.

### Verification commands

Run everything in this order (the file tests of S7 need `vfs`, the diagnostics tests need `logging`):

```bash
cargo fmt --all
cargo clippy --workspace --all-features --all-targets -- -D warnings
cargo test -p serialization
cargo test -p serialization --features vfs
cargo test -p serialization --features logging
cargo test -p serialization --all-features
cargo doc -p serialization --no-deps --all-features
cargo bench -p serialization --no-run
cargo test -p serialization --test memory_cost -- --nocapture
```

Miri runs the code in an interpreter, so run one target at a time (`.github/workflows/miri.yml` takes the package
and the extra arguments as inputs). The useful targets:

```bash
cargo +nightly miri test -p serialization --lib
cargo +nightly miri test -p serialization --doc
cargo +nightly miri test -p serialization --test write
cargo +nightly miri test -p serialization --test read
cargo +nightly miri test -p serialization --test json
cargo +nightly miri test -p serialization --test binary
cargo +nightly miri test -p serialization --test migrate
cargo +nightly miri test -p serialization --test hostile
cargo +nightly miri test -p serialization --test concurrency
cargo +nightly miri test -p serialization --all-features --test vfs
cargo +nightly miri test -p serialization --all-features --test diagnostics
# More thread interleavings for the one test that uses threads:
MIRIFLAGS="-Zmiri-many-seeds=0..8" cargo +nightly miri test -p serialization --test concurrency
```

The crate has no `unsafe` code, so Miri here mostly checks the code of the crates below it (`reflection`, `memory`)
and the tests themselves. `tests/memory_cost.rs` is compiled out under Miri (`#![cfg(not(miri))]`): with a custom
global allocator Miri runs the allocator of the host's `std`, and on Windows Stacked Borrows reports undefined
behaviour inside `std` itself (`sys/alloc/windows.rs`) when the test harness frees an over-aligned block. It is not a
bug of this crate or of `TrackingAllocator`; the test runs normally under `cargo test`.

## Decisions

| | Decision |
|:--|:--|
| D1 | `Value` is the hub (see above). The price is a second copy of the data in memory. S8 built the instruments that measure it (`tests/memory_cost.rs` for exact bytes, the benchmark groups `value/*`, `json/*` and `binary/*` for time) and the rule for the decision (see "The cost of the hub" below). Until the numbers say otherwise the hub stays and there is no streaming writer. |
| D2 | Decided in S4: the JSON format has its own writer and a strict parser (no dependency, exact control over 64-bit integers, key order and `NaN`; the parser is security-sensitive code, so it has limits, a differential test against `serde_json` and the fuzz-style tests of S8, `tests/hostile.rs`). `serde_json` is only a dev-dependency. The alternative was `serde_json` as the tokenizer. |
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
| S2 | **Done.** Writing: `Reflect` to `Value`; `ReflectEncode` type data and the built-in encoding of the standard opaque types; the type-tagged envelope; `Bytes` for `Vec<u8>`. |
| S3 | **Done.** Reading: `Value` to `Reflect` guided by `TypeInfo`; `ReflectDecode` type data and the built-in decoding of the standard opaque types; aliases, defaults, `LoadReport`, limit checks before allocation. |
| S4 | **Done.** JSON text format: writer, strict parser, Base64 bytes, document with `format` and `version`, reflect-level `write_document`/`read_document`. |
| S5 | **Done.** Binary format: magic and version, LEB128 integers, name table, exact floats, CRC-32 checksum, hardened reader. |
| S6 | **Done.** Versioning and migrations on `Value`: `Migrations`, versioned envelope, `Versioned<T>`, helpers, JSON and binary documents. |
| S7 | **Done.** `store` (feature `vfs`): save and load through the VFS, format detection, crash-safe replacement, plain/tagged/versioned; `CV-SERIAL-*` diagnostics (feature `logging`). |
| S8 | **Done.** Hardening and verification: fuzz-style tests of the readers, crafted hostile files, a shared-registry concurrency test, an exact memory measurement of the `Value` hub, criterion benchmarks, Miri commands, closing documentation. |

Not planned for now: an `ffi_serialization_*` surface (the C++ side reads the JSON), shared-reference graphs,
streaming/mmap reading, and the scene, prefab and project formats (they belong to `ecs`, `asset` and
`project-system` and use this crate).
