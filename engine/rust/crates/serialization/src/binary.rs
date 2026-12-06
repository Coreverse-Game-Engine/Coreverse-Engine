//! The binary format.
//!
//! The binary format is the compact, fast format: packed builds, caches and saves that machines read. It carries the
//! same [`Value`] as the JSON format, but exactly: every integer keeps its kind, a float keeps its width and its bits
//! (`NaN` and the infinities included) and nothing needs to be guessed, so `from_bytes(to_bytes(v)) == v` holds for
//! every value without a `NaN`.
//!
//! # Layout
//!
//! Everything is little-endian. A file is:
//!
//! | Part | Bytes | Content |
//! |:-----|:------|:--------|
//! | magic | 4 | `CVBF` |
//! | version | 1 | the version of the format ([`FORMAT_VERSION`]) |
//! | flags | 1 | reserved, must be 0 |
//! | names | varint count, then per name a varint length and its UTF-8 bytes | the names of struct fields and enum variants, each once, in the order they first appear |
//! | value | tag byte and content | the root value |
//! | checksum | 4 | the CRC-32 (IEEE) of everything before it |
//!
//! Integers are LEB128 varints (7 bits per byte, the high bit says that more follow); signed integers are
//! zigzag-encoded first. A varint must be the shortest encoding of its number, so every number has one encoding.
//!
//! | Tag | Value | Content |
//! |:----|:------|:--------|
//! | `0x00` | `Null` | |
//! | `0x01`, `0x02` | `Bool` | `false`, `true` |
//! | `0x03` | `Int` | zigzag varint |
//! | `0x04` | `UInt` | varint |
//! | `0x05` | `Int128` | zigzag varint |
//! | `0x06` | `UInt128` | varint |
//! | `0x07` | `F32` | 4 bytes, the bits |
//! | `0x08` | `F64` | 8 bytes, the bits |
//! | `0x09` | `String` | varint length, UTF-8 bytes |
//! | `0x0A` | `Bytes` | varint length, bytes |
//! | `0x0B` | `Seq` | varint count, the items |
//! | `0x0C` | `Map` | varint count, then key and value of each entry |
//! | `0x0D` | `Struct` | varint count, then name index (varint) and value of each field |
//! | `0x0E` | unit `Enum` | name index of the variant |
//! | `0x0F` | tuple `Enum` | name index, varint count, the items |
//! | `0x10` | struct `Enum` | name index, varint count, then name index and value of each field |
//!
//! # The reader
//!
//! The reader checks the magic, the version and the checksum before it looks at anything else, so damaged data is
//! refused as damaged. It is also hardened against data that has a correct checksum and lies: every count is checked
//! against the [`Limits`] and against the bytes that are left (a collection cannot claim more items than there are
//! bytes) *before* anything is allocated, nesting is limited, a name index must exist, text must be UTF-8, a number must
//! fit its kind, and nothing may follow the value.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use reflection::{Reflect, TypeRegistry, Typed};

use crate::crc32::crc32;
use crate::error::{DeserializeError, DeserializeResult, SerializeResult};
use crate::limits::Limits;
use crate::read::{Loaded, ReadOptions, from_tagged_value_with, from_value_with};
use crate::value::{EnumData, EnumValue, Value};
use crate::write::{WriteOptions, to_tagged_value_with, to_value_with};

/// The first four bytes of a binary file.
pub const MAGIC: [u8; 4] = *b"CVBF";

/// The version of the binary format this crate writes and the newest it reads.
pub const FORMAT_VERSION: u8 = 1;

/// The bytes before the names: magic, version and flags.
const HEADER_LEN: usize = 6;

/// The bytes of the checksum.
const CRC_LEN: usize = 4;

const TAG_NULL: u8 = 0x00;
const TAG_FALSE: u8 = 0x01;
const TAG_TRUE: u8 = 0x02;
const TAG_INT: u8 = 0x03;
const TAG_UINT: u8 = 0x04;
const TAG_INT128: u8 = 0x05;
const TAG_UINT128: u8 = 0x06;
const TAG_F32: u8 = 0x07;
const TAG_F64: u8 = 0x08;
const TAG_STRING: u8 = 0x09;
const TAG_BYTES: u8 = 0x0A;
const TAG_SEQ: u8 = 0x0B;
const TAG_MAP: u8 = 0x0C;
const TAG_STRUCT: u8 = 0x0D;
const TAG_ENUM_UNIT: u8 = 0x0E;
const TAG_ENUM_TUPLE: u8 = 0x0F;
const TAG_ENUM_STRUCT: u8 = 0x10;

/// Options of the binary functions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct BinaryOptions {
    /// The limits the data must stay within, for writing and for reading.
    pub limits: Limits,
    /// For [`read_document`] and [`read_tagged_document`]: whether a field the type does not know is an error
    /// (see [`ReadOptions::strict`]).
    pub strict: bool,
}

impl BinaryOptions {
    /// The same options with other [`limits`](BinaryOptions::limits).
    #[must_use]
    pub const fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// The same options with another [`strict`](BinaryOptions::strict).
    #[must_use]
    pub const fn with_strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }
}

// ---------------------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------------------

/// Writes a [`Value`] as a binary file: header, names, value and checksum.
///
/// # Errors
///
/// [`SerializeError::Limit`](crate::SerializeError::Limit) if the value is over `options.limits`.
pub fn to_bytes(value: &Value, options: &BinaryOptions) -> SerializeResult<Vec<u8>> {
    options.limits.check_value(value)?;
    let mut names = Names::default();
    collect_names(value, &mut names);

    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC);
    out.push(FORMAT_VERSION);
    out.push(0);
    write_varint(&mut out, names.list.len() as u128);
    for name in &names.list {
        write_varint(&mut out, name.len() as u128);
        out.extend_from_slice(name.as_bytes());
    }
    write_value(&mut out, value, &names);
    let checksum = crc32(&out);
    out.extend_from_slice(&checksum.to_le_bytes());
    Ok(out)
}

/// Writes a reflected value as a binary file ([`to_value_with`] and [`to_bytes`]).
///
/// # Errors
///
/// The errors of [`to_value_with`] and [`to_bytes`].
pub fn write_document(
    registry: &TypeRegistry,
    value: &dyn Reflect,
    options: &BinaryOptions,
) -> SerializeResult<Vec<u8>> {
    let written = to_value_with(registry, value, &write_options(options))?;
    to_bytes(&written, options)
}

/// Writes a reflected value as a binary file whose data names its type ([`to_tagged_value_with`]), for files that
/// can hold values of different types.
///
/// # Errors
///
/// The errors of [`to_tagged_value_with`] and [`to_bytes`].
pub fn write_tagged_document(
    registry: &TypeRegistry,
    value: &dyn Reflect,
    options: &BinaryOptions,
) -> SerializeResult<Vec<u8>> {
    let written = to_tagged_value_with(registry, value, &write_options(options))?;
    to_bytes(&written, options)
}

fn write_options(options: &BinaryOptions) -> WriteOptions {
    WriteOptions::default().with_limits(options.limits)
}

/// The names of fields and variants, each once, in the order they first appear.
#[derive(Default)]
struct Names<'v> {
    index: HashMap<&'v str, usize>,
    list: Vec<&'v str>,
}

impl<'v> Names<'v> {
    fn intern(&mut self, name: &'v str) {
        if let Entry::Vacant(slot) = self.index.entry(name) {
            slot.insert(self.list.len());
            self.list.push(name);
        }
    }

    fn index_of(&self, name: &str) -> usize {
        self.index.get(name).copied().unwrap_or(0)
    }
}

fn collect_names<'v>(value: &'v Value, names: &mut Names<'v>) {
    match value {
        Value::Seq(items) => {
            for item in items {
                collect_names(item, names);
            }
        }
        Value::Map(entries) => {
            for (key, item) in entries {
                collect_names(key, names);
                collect_names(item, names);
            }
        }
        Value::Struct(fields) => collect_field_names(fields, names),
        Value::Enum(variant) => {
            names.intern(&variant.variant);
            match &variant.data {
                EnumData::Unit => {}
                EnumData::Tuple(items) => {
                    for item in items {
                        collect_names(item, names);
                    }
                }
                EnumData::Struct(fields) => collect_field_names(fields, names),
            }
        }
        _ => {}
    }
}

fn collect_field_names<'v>(fields: &'v [(String, Value)], names: &mut Names<'v>) {
    for (name, item) in fields {
        names.intern(name);
        collect_names(item, names);
    }
}

/// An unsigned integer as a LEB128 varint.
fn write_varint(out: &mut Vec<u8>, mut number: u128) {
    loop {
        let byte = (number & 0x7F) as u8;
        number >>= 7;
        if number == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn zigzag(number: i128) -> u128 {
    ((number << 1) ^ (number >> 127)) as u128
}

fn unzigzag(number: u128) -> i128 {
    ((number >> 1) as i128) ^ -((number & 1) as i128)
}

fn write_count(out: &mut Vec<u8>, count: usize) {
    write_varint(out, count as u128);
}

fn write_fields(out: &mut Vec<u8>, fields: &[(String, Value)], names: &Names<'_>) {
    write_count(out, fields.len());
    for (name, item) in fields {
        write_count(out, names.index_of(name));
        write_value(out, item, names);
    }
}

fn write_value(out: &mut Vec<u8>, value: &Value, names: &Names<'_>) {
    match value {
        Value::Null => out.push(TAG_NULL),
        Value::Bool(false) => out.push(TAG_FALSE),
        Value::Bool(true) => out.push(TAG_TRUE),
        Value::Int(number) => {
            out.push(TAG_INT);
            write_varint(out, zigzag(i128::from(*number)));
        }
        Value::UInt(number) => {
            out.push(TAG_UINT);
            write_varint(out, u128::from(*number));
        }
        Value::Int128(number) => {
            out.push(TAG_INT128);
            write_varint(out, zigzag(*number));
        }
        Value::UInt128(number) => {
            out.push(TAG_UINT128);
            write_varint(out, *number);
        }
        Value::F32(number) => {
            out.push(TAG_F32);
            out.extend_from_slice(&number.to_bits().to_le_bytes());
        }
        Value::F64(number) => {
            out.push(TAG_F64);
            out.extend_from_slice(&number.to_bits().to_le_bytes());
        }
        Value::String(text) => {
            out.push(TAG_STRING);
            write_count(out, text.len());
            out.extend_from_slice(text.as_bytes());
        }
        Value::Bytes(bytes) => {
            out.push(TAG_BYTES);
            write_count(out, bytes.len());
            out.extend_from_slice(bytes);
        }
        Value::Seq(items) => {
            out.push(TAG_SEQ);
            write_count(out, items.len());
            for item in items {
                write_value(out, item, names);
            }
        }
        Value::Map(entries) => {
            out.push(TAG_MAP);
            write_count(out, entries.len());
            for (key, item) in entries {
                write_value(out, key, names);
                write_value(out, item, names);
            }
        }
        Value::Struct(fields) => {
            out.push(TAG_STRUCT);
            write_fields(out, fields, names);
        }
        Value::Enum(variant) => {
            let index = names.index_of(&variant.variant);
            match &variant.data {
                EnumData::Unit => {
                    out.push(TAG_ENUM_UNIT);
                    write_count(out, index);
                }
                EnumData::Tuple(items) => {
                    out.push(TAG_ENUM_TUPLE);
                    write_count(out, index);
                    write_count(out, items.len());
                    for item in items {
                        write_value(out, item, names);
                    }
                }
                EnumData::Struct(fields) => {
                    out.push(TAG_ENUM_STRUCT);
                    write_count(out, index);
                    write_fields(out, fields, names);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------------------

/// Reads a binary file as a [`Value`].
///
/// # Errors
///
/// A [`DeserializeError::Other`] that says what is wrong and at which byte (bad magic, a version newer than
/// [`FORMAT_VERSION`], unknown flags, a checksum that does not match, a value that is cut off or malformed), or a
/// [`DeserializeError::Limit`] if the data goes over `options.limits`.
pub fn from_bytes(bytes: &[u8], options: &BinaryOptions) -> DeserializeResult<Value> {
    if bytes.len() < HEADER_LEN + CRC_LEN {
        return Err(DeserializeError::other(
            "invalid binary data: the file is too short",
        ));
    }
    if bytes[..4] != MAGIC {
        return Err(DeserializeError::other(
            "invalid binary data: not a Coreverse binary file (the magic is wrong)",
        ));
    }
    let version = bytes[4];
    if version == 0 {
        return Err(DeserializeError::other(
            "invalid binary data: the version is 0",
        ));
    }
    if version > FORMAT_VERSION {
        return Err(DeserializeError::other(format!(
            "invalid binary data: the file has version {version}, newer than the {FORMAT_VERSION} this engine reads"
        )));
    }
    if bytes[5] != 0 {
        return Err(DeserializeError::other(
            "invalid binary data: the flags are not 0",
        ));
    }
    let (body, stored) = bytes.split_at(bytes.len() - CRC_LEN);
    let stored = u32::from_le_bytes([stored[0], stored[1], stored[2], stored[3]]);
    if crc32(body) != stored {
        return Err(DeserializeError::other(
            "invalid binary data: the checksum does not match, the data is damaged",
        ));
    }

    let mut reader = Reader {
        payload: &body[HEADER_LEN..],
        pos: 0,
        names: Vec::new(),
        options,
        nodes: 0,
    };
    reader.read_names()?;
    let value = reader.read_value(1)?;
    if reader.remaining() != 0 {
        return Err(reader.error("there are bytes after the value"));
    }
    Ok(value)
}

/// Reads a binary file into a value of type `T` ([`from_bytes`] and [`from_value_with`]).
///
/// # Errors
///
/// The errors of [`from_bytes`] and [`from_value_with`].
pub fn read_document<T: Typed>(
    registry: &TypeRegistry,
    bytes: &[u8],
    options: &BinaryOptions,
) -> DeserializeResult<Loaded<T>> {
    let value = from_bytes(bytes, options)?;
    from_value_with::<T>(registry, &value, &read_options(options))
}

/// Reads a binary file whose data names its type (what [`write_tagged_document`] writes) ([`from_bytes`] and
/// [`from_tagged_value_with`]).
///
/// # Errors
///
/// The errors of [`from_bytes`] and [`from_tagged_value_with`].
pub fn read_tagged_document(
    registry: &TypeRegistry,
    bytes: &[u8],
    options: &BinaryOptions,
) -> DeserializeResult<Loaded<Box<dyn Reflect>>> {
    let value = from_bytes(bytes, options)?;
    from_tagged_value_with(registry, &value, &read_options(options))
}

fn read_options(options: &BinaryOptions) -> ReadOptions {
    ReadOptions::default()
        .with_limits(options.limits)
        .with_strict(options.strict)
}

struct Reader<'a> {
    /// The bytes after the header and before the checksum.
    payload: &'a [u8],
    pos: usize,
    names: Vec<&'a str>,
    options: &'a BinaryOptions,
    nodes: usize,
}

impl<'a> Reader<'a> {
    fn remaining(&self) -> usize {
        self.payload.len() - self.pos
    }

    /// An error at the current position (counted from the start of the file).
    fn error(&self, message: &str) -> DeserializeError {
        DeserializeError::other(format!(
            "invalid binary data at byte {}: {message}",
            self.pos + HEADER_LEN
        ))
    }

    fn take(&mut self, len: usize) -> DeserializeResult<&'a [u8]> {
        if len > self.remaining() {
            return Err(self.error("the data ends too early"));
        }
        let payload = self.payload;
        let slice = &payload[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }

    fn read_u8(&mut self) -> DeserializeResult<u8> {
        Ok(self.take(1)?[0])
    }

    /// A LEB128 varint of up to 128 bits; it must be the shortest encoding of its number.
    fn read_varint(&mut self) -> DeserializeResult<u128> {
        let mut result = 0_u128;
        let mut shift = 0_u32;
        loop {
            let byte = self.read_u8()?;
            let low = u128::from(byte & 0x7F);
            // The 19th byte holds the last two bits and cannot say that more follow.
            if shift == 126 && (low > 3 || byte & 0x80 != 0) {
                return Err(self.error("a number is too big"));
            }
            result |= low << shift;
            if byte & 0x80 == 0 {
                if byte == 0 && shift > 0 {
                    return Err(self.error("a number is not in its shortest form"));
                }
                return Ok(result);
            }
            shift += 7;
        }
    }

    fn read_len(&mut self) -> DeserializeResult<usize> {
        let number = self.read_varint()?;
        usize::try_from(number).map_err(|_| self.error("a length is too big"))
    }

    /// The number of items of a collection whose items take at least `min_bytes` each: within the limits, and
    /// not more than the bytes that are left can hold.
    fn read_count(&mut self, min_bytes: usize) -> DeserializeResult<usize> {
        let count = self.read_len()?;
        self.options.limits.check_collection_len(count)?;
        if count
            .checked_mul(min_bytes)
            .is_none_or(|needed| needed > self.remaining())
        {
            return Err(self.error("a collection has more items than the data can hold"));
        }
        Ok(count)
    }

    fn read_str(&mut self) -> DeserializeResult<&'a str> {
        let len = self.read_len()?;
        self.options.limits.check_blob_len(len)?;
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes).map_err(|_| self.error("text is not valid UTF-8"))
    }

    fn read_names(&mut self) -> DeserializeResult<()> {
        let count = self.read_count(1)?;
        let mut names = Vec::with_capacity(count);
        for _ in 0..count {
            names.push(self.read_str()?);
        }
        self.names = names;
        Ok(())
    }

    fn read_name(&mut self) -> DeserializeResult<&'a str> {
        let index = self.read_len()?;
        match self.names.get(index).copied() {
            Some(name) => Ok(name),
            None => Err(self.error("a name index is out of range")),
        }
    }

    fn read_fields(&mut self, depth: usize) -> DeserializeResult<Vec<(String, Value)>> {
        let count = self.read_count(2)?;
        let mut fields = Vec::with_capacity(count);
        for _ in 0..count {
            let name = self.read_name()?;
            let item = self.read_value(depth + 1)?;
            fields.push((name.to_owned(), item));
        }
        Ok(fields)
    }

    fn read_items(&mut self, depth: usize) -> DeserializeResult<Vec<Value>> {
        let count = self.read_count(1)?;
        let mut items = Vec::with_capacity(count);
        for _ in 0..count {
            items.push(self.read_value(depth + 1)?);
        }
        Ok(items)
    }

    fn read_value(&mut self, depth: usize) -> DeserializeResult<Value> {
        self.nodes += 1;
        self.options.limits.check_total_nodes(self.nodes)?;
        self.options.limits.check_depth(depth)?;
        let tag = self.read_u8()?;
        match tag {
            TAG_NULL => Ok(Value::Null),
            TAG_FALSE => Ok(Value::Bool(false)),
            TAG_TRUE => Ok(Value::Bool(true)),
            TAG_INT => {
                let number = unzigzag(self.read_varint()?);
                i64::try_from(number)
                    .map(Value::Int)
                    .map_err(|_| self.error("a signed integer does not fit 64 bits"))
            }
            TAG_UINT => {
                let number = self.read_varint()?;
                u64::try_from(number)
                    .map(Value::UInt)
                    .map_err(|_| self.error("an unsigned integer does not fit 64 bits"))
            }
            TAG_INT128 => Ok(Value::Int128(unzigzag(self.read_varint()?))),
            TAG_UINT128 => Ok(Value::UInt128(self.read_varint()?)),
            TAG_F32 => {
                let bytes = self.take(4)?;
                let bits = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                Ok(Value::F32(f32::from_bits(bits)))
            }
            TAG_F64 => {
                let bytes = self.take(8)?;
                let bits = u64::from_le_bytes([
                    bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
                ]);
                Ok(Value::F64(f64::from_bits(bits)))
            }
            TAG_STRING => Ok(Value::String(self.read_str()?.to_owned())),
            TAG_BYTES => {
                let len = self.read_len()?;
                self.options.limits.check_blob_len(len)?;
                Ok(Value::Bytes(self.take(len)?.to_vec()))
            }
            TAG_SEQ => Ok(Value::Seq(self.read_items(depth)?)),
            TAG_MAP => {
                let count = self.read_count(2)?;
                let mut entries = Vec::with_capacity(count);
                for _ in 0..count {
                    let key = self.read_value(depth + 1)?;
                    let item = self.read_value(depth + 1)?;
                    entries.push((key, item));
                }
                Ok(Value::Map(entries))
            }
            TAG_STRUCT => Ok(Value::Struct(self.read_fields(depth)?)),
            TAG_ENUM_UNIT => {
                let name = self.read_name()?;
                Ok(EnumValue::unit(name).into())
            }
            TAG_ENUM_TUPLE => {
                let name = self.read_name()?;
                let items = self.read_items(depth)?;
                Ok(EnumValue::tuple(name, items).into())
            }
            TAG_ENUM_STRUCT => {
                let name = self.read_name()?;
                let fields = self.read_fields(depth)?;
                Ok(EnumValue::structure(name, fields).into())
            }
            other => Err(self.error(&format!("unknown tag {other:#04x}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::SerializeError;

    fn options() -> BinaryOptions {
        BinaryOptions::default()
    }

    fn encode(value: &Value) -> Vec<u8> {
        to_bytes(value, &options()).unwrap()
    }

    fn decode(bytes: &[u8]) -> Value {
        from_bytes(bytes, &options()).unwrap()
    }

    /// A file with a correct header and checksum around `payload` (the names and the value).
    fn seal(payload: &[u8]) -> Vec<u8> {
        seal_with(FORMAT_VERSION, 0, payload)
    }

    fn seal_with(version: u8, flags: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC);
        out.push(version);
        out.push(flags);
        out.extend_from_slice(payload);
        let checksum = crc32(&out);
        out.extend_from_slice(&checksum.to_le_bytes());
        out
    }

    fn error_text(bytes: &[u8]) -> String {
        from_bytes(bytes, &options()).unwrap_err().to_string()
    }

    fn varint(number: u128) -> Vec<u8> {
        let mut out = Vec::new();
        write_varint(&mut out, number);
        out
    }

    #[test]
    fn varints_use_the_shortest_form() {
        assert_eq!(varint(0), [0x00]);
        assert_eq!(varint(1), [0x01]);
        assert_eq!(varint(127), [0x7F]);
        assert_eq!(varint(128), [0x80, 0x01]);
        assert_eq!(varint(300), [0xAC, 0x02]);
        assert_eq!(varint(u128::from(u64::MAX)).len(), 10);
        assert_eq!(varint(u128::MAX).len(), 19);
    }

    #[test]
    fn zigzag_maps_small_numbers_to_small_numbers() {
        assert_eq!(zigzag(0), 0);
        assert_eq!(zigzag(-1), 1);
        assert_eq!(zigzag(1), 2);
        assert_eq!(zigzag(-2), 3);
        assert_eq!(zigzag(i128::MAX), u128::MAX - 1);
        assert_eq!(zigzag(i128::MIN), u128::MAX);
        for number in [
            0,
            1,
            -1,
            63,
            -64,
            i128::from(i64::MIN),
            i128::MAX,
            i128::MIN,
        ] {
            assert_eq!(unzigzag(zigzag(number)), number);
        }
    }

    #[test]
    fn a_small_file_has_the_documented_layout() {
        let bytes = encode(&Value::Null);
        // magic, version, flags, no names, the tag of `Null`, the checksum.
        assert_eq!(&bytes[..6], b"CVBF\x01\x00");
        assert_eq!(&bytes[6..8], [0x00, TAG_NULL]);
        assert_eq!(bytes.len(), 12);
        let checksum = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        assert_eq!(checksum, crc32(&bytes[..8]));

        let record = Value::Struct(vec![("a".to_string(), Value::UInt(5))]);
        let bytes = encode(&record);
        // one name "a"; a struct of one field: name 0, an unsigned integer 5.
        assert_eq!(
            &bytes[6..bytes.len() - 4],
            [0x01, 0x01, b'a', TAG_STRUCT, 0x01, 0x00, TAG_UINT, 0x05]
        );
    }

    #[test]
    fn names_are_written_once_in_order_of_appearance() {
        let item = |name: &str| Value::Struct(vec![(name.to_string(), Value::Null)]);
        let list = Value::from(vec![item("x"), item("y"), item("x"), item("y"), item("x")]);
        let bytes = encode(&list);
        // Two names: x, y.
        assert_eq!(&bytes[6..12], [0x02, 0x01, b'x', 0x01, b'y', TAG_SEQ]);
        assert_eq!(decode(&bytes), list);
    }

    #[test]
    fn every_kind_of_value_round_trips_exactly() {
        let value = Value::Struct(vec![
            ("null".to_string(), Value::Null),
            ("yes".to_string(), Value::Bool(true)),
            ("no".to_string(), Value::Bool(false)),
            ("int".to_string(), Value::Int(-5)),
            ("same_number_as_uint".to_string(), Value::UInt(5)),
            ("int_min".to_string(), Value::Int(i64::MIN)),
            ("uint_max".to_string(), Value::UInt(u64::MAX)),
            ("i128".to_string(), Value::Int128(i128::MIN)),
            ("u128".to_string(), Value::UInt128(u128::MAX)),
            ("small_i128".to_string(), Value::Int128(7)),
            ("f32".to_string(), Value::F32(0.1)),
            ("f64".to_string(), Value::F64(std::f64::consts::PI)),
            ("negative_zero".to_string(), Value::F64(-0.0)),
            ("infinity".to_string(), Value::F32(f32::INFINITY)),
            ("text".to_string(), Value::from("é😀\u{0}\n")),
            ("bytes".to_string(), Value::Bytes((0..=255).collect())),
            (
                "seq".to_string(),
                Value::from(vec![Value::Null, Value::from(vec![Value::Int(1)])]),
            ),
            (
                "map".to_string(),
                Value::Map(vec![
                    (Value::Int(1), Value::from("one")),
                    (Value::from("k"), Value::Bool(true)),
                ]),
            ),
            ("unit".to_string(), Value::from(EnumValue::unit("Red"))),
            (
                "tuple".to_string(),
                Value::from(EnumValue::tuple("P", vec![Value::Int(1), Value::Null])),
            ),
            (
                "record".to_string(),
                Value::from(EnumValue::structure(
                    "Rect",
                    vec![("w".to_string(), Value::F32(1.0))],
                )),
            ),
            ("empty_seq".to_string(), Value::Seq(Vec::new())),
            ("empty_map".to_string(), Value::Map(Vec::new())),
            ("empty_struct".to_string(), Value::Struct(Vec::new())),
            ("empty_text".to_string(), Value::from("")),
            ("empty_bytes".to_string(), Value::Bytes(Vec::new())),
            // The same name twice is kept.
            ("int".to_string(), Value::Int(6)),
        ]);
        let read = decode(&encode(&value));
        assert_eq!(read, value);
        assert_eq!(read.get("same_number_as_uint"), Some(&Value::UInt(5)));
        assert_eq!(read.get("int"), Some(&Value::Int(-5)));
    }

    #[test]
    fn floats_keep_their_bits() {
        let nan = f64::from_bits(0x7FF8_0000_0000_1234);
        let read = decode(&encode(&Value::F64(nan)));
        match read {
            Value::F64(number) => assert_eq!(number.to_bits(), nan.to_bits()),
            other => panic!("expected an F64, got {other:?}"),
        }
        let read = decode(&encode(&Value::F32(f32::NAN)));
        assert!(matches!(read, Value::F32(number) if number.is_nan()));
        assert_eq!(
            decode(&encode(&Value::F64(f64::NEG_INFINITY))),
            Value::F64(f64::NEG_INFINITY)
        );
    }

    #[test]
    fn the_same_value_gives_the_same_bytes() {
        let value = Value::Struct(vec![
            ("a".to_string(), Value::from(vec![Value::Int(1)])),
            ("b".to_string(), Value::from("x")),
        ]);
        assert_eq!(encode(&value), encode(&value.clone()));
    }

    #[test]
    fn damaged_data_is_refused() {
        let value = Value::Struct(vec![
            ("name".to_string(), Value::from("Ada")),
            (
                "list".to_string(),
                Value::from(vec![Value::Int(1), Value::Int(2)]),
            ),
        ]);
        let bytes = encode(&value);
        for (position, _) in bytes.iter().enumerate() {
            for flip in [0x01_u8, 0x40, 0xFF] {
                let mut damaged = bytes.clone();
                damaged[position] ^= flip;
                assert!(
                    from_bytes(&damaged, &options()).is_err(),
                    "a change of byte {position} was not detected"
                );
            }
        }
        for len in 0..bytes.len() {
            assert!(
                from_bytes(&bytes[..len], &options()).is_err(),
                "a file cut at {len} was accepted"
            );
        }
    }

    #[test]
    fn the_header_is_checked() {
        assert!(error_text(b"CVBF").contains("too short"));
        assert!(error_text(&seal(&[0x00, TAG_NULL])[1..]).contains("magic"));
        let mut other = seal(&[0x00, TAG_NULL]);
        other[0] = b'X';
        assert!(error_text(&other).contains("magic"));
        assert!(error_text(&seal_with(0, 0, &[0x00, TAG_NULL])).contains("version is 0"));
        assert!(error_text(&seal_with(2, 0, &[0x00, TAG_NULL])).contains("newer"));
        assert!(error_text(&seal_with(1, 1, &[0x00, TAG_NULL])).contains("flags"));
        let mut damaged = seal(&[0x00, TAG_NULL]);
        let last = damaged.len() - 1;
        damaged[last] ^= 1;
        assert!(error_text(&damaged).contains("checksum"));
        assert_eq!(decode(&seal(&[0x00, TAG_NULL])), Value::Null);
    }

    #[test]
    fn lying_data_with_a_good_checksum_is_refused() {
        // A sequence that claims 2^40 items.
        let mut payload = vec![0x00, TAG_SEQ];
        payload.extend(varint(1 << 40));
        assert!(matches!(
            from_bytes(&seal(&payload), &options()),
            Err(DeserializeError::Limit(_))
        ));
        let unlimited = BinaryOptions::default().with_limits(Limits::UNLIMITED);
        let err = from_bytes(&seal(&payload), &unlimited).unwrap_err();
        assert!(
            err.to_string()
                .contains("more items than the data can hold")
        );

        // More names than bytes.
        let mut payload = Vec::new();
        payload.extend(varint(1_000_000));
        assert!(from_bytes(&seal(&payload), &unlimited).is_err());

        // A struct whose count needs more bytes than there are.
        let payload = [0x00, TAG_STRUCT, 0x05, 0x00, TAG_NULL];
        assert!(error_text(&seal(&payload)).contains("more items"));
    }

    #[test]
    fn deep_nesting_is_refused_not_overflowed() {
        let mut payload = vec![0x00];
        for _ in 0..5000 {
            payload.extend([TAG_SEQ, 0x01]);
        }
        payload.push(TAG_NULL);
        let err = from_bytes(&seal(&payload), &options()).unwrap_err();
        assert!(
            matches!(err, DeserializeError::Limit(limit) if limit.kind == crate::LimitKind::Depth)
        );
    }

    #[test]
    fn malformed_values_are_refused() {
        // No names; the tag is unknown.
        assert!(error_text(&seal(&[0x00, 0xFF])).contains("unknown tag 0xff"));
        // A struct field with a name index that does not exist.
        assert!(
            error_text(&seal(&[0x00, TAG_STRUCT, 0x01, 0x05, TAG_NULL])).contains("name index")
        );
        // A name that is not UTF-8.
        assert!(error_text(&seal(&[0x01, 0x02, 0xFF, 0xFE, TAG_NULL])).contains("UTF-8"));
        // A string that is not UTF-8.
        assert!(error_text(&seal(&[0x00, TAG_STRING, 0x01, 0xFF])).contains("UTF-8"));
        // A string that is cut off.
        assert!(error_text(&seal(&[0x00, TAG_STRING, 0x05, b'a'])).contains("ends too early"));
        // A byte after the value.
        assert!(error_text(&seal(&[0x00, TAG_NULL, 0x00])).contains("after the value"));
        // Nothing where a value should be.
        assert!(error_text(&seal(&[0x00])).contains("ends too early"));
        // A float that is cut off.
        assert!(error_text(&seal(&[0x00, TAG_F64, 0x00, 0x00])).contains("ends too early"));
    }

    #[test]
    fn numbers_must_be_shortest_and_fit() {
        // 0 written with two bytes.
        assert!(error_text(&seal(&[0x00, TAG_UINT, 0x80, 0x00])).contains("shortest"));
        // 21 bytes that all say that more follow.
        let mut payload = vec![0x00, TAG_UINT128];
        payload.extend([0xFF; 20]);
        assert!(error_text(&seal(&payload)).contains("too big"));
        // The 19th byte may only hold two bits.
        let mut payload = vec![0x00, TAG_UINT128];
        payload.extend([0xFF; 18]);
        payload.push(0x04);
        assert!(error_text(&seal(&payload)).contains("too big"));
        // 2^64 does not fit an `UInt`; zigzagged, 2^65 is 2^64, which does not fit an `Int`.
        let mut payload = vec![0x00, TAG_UINT];
        payload.extend(varint(1 << 64));
        assert!(error_text(&seal(&payload)).contains("does not fit"));
        let mut payload = vec![0x00, TAG_INT];
        payload.extend(varint(1 << 65));
        assert!(error_text(&seal(&payload)).contains("does not fit"));
        // The widest numbers are fine in the wide kinds.
        let mut payload = vec![0x00, TAG_UINT128];
        payload.extend(varint(u128::MAX));
        assert_eq!(decode(&seal(&payload)), Value::UInt128(u128::MAX));
    }

    #[test]
    fn limits_apply_while_reading_and_writing() {
        let value = Value::from(vec![Value::from("abcd"), Value::Null, Value::Null]);
        let bytes = encode(&value);
        let tight = |limits: Limits| BinaryOptions::default().with_limits(limits);
        assert!(matches!(
            from_bytes(&bytes, &tight(Limits::DEFAULT.with_max_blob_len(3))),
            Err(DeserializeError::Limit(_))
        ));
        assert!(matches!(
            from_bytes(&bytes, &tight(Limits::DEFAULT.with_max_collection_len(2))),
            Err(DeserializeError::Limit(_))
        ));
        assert!(matches!(
            from_bytes(&bytes, &tight(Limits::DEFAULT.with_max_total_nodes(3))),
            Err(DeserializeError::Limit(_))
        ));
        assert!(matches!(
            from_bytes(&bytes, &tight(Limits::DEFAULT.with_max_depth(1))),
            Err(DeserializeError::Limit(_))
        ));
        let err = to_bytes(&value, &tight(Limits::DEFAULT.with_max_depth(1))).unwrap_err();
        assert!(matches!(err, SerializeError::Limit(_)));
    }

    /// A small deterministic generator, so the tests need no dependency.
    struct Rng(u64);

    impl Rng {
        fn next_u64(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0 >> 33
        }

        fn below(&mut self, bound: u64) -> u64 {
            self.next_u64() % bound
        }

        fn text(&mut self) -> String {
            let len = self.below(6);
            (0..len)
                .map(|_| match self.below(4) {
                    0 => 'é',
                    1 => '😀',
                    _ => char::from(b'a' + u8::try_from(self.below(26)).unwrap_or(0)),
                })
                .collect()
        }

        fn name(&mut self) -> String {
            ["id", "name", "pos", "items", "x"][usize::try_from(self.below(5)).unwrap_or(0)]
                .to_string()
        }

        fn value(&mut self, depth: usize) -> Value {
            let kinds = if depth >= 4 { 11 } else { 17 };
            match self.below(kinds) {
                0 => Value::Null,
                1 => Value::Bool(self.below(2) == 1),
                2 => Value::Int((self.next_u64() as i64).wrapping_sub(1 << 30)),
                3 => Value::UInt((self.next_u64() << 31) | self.next_u64()),
                4 => {
                    Value::Int128((i128::from(self.next_u64()) << 64) - i128::from(self.next_u64()))
                }
                5 => Value::UInt128(
                    (u128::from(self.next_u64()) << 90) | u128::from(self.next_u64()),
                ),
                6 => Value::F32(f32::from_bits(
                    0x3F80_0000 + (self.next_u64() as u32 & 0xFFFF),
                )),
                7 => Value::F64(self.below(1000) as f64 / 8.0),
                8 => Value::String(self.text()),
                9 => Value::Bytes((0..self.below(8)).map(|n| n as u8).collect()),
                10 => Value::from(EnumValue::unit(self.name())),
                11 | 12 => {
                    let len = self.below(4);
                    Value::Seq((0..len).map(|_| self.value(depth + 1)).collect())
                }
                13 => {
                    let len = self.below(3);
                    Value::Map(
                        (0..len)
                            .map(|_| (self.value(depth + 1), self.value(depth + 1)))
                            .collect(),
                    )
                }
                14 => {
                    let len = self.below(4);
                    Value::Struct(
                        (0..len)
                            .map(|_| (self.name(), self.value(depth + 1)))
                            .collect(),
                    )
                }
                15 => {
                    let len = self.below(3);
                    let items = (0..len).map(|_| self.value(depth + 1)).collect();
                    Value::from(EnumValue::tuple(self.name(), items))
                }
                _ => {
                    let len = self.below(3);
                    let fields = (0..len)
                        .map(|_| (self.name(), self.value(depth + 1)))
                        .collect();
                    Value::from(EnumValue::structure(self.name(), fields))
                }
            }
        }
    }

    fn rounds() -> usize {
        if cfg!(miri) { 12 } else { 400 }
    }

    #[test]
    fn random_values_round_trip() {
        let mut rng = Rng(0x00C0_FFEE);
        for round in 0..rounds() {
            let value = rng.value(0);
            let bytes = encode(&value);
            assert_eq!(decode(&bytes), value, "round {round}");
            assert_eq!(encode(&decode(&bytes)), bytes, "round {round}");
        }
    }

    #[test]
    fn random_changes_never_panic() {
        let mut rng = Rng(0xBAD_5EED);
        for _ in 0..rounds() {
            let value = rng.value(0);
            let bytes = encode(&value);
            let payload = &bytes[HEADER_LEN..bytes.len() - CRC_LEN];
            for _ in 0..8 {
                let mut changed = payload.to_vec();
                let edits = 1 + rng.below(3);
                for _ in 0..edits {
                    if changed.is_empty() {
                        break;
                    }
                    let at = usize::try_from(rng.below(changed.len() as u64)).unwrap_or(0);
                    changed[at] = rng.next_u64() as u8;
                }
                if rng.below(4) == 0 {
                    let keep = usize::try_from(rng.below(changed.len() as u64 + 1)).unwrap_or(0);
                    changed.truncate(keep);
                }
                // The checksum is made right, so the reader has to cope with the content.
                let _ = from_bytes(&seal(&changed), &options());
            }
        }
    }
}
