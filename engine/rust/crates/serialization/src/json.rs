//! The JSON text format.
//!
//! JSON is the human-readable format of the engine: scenes, assets and settings that people read, diff and
//! merge. It is written from a [`Value`] and read into a [`Value`]; the typed layers ([`to_value`](crate::to_value),
//! [`from_value`](crate::from_value)) sit on top, and [`write_document`] and [`read_document`] put the two
//! together.
//!
//! # How a [`Value`] is written
//!
//! | `Value` | JSON |
//! |:--------|:-----|
//! | `Null`, `Bool` | `null`, `true`, `false` |
//! | `Int`, `UInt`, `Int128`, `UInt128` | an integer literal (the 128-bit kinds too: other tools may lose digits) |
//! | `F32`, `F64` | the shortest decimal that reads back as the same float (`1.0`, `0.1`, `1e21`) |
//! | `String` | a string; `"`, `\` and control characters are escaped, everything else stays UTF-8 |
//! | `Bytes` | a string of standard padded Base64 |
//! | `Seq` | an array |
//! | `Struct` | an object with the fields in order |
//! | `Map` | an object when every key is a string, else an array of `[key, value]` pairs |
//! | `Enum` | a unit variant is a string, `{"Variant": value}` for one field, `{"Variant": [..]}` for several, `{"Variant": {..}}` for named fields |
//!
//! JSON does not say which integer kind or which float width a number has, and an object can be a struct or a map:
//! reading a [`Value`] from text gives `Int` (or `UInt`, `Int128`, `UInt128` when the number does not fit), `F64`,
//! `Struct` and `String`, and the typed reader ([`from_value`](crate::from_value)) turns those into what the type
//! needs. So `parse(write(v)) == v` holds for the text, not always for the `Value`.
//!
//! # The reader
//!
//! The reader is strict (RFC 8259): no comments, no trailing commas, no `NaN`, no leading zeros, no invalid
//! escapes or lone surrogates, no text after the value. Errors say the line and the column. A BOM is skipped.
//! The [`Limits`] are checked while reading, so a hostile file cannot make the reader recurse or allocate beyond
//! them. Duplicate keys in an object are an error unless [`DuplicateKeys::Allow`] says otherwise.
//!
//! # Documents
//!
//! A file is a *document*: an object with a `format` (always `"coreverse-data"`), a `version` (the version of
//! the format, 1) and the `data`:
//!
//! ```json
//! {
//!   "format": "coreverse-data",
//!   "version": 1,
//!   "data": { "name": "Ada", "level": 7 }
//! }
//! ```

use std::collections::HashSet;
use std::fmt::Write as _;

use reflection::{Reflect, TypeRegistry, Typed};

use crate::base64;
use crate::error::{DeserializeError, DeserializeResult, SerializeError, SerializeResult};
use crate::limits::Limits;
use crate::read::{Loaded, ReadOptions, from_tagged_value_with, from_value_with};
use crate::value::{EnumData, Value};
use crate::write::{WriteOptions, to_tagged_value_with, to_value_with};

/// The value of the `format` field of a document.
pub const FORMAT_NAME: &str = "coreverse-data";

/// The version of the document format this crate writes and the newest it reads.
pub const FORMAT_VERSION: u32 = 1;

/// What the writer does with a float that has no JSON form: `NaN` and the infinities.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum NonFinite {
    /// An error ([`SerializeError::Unsupported`]).
    #[default]
    Error,
    /// The strings `"NaN"`, `"Infinity"` and `"-Infinity"`; the typed reader reads floats from them.
    AsStrings,
}

/// What the reader does with an object that has the same key twice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum DuplicateKeys {
    /// An error: the same key twice is ambiguous, and tools do not agree on which one wins.
    #[default]
    Error,
    /// Keep both, in order ([`Value::get`] finds the first).
    Allow,
}

/// Options of the JSON functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct JsonOptions {
    /// Whether the writer indents and puts every item on its own line. Arrays of scalars stay on one line.
    pub pretty: bool,
    /// The number of spaces per level when `pretty`.
    pub indent: u8,
    /// The limits the data must stay within, for writing and for reading.
    pub limits: Limits,
    /// What the writer does with `NaN` and the infinities.
    pub non_finite: NonFinite,
    /// What the reader does with an object that has a key twice.
    pub duplicate_keys: DuplicateKeys,
    /// For [`read_document`] and [`read_tagged_document`]: whether a field the type does not know is an error
    /// (see [`ReadOptions::strict`]).
    pub strict: bool,
}

impl Default for JsonOptions {
    /// Pretty with two spaces, the default [`Limits`], and the strict choices of the enums.
    fn default() -> Self {
        Self {
            pretty: true,
            indent: 2,
            limits: Limits::DEFAULT,
            non_finite: NonFinite::Error,
            duplicate_keys: DuplicateKeys::Error,
            strict: false,
        }
    }
}

impl JsonOptions {
    /// The default options, but without any whitespace.
    #[must_use]
    pub fn compact() -> Self {
        Self {
            pretty: false,
            ..Self::default()
        }
    }

    /// The same options with another [`pretty`](JsonOptions::pretty).
    #[must_use]
    pub const fn with_pretty(mut self, pretty: bool) -> Self {
        self.pretty = pretty;
        self
    }

    /// The same options with another [`indent`](JsonOptions::indent).
    #[must_use]
    pub const fn with_indent(mut self, indent: u8) -> Self {
        self.indent = indent;
        self
    }

    /// The same options with other [`limits`](JsonOptions::limits).
    #[must_use]
    pub const fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// The same options with another [`non_finite`](JsonOptions::non_finite).
    #[must_use]
    pub const fn with_non_finite(mut self, non_finite: NonFinite) -> Self {
        self.non_finite = non_finite;
        self
    }

    /// The same options with another [`duplicate_keys`](JsonOptions::duplicate_keys).
    #[must_use]
    pub const fn with_duplicate_keys(mut self, duplicate_keys: DuplicateKeys) -> Self {
        self.duplicate_keys = duplicate_keys;
        self
    }

    /// The same options with another [`strict`](JsonOptions::strict).
    #[must_use]
    pub const fn with_strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }
}

/// A document read from text: the version of the format and the data.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Document {
    /// The version of the document format the file says it has.
    pub version: u32,
    /// The data.
    pub data: Value,
}

// ---------------------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------------------

/// Writes a [`Value`] as JSON, without the header of a document.
///
/// # Errors
///
/// [`SerializeError::Limit`] if the value is over `options.limits`; [`SerializeError::Unsupported`] for a
/// `NaN` or an infinity when `options.non_finite` is [`NonFinite::Error`].
pub fn to_string(value: &Value, options: &JsonOptions) -> SerializeResult<String> {
    options.limits.check_value(value)?;
    let mut writer = Writer {
        out: String::new(),
        options,
    };
    writer.write_value(value, 0)?;
    Ok(writer.out)
}

/// Writes a [`Value`] as a JSON document: the `format`, the `version` ([`FORMAT_VERSION`]) and the `data`. In
/// the pretty form the text ends with a newline.
///
/// # Errors
///
/// See [`to_string`].
pub fn to_document_string(value: &Value, options: &JsonOptions) -> SerializeResult<String> {
    options.limits.check_value(value)?;
    let mut writer = Writer {
        out: String::new(),
        options,
    };
    writer.write_container('{', '}', 0, 3, |w, index| match index {
        0 => {
            w.write_key("format");
            w.write_string(FORMAT_NAME);
            Ok(())
        }
        1 => {
            w.write_key("version");
            let _ = write!(w.out, "{FORMAT_VERSION}");
            Ok(())
        }
        _ => {
            w.write_key("data");
            w.write_value(value, 1)
        }
    })?;
    if options.pretty {
        writer.out.push('\n');
    }
    Ok(writer.out)
}

/// Writes a reflected value as a JSON document ([`to_value_with`] and [`to_document_string`]).
///
/// # Errors
///
/// The errors of [`to_value_with`] and [`to_document_string`].
pub fn write_document(
    registry: &TypeRegistry,
    value: &dyn Reflect,
    options: &JsonOptions,
) -> SerializeResult<String> {
    let written = to_value_with(registry, value, &write_options(options))?;
    to_document_string(&written, options)
}

/// Writes a reflected value as a JSON document whose data names its type ([`to_tagged_value_with`]), for
/// files that can hold values of different types.
///
/// # Errors
///
/// The errors of [`to_tagged_value_with`] and [`to_document_string`].
pub fn write_tagged_document(
    registry: &TypeRegistry,
    value: &dyn Reflect,
    options: &JsonOptions,
) -> SerializeResult<String> {
    let written = to_tagged_value_with(registry, value, &write_options(options))?;
    to_document_string(&written, options)
}

fn write_options(options: &JsonOptions) -> WriteOptions {
    WriteOptions::default().with_limits(options.limits)
}

/// Whether a value is written on one line: everything but containers (a unit variant is a string).
fn is_scalar(value: &Value) -> bool {
    match value {
        Value::Seq(_) | Value::Map(_) | Value::Struct(_) => false,
        Value::Enum(variant) => matches!(variant.data, EnumData::Unit),
        _ => true,
    }
}

struct Writer<'o> {
    out: String,
    options: &'o JsonOptions,
}

impl Writer<'_> {
    /// A new line and the indentation of `depth` levels, in the pretty form; nothing otherwise.
    fn newline(&mut self, depth: usize) {
        if self.options.pretty {
            self.out.push('\n');
            for _ in 0..depth * usize::from(self.options.indent) {
                self.out.push(' ');
            }
        }
    }

    fn write_string(&mut self, text: &str) {
        self.out.push('"');
        for ch in text.chars() {
            match ch {
                '"' => self.out.push_str("\\\""),
                '\\' => self.out.push_str("\\\\"),
                '\n' => self.out.push_str("\\n"),
                '\r' => self.out.push_str("\\r"),
                '\t' => self.out.push_str("\\t"),
                '\u{8}' => self.out.push_str("\\b"),
                '\u{c}' => self.out.push_str("\\f"),
                control if control < '\u{20}' => {
                    let _ = write!(self.out, "\\u{:04x}", u32::from(control));
                }
                other => self.out.push(other),
            }
        }
        self.out.push('"');
    }

    /// A key and the colon after it.
    fn write_key(&mut self, key: &str) {
        self.write_string(key);
        self.out.push(':');
        if self.options.pretty {
            self.out.push(' ');
        }
    }

    /// A float that has no JSON form: an error or a string.
    fn write_non_finite(&mut self, number: f64) -> SerializeResult<()> {
        match self.options.non_finite {
            NonFinite::AsStrings => {
                let text = if number.is_nan() {
                    "NaN"
                } else if number > 0.0 {
                    "Infinity"
                } else {
                    "-Infinity"
                };
                self.write_string(text);
                Ok(())
            }
            NonFinite::Error => Err(SerializeError::unsupported(format!(
                "the float {number} has no JSON form"
            ))),
        }
    }

    /// A container: `len` entries, each written by `entry`, between `open` and `close`.
    fn write_container(
        &mut self,
        open: char,
        close: char,
        depth: usize,
        len: usize,
        mut entry: impl FnMut(&mut Self, usize) -> SerializeResult<()>,
    ) -> SerializeResult<()> {
        self.out.push(open);
        if len > 0 {
            for index in 0..len {
                if index > 0 {
                    self.out.push(',');
                }
                self.newline(depth + 1);
                entry(self, index)?;
            }
            self.newline(depth);
        }
        self.out.push(close);
        Ok(())
    }

    fn write_seq(&mut self, items: &[Value], depth: usize) -> SerializeResult<()> {
        if self.options.pretty && !items.is_empty() && items.iter().all(is_scalar) {
            self.out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    self.out.push_str(", ");
                }
                self.write_value(item, depth + 1)?;
            }
            self.out.push(']');
            return Ok(());
        }
        self.write_container('[', ']', depth, items.len(), |w, index| {
            w.write_value(&items[index], depth + 1)
        })
    }

    fn write_fields(&mut self, fields: &[(String, Value)], depth: usize) -> SerializeResult<()> {
        self.write_container('{', '}', depth, fields.len(), |w, index| {
            let (name, item) = &fields[index];
            w.write_key(name);
            w.write_value(item, depth + 1)
        })
    }

    fn write_value(&mut self, value: &Value, depth: usize) -> SerializeResult<()> {
        match value {
            Value::Null => self.out.push_str("null"),
            Value::Bool(flag) => self.out.push_str(if *flag { "true" } else { "false" }),
            Value::Int(number) => {
                let _ = write!(self.out, "{number}");
            }
            Value::UInt(number) => {
                let _ = write!(self.out, "{number}");
            }
            Value::Int128(number) => {
                let _ = write!(self.out, "{number}");
            }
            Value::UInt128(number) => {
                let _ = write!(self.out, "{number}");
            }
            Value::F32(number) => {
                if number.is_finite() {
                    let _ = write!(self.out, "{number:?}");
                } else {
                    self.write_non_finite(f64::from(*number))?;
                }
            }
            Value::F64(number) => {
                if number.is_finite() {
                    let _ = write!(self.out, "{number:?}");
                } else {
                    self.write_non_finite(*number)?;
                }
            }
            Value::String(text) => self.write_string(text),
            Value::Bytes(bytes) => self.write_string(&base64::encode(bytes)),
            Value::Seq(items) => self.write_seq(items, depth)?,
            Value::Struct(fields) => self.write_fields(fields, depth)?,
            Value::Map(entries) => {
                if entries
                    .iter()
                    .all(|(key, _)| matches!(key, Value::String(_)))
                {
                    self.write_container('{', '}', depth, entries.len(), |w, index| {
                        let (key, item) = &entries[index];
                        if let Value::String(name) = key {
                            w.write_key(name);
                        }
                        w.write_value(item, depth + 1)
                    })?;
                } else {
                    self.write_container('[', ']', depth, entries.len(), |w, index| {
                        let (key, item) = &entries[index];
                        w.out.push('[');
                        w.write_value(key, depth + 2)?;
                        w.out.push(',');
                        if w.options.pretty {
                            w.out.push(' ');
                        }
                        w.write_value(item, depth + 2)?;
                        w.out.push(']');
                        Ok(())
                    })?;
                }
            }
            Value::Enum(variant) => match &variant.data {
                EnumData::Unit => self.write_string(&variant.variant),
                EnumData::Tuple(items) => {
                    self.write_container('{', '}', depth, 1, |w, _| {
                        w.write_key(&variant.variant);
                        if items.len() == 1 {
                            w.write_value(&items[0], depth + 1)
                        } else {
                            w.write_seq(items, depth + 1)
                        }
                    })?;
                }
                EnumData::Struct(fields) => {
                    self.write_container('{', '}', depth, 1, |w, _| {
                        w.write_key(&variant.variant);
                        w.write_fields(fields, depth + 1)
                    })?;
                }
            },
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------------------

/// Reads JSON text as a [`Value`], without the header of a document. A leading BOM is skipped.
///
/// Numbers become `Int` if they are integers that fit an `i64`, else `UInt`, `Int128` or `UInt128`, and `F64`
/// if they have a fraction or an exponent; objects become `Struct`; strings become `String`.
///
/// # Errors
///
/// A [`DeserializeError::Other`] that says the line and the column of the first problem, or a
/// [`DeserializeError::Limit`] if the text goes over `options.limits`.
pub fn from_str(text: &str, options: &JsonOptions) -> DeserializeResult<Value> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut parser = Parser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
        options,
        nodes: 0,
    };
    parser.skip_whitespace();
    let value = parser.parse_value(1)?;
    parser.skip_whitespace();
    if parser.pos < parser.bytes.len() {
        return Err(parser.error("unexpected characters after the value"));
    }
    Ok(value)
}

/// Reads JSON from bytes, which must be UTF-8 (see [`from_str`]).
///
/// # Errors
///
/// See [`from_str`]; also an error if `bytes` is not valid UTF-8.
pub fn from_slice(bytes: &[u8], options: &JsonOptions) -> DeserializeResult<Value> {
    match std::str::from_utf8(bytes) {
        Ok(text) => from_str(text, options),
        Err(err) => Err(DeserializeError::other(format!(
            "invalid JSON: the input is not UTF-8 (valid up to byte {})",
            err.valid_up_to()
        ))),
    }
}

/// Reads a JSON document: the object with `format`, `version` and `data`. Other fields are ignored.
///
/// # Errors
///
/// The errors of [`from_str`]; an error if the text is not an object, if `format` is not
/// [`FORMAT_NAME`], if `version` is not a number from 1 to [`FORMAT_VERSION`] (a newer file needs a newer
/// engine), or [`DeserializeError::MissingField`] if a field is missing.
pub fn from_document_str(text: &str, options: &JsonOptions) -> DeserializeResult<Document> {
    let value = from_str(text, options)?;
    let kind = value.kind();
    let Value::Struct(fields) = value else {
        return Err(DeserializeError::wrong_kind("JSON document", kind));
    };
    let mut format = None;
    let mut version = None;
    let mut data = None;
    for (name, field) in fields {
        match name.as_str() {
            "format" => format = Some(field),
            "version" => version = Some(field),
            "data" => data = Some(field),
            _ => {}
        }
    }
    let format = format.ok_or_else(|| DeserializeError::missing_field("format"))?;
    if format.as_str() != Some(FORMAT_NAME) {
        return Err(DeserializeError::other(format!(
            "not a Coreverse data document: `format` is not `{FORMAT_NAME}`"
        )));
    }
    let version = version.ok_or_else(|| DeserializeError::missing_field("version"))?;
    let version = version
        .as_u64()
        .and_then(|number| u32::try_from(number).ok())
        .filter(|number| *number >= 1)
        .ok_or_else(|| DeserializeError::other("`version` is not a positive number"))?;
    if version > FORMAT_VERSION {
        return Err(DeserializeError::other(format!(
            "the document has version {version}, newer than the {FORMAT_VERSION} this engine reads"
        )));
    }
    let data = data.ok_or_else(|| DeserializeError::missing_field("data"))?;
    Ok(Document { version, data })
}

/// Reads a JSON document into a value of type `T` ([`from_document_str`] and [`from_value_with`]).
///
/// # Errors
///
/// The errors of [`from_document_str`] and [`from_value_with`].
pub fn read_document<T: Typed>(
    registry: &TypeRegistry,
    text: &str,
    options: &JsonOptions,
) -> DeserializeResult<Loaded<T>> {
    let document = from_document_str(text, options)?;
    from_value_with::<T>(registry, &document.data, &read_options(options))
}

/// Reads a JSON document whose data names its type (what [`write_tagged_document`] writes)
/// ([`from_document_str`] and [`from_tagged_value_with`]).
///
/// # Errors
///
/// The errors of [`from_document_str`] and [`from_tagged_value_with`].
pub fn read_tagged_document(
    registry: &TypeRegistry,
    text: &str,
    options: &JsonOptions,
) -> DeserializeResult<Loaded<Box<dyn Reflect>>> {
    let document = from_document_str(text, options)?;
    from_tagged_value_with(registry, &document.data, &read_options(options))
}

fn read_options(options: &JsonOptions) -> ReadOptions {
    ReadOptions::default()
        .with_limits(options.limits)
        .with_strict(options.strict)
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    options: &'a JsonOptions,
    nodes: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    /// An error at the current position: line and column (in characters), counted from 1.
    fn error(&self, message: &str) -> DeserializeError {
        let before = self.text.get(..self.pos).unwrap_or(self.text);
        let line = before.bytes().filter(|byte| *byte == b'\n').count() + 1;
        let column = before
            .rsplit('\n')
            .next()
            .map_or(0, |last| last.chars().count())
            + 1;
        DeserializeError::other(format!(
            "invalid JSON at line {line}, column {column}: {message}"
        ))
    }

    /// `message` and what is at the current position.
    fn found(&self, message: &str) -> DeserializeError {
        match self
            .text
            .get(self.pos..)
            .and_then(|rest| rest.chars().next())
        {
            Some(ch) => self.error(&format!("{message}, found `{}`", ch.escape_debug())),
            None => self.error(&format!("{message}, found the end of the input")),
        }
    }

    fn parse_value(&mut self, depth: usize) -> DeserializeResult<Value> {
        self.nodes += 1;
        self.options.limits.check_total_nodes(self.nodes)?;
        self.options.limits.check_depth(depth)?;
        match self.peek() {
            Some(b'n') => self.parse_word("null", Value::Null),
            Some(b't') => self.parse_word("true", Value::Bool(true)),
            Some(b'f') => self.parse_word("false", Value::Bool(false)),
            Some(b'"') => self.parse_string().map(Value::String),
            Some(b'[') => self.parse_array(depth),
            Some(b'{') => self.parse_object(depth),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            _ => Err(self.found("expected a value")),
        }
    }

    fn parse_word(&mut self, word: &str, value: Value) -> DeserializeResult<Value> {
        if self.bytes[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(value)
        } else {
            Err(self.error(&format!("expected `{word}`")))
        }
    }

    fn parse_array(&mut self, depth: usize) -> DeserializeResult<Value> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_whitespace();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Value::Seq(items));
        }
        loop {
            items.push(self.parse_value(depth + 1)?);
            self.options.limits.check_collection_len(items.len())?;
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_whitespace();
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Value::Seq(items));
                }
                _ => return Err(self.found("expected `,` or `]`")),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> DeserializeResult<Value> {
        self.pos += 1;
        let mut fields: Vec<(String, Value)> = Vec::new();
        self.skip_whitespace();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Value::Struct(fields));
        }
        loop {
            if self.peek() != Some(b'"') {
                return Err(self.found("expected a string key"));
            }
            let key = self.parse_string()?;
            self.skip_whitespace();
            if self.peek() != Some(b':') {
                return Err(self.found("expected `:`"));
            }
            self.pos += 1;
            self.skip_whitespace();
            let value = self.parse_value(depth + 1)?;
            fields.push((key, value));
            self.options.limits.check_collection_len(fields.len())?;
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_whitespace();
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.found("expected `,` or `}`")),
            }
        }
        if self.options.duplicate_keys == DuplicateKeys::Error {
            let mut seen = HashSet::with_capacity(fields.len());
            for (name, _) in &fields {
                if !seen.insert(name.as_str()) {
                    return Err(self.error(&format!("the key `{name}` occurs twice")));
                }
            }
        }
        Ok(Value::Struct(fields))
    }

    fn parse_string(&mut self) -> DeserializeResult<String> {
        self.pos += 1;
        let mut out = String::new();
        let mut run_start = self.pos;
        loop {
            match self.peek() {
                None => return Err(self.error("the string is not closed")),
                Some(b'"') => {
                    out.push_str(&self.text[run_start..self.pos]);
                    self.pos += 1;
                    break;
                }
                Some(b'\\') => {
                    out.push_str(&self.text[run_start..self.pos]);
                    self.pos += 1;
                    let Some(escape) = self.peek() else {
                        return Err(self.error("the string is not closed"));
                    };
                    self.pos += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => out.push(self.parse_unicode_escape()?),
                        _ => {
                            self.pos -= 1;
                            return Err(self.error("invalid escape sequence"));
                        }
                    }
                    run_start = self.pos;
                }
                Some(byte) if byte < 0x20 => {
                    return Err(self.error("a control character must be escaped in a string"));
                }
                Some(_) => self.pos += 1,
            }
        }
        self.options.limits.check_blob_len(out.len())?;
        Ok(out)
    }

    /// The character of `\uXXXX` (the `\u` is read), with the low surrogate of a pair.
    fn parse_unicode_escape(&mut self) -> DeserializeResult<char> {
        let first = self.parse_hex4()?;
        let code = match first {
            0xD800..=0xDBFF => {
                if !self.bytes[self.pos..].starts_with(b"\\u") {
                    return Err(self.error("a high surrogate needs a low surrogate after it"));
                }
                self.pos += 2;
                let second = self.parse_hex4()?;
                if !(0xDC00..=0xDFFF).contains(&second) {
                    return Err(self.error("a high surrogate needs a low surrogate after it"));
                }
                0x1_0000 + ((first - 0xD800) << 10) + (second - 0xDC00)
            }
            0xDC00..=0xDFFF => {
                return Err(self.error("a low surrogate needs a high surrogate before it"));
            }
            other => other,
        };
        char::from_u32(code).ok_or_else(|| self.error("invalid Unicode escape"))
    }

    fn parse_hex4(&mut self) -> DeserializeResult<u32> {
        let mut value = 0_u32;
        for _ in 0..4 {
            let digit = match self.peek() {
                Some(byte @ b'0'..=b'9') => byte - b'0',
                Some(byte @ b'a'..=b'f') => byte - b'a' + 10,
                Some(byte @ b'A'..=b'F') => byte - b'A' + 10,
                _ => return Err(self.found("expected four hexadecimal digits")),
            };
            value = value * 16 + u32::from(digit);
            self.pos += 1;
        }
        Ok(value)
    }

    /// Skips digits; the number of them.
    fn skip_digits(&mut self) -> usize {
        let start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        self.pos - start
    }

    fn parse_number(&mut self) -> DeserializeResult<Value> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.skip_digits();
            }
            _ => return Err(self.found("expected a digit")),
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if self.skip_digits() == 0 {
                return Err(self.found("expected a digit after the point"));
            }
            is_float = true;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if self.skip_digits() == 0 {
                return Err(self.found("expected a digit in the exponent"));
            }
            is_float = true;
        }
        let literal = &self.text[start..self.pos];
        if is_float {
            return match literal.parse::<f64>() {
                Ok(number) if number.is_finite() => Ok(Value::F64(number)),
                _ => Err(self.error("the number is out of range")),
            };
        }
        if let Ok(number) = literal.parse::<i128>() {
            return Ok(if let Ok(small) = i64::try_from(number) {
                Value::Int(small)
            } else if let Ok(unsigned) = u64::try_from(number) {
                Value::UInt(unsigned)
            } else {
                Value::Int128(number)
            });
        }
        match literal.parse::<u128>() {
            Ok(number) => Ok(Value::UInt128(number)),
            Err(_) => Err(self.error("the number is out of range")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::EnumValue;

    fn compact(value: &Value) -> String {
        to_string(value, &JsonOptions::compact()).unwrap()
    }

    fn parse(text: &str) -> Value {
        from_str(text, &JsonOptions::default()).unwrap()
    }

    fn parse_error(text: &str) -> String {
        from_str(text, &JsonOptions::default())
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn scalars_are_written() {
        assert_eq!(compact(&Value::Null), "null");
        assert_eq!(compact(&Value::Bool(true)), "true");
        assert_eq!(compact(&Value::Int(-5)), "-5");
        assert_eq!(compact(&Value::UInt(u64::MAX)), "18446744073709551615");
        assert_eq!(compact(&Value::Int128(i128::MIN)), i128::MIN.to_string());
        assert_eq!(compact(&Value::UInt128(u128::MAX)), u128::MAX.to_string());
        assert_eq!(compact(&Value::F64(1.0)), "1.0");
        assert_eq!(compact(&Value::F32(0.1)), "0.1");
        assert_eq!(compact(&Value::F64(1e21)), "1e21");
        assert_eq!(compact(&Value::F64(-0.0)), "-0.0");
        assert_eq!(compact(&Value::F64(1.5e-7)), "1.5e-7");
    }

    #[test]
    fn strings_are_escaped() {
        let text = Value::from("a\"b\\c\nd\te\u{1}é😀");
        assert_eq!(compact(&text), "\"a\\\"b\\\\c\\nd\\te\\u0001é😀\"");
        assert_eq!(compact(&Value::from("\u{8}\u{c}\r")), "\"\\b\\f\\r\"");
    }

    #[test]
    fn bytes_are_written_as_base64() {
        assert_eq!(compact(&Value::Bytes(b"foo".to_vec())), "\"Zm9v\"");
        assert_eq!(compact(&Value::Bytes(Vec::new())), "\"\"");
    }

    #[test]
    fn containers_are_written() {
        let seq = Value::from(vec![Value::Int(1), Value::UInt(2)]);
        assert_eq!(compact(&seq), "[1,2]");
        let record = Value::Struct(vec![
            ("a".to_string(), Value::Int(1)),
            ("b".to_string(), Value::from("x")),
        ]);
        assert_eq!(compact(&record), "{\"a\":1,\"b\":\"x\"}");
        assert_eq!(compact(&Value::Seq(Vec::new())), "[]");
        assert_eq!(compact(&Value::Struct(Vec::new())), "{}");
        assert_eq!(compact(&Value::Map(Vec::new())), "{}");
    }

    #[test]
    fn maps_are_objects_or_pairs() {
        let by_name = Value::Map(vec![(Value::from("k"), Value::Bool(true))]);
        assert_eq!(compact(&by_name), "{\"k\":true}");
        let by_number = Value::Map(vec![
            (Value::Int(1), Value::Bool(true)),
            (Value::Int(2), Value::Bool(false)),
        ]);
        assert_eq!(compact(&by_number), "[[1,true],[2,false]]");
    }

    #[test]
    fn enums_are_strings_or_tagged_objects() {
        assert_eq!(compact(&Value::from(EnumValue::unit("Red"))), "\"Red\"");
        let one = EnumValue::tuple("Circle", vec![Value::F32(0.5)]);
        assert_eq!(compact(&Value::from(one)), "{\"Circle\":0.5}");
        let two = EnumValue::tuple("P", vec![Value::Int(1), Value::Int(2)]);
        assert_eq!(compact(&Value::from(two)), "{\"P\":[1,2]}");
        let none = EnumValue::tuple("P", Vec::new());
        assert_eq!(compact(&Value::from(none)), "{\"P\":[]}");
        let record = EnumValue::structure(
            "Rect",
            vec![
                ("w".to_string(), Value::F32(1.0)),
                ("h".to_string(), Value::F32(2.0)),
            ],
        );
        assert_eq!(
            compact(&Value::from(record)),
            "{\"Rect\":{\"w\":1.0,\"h\":2.0}}"
        );
    }

    #[test]
    fn the_pretty_form_indents() {
        let value = Value::Struct(vec![
            ("a".to_string(), Value::Int(1)),
            (
                "b".to_string(),
                Value::from(vec![Value::Int(1), Value::Int(2)]),
            ),
            (
                "c".to_string(),
                Value::Struct(vec![("d".to_string(), Value::Null)]),
            ),
            ("e".to_string(), Value::Seq(Vec::new())),
            (
                "f".to_string(),
                Value::from(vec![Value::from(vec![Value::Int(1)])]),
            ),
        ]);
        let expected = "{\n  \"a\": 1,\n  \"b\": [1, 2],\n  \"c\": {\n    \"d\": null\n  },\n  \"e\": [],\n  \"f\": [\n    [1]\n  ]\n}";
        assert_eq!(
            to_string(&value, &JsonOptions::default()).unwrap(),
            expected
        );
        let wide = JsonOptions::default().with_indent(4);
        assert!(to_string(&value, &wide).unwrap().contains("\n    \"a\": 1"));
    }

    #[test]
    fn non_finite_floats_are_an_error_or_strings() {
        let nan = Value::F64(f64::NAN);
        let err = to_string(&nan, &JsonOptions::compact()).unwrap_err();
        assert!(matches!(err, SerializeError::Unsupported { .. }));
        let as_text = JsonOptions::compact().with_non_finite(NonFinite::AsStrings);
        assert_eq!(to_string(&nan, &as_text).unwrap(), "\"NaN\"");
        assert_eq!(
            to_string(&Value::F32(f32::INFINITY), &as_text).unwrap(),
            "\"Infinity\""
        );
        assert_eq!(
            to_string(&Value::F64(f64::NEG_INFINITY), &as_text).unwrap(),
            "\"-Infinity\""
        );
    }

    #[test]
    fn a_document_has_a_header() {
        let compact = to_document_string(&Value::Int(3), &JsonOptions::compact()).unwrap();
        assert_eq!(
            compact,
            "{\"format\":\"coreverse-data\",\"version\":1,\"data\":3}"
        );
        let pretty = to_document_string(&Value::Int(3), &JsonOptions::default()).unwrap();
        assert_eq!(
            pretty,
            "{\n  \"format\": \"coreverse-data\",\n  \"version\": 1,\n  \"data\": 3\n}\n"
        );
        let read = from_document_str(&pretty, &JsonOptions::default()).unwrap();
        assert_eq!(read.version, 1);
        assert_eq!(read.data, Value::Int(3));
    }

    #[test]
    fn documents_are_checked() {
        let options = JsonOptions::default();
        let read = |text: &str| from_document_str(text, &options);
        assert!(matches!(
            read("[1]"),
            Err(DeserializeError::WrongValueKind { .. })
        ));
        assert!(matches!(
            read("{\"version\":1,\"data\":1}"),
            Err(DeserializeError::MissingField { .. })
        ));
        assert!(read("{\"format\":\"other\",\"version\":1,\"data\":1}").is_err());
        assert!(read("{\"format\":\"coreverse-data\",\"version\":0,\"data\":1}").is_err());
        assert!(read("{\"format\":\"coreverse-data\",\"version\":\"1\",\"data\":1}").is_err());
        let newer = read("{\"format\":\"coreverse-data\",\"version\":2,\"data\":1}");
        assert!(newer.unwrap_err().to_string().contains("newer"));
        assert!(matches!(
            read("{\"format\":\"coreverse-data\",\"version\":1}"),
            Err(DeserializeError::MissingField { .. })
        ));
        let extra = "{\"format\":\"coreverse-data\",\"note\":1,\"version\":1,\"data\":null}";
        assert_eq!(read(extra).unwrap().data, Value::Null);
    }

    #[test]
    fn numbers_become_the_smallest_integer_or_a_float() {
        assert_eq!(parse("0"), Value::Int(0));
        assert_eq!(parse("-0"), Value::Int(0));
        assert_eq!(parse("42"), Value::Int(42));
        assert_eq!(parse("9223372036854775807"), Value::Int(i64::MAX));
        assert_eq!(parse("9223372036854775808"), Value::UInt(1 << 63));
        assert_eq!(parse("18446744073709551615"), Value::UInt(u64::MAX));
        assert_eq!(
            parse("18446744073709551616"),
            Value::Int128(i128::from(u64::MAX) + 1)
        );
        assert_eq!(parse(&i128::MIN.to_string()), Value::Int128(i128::MIN));
        assert_eq!(parse(&u128::MAX.to_string()), Value::UInt128(u128::MAX));
        assert_eq!(parse("1.5"), Value::F64(1.5));
        assert_eq!(parse("-0.0"), Value::F64(-0.0));
        assert_eq!(parse("1e3"), Value::F64(1000.0));
        assert_eq!(parse("2E-2"), Value::F64(0.02));
        assert_eq!(parse("-1.5e+2"), Value::F64(-150.0));
    }

    #[test]
    fn numbers_that_are_not_json_are_refused() {
        for text in [
            "01",
            "+1",
            ".5",
            "1.",
            "1e",
            "1e+",
            "-",
            "--1",
            "0x10",
            "1e999",
            "1_000",
            "340282366920938463463374607431768211456",
        ] {
            assert!(
                from_str(text, &JsonOptions::default()).is_err(),
                "{text} should be refused"
            );
        }
    }

    #[test]
    fn strings_are_unescaped() {
        assert_eq!(parse("\"abc\""), Value::from("abc"));
        assert_eq!(parse("\"a\\\"b\\\\c\\/d\""), Value::from("a\"b\\c/d"));
        assert_eq!(
            parse("\"\\b\\f\\n\\r\\t\""),
            Value::from("\u{8}\u{c}\n\r\t")
        );
        assert_eq!(parse("\"\\u00e9\\u00E9\""), Value::from("éé"));
        assert_eq!(parse("\"\\ud83d\\ude00\""), Value::from("😀"));
        assert_eq!(parse("\"é😀\""), Value::from("é😀"));
        assert_eq!(parse("\"\""), Value::from(""));
    }

    #[test]
    fn bad_strings_are_refused() {
        for text in [
            "\"abc",
            "\"a\nb\"",
            "\"\\x\"",
            "\"\\u12\"",
            "\"\\u12G4\"",
            "\"\\ud800\"",
            "\"\\ud800\\u0041\"",
            "\"\\udc00\"",
            "\"a\\",
        ] {
            assert!(
                from_str(text, &JsonOptions::default()).is_err(),
                "{text} should be refused"
            );
        }
    }

    #[test]
    fn containers_are_read() {
        assert_eq!(parse("[]"), Value::Seq(Vec::new()));
        assert_eq!(parse("{ }"), Value::Struct(Vec::new()));
        assert_eq!(
            parse(" [ 1 , 2 ] "),
            Value::from(vec![Value::Int(1), Value::Int(2)])
        );
        assert_eq!(
            parse("{\"a\":{\"b\":[null,true]}}"),
            Value::Struct(vec![(
                "a".to_string(),
                Value::Struct(vec![(
                    "b".to_string(),
                    Value::from(vec![Value::Null, Value::Bool(true)])
                )])
            )])
        );
    }

    #[test]
    fn malformed_text_is_refused() {
        for text in [
            "",
            " ",
            "[1,]",
            "{\"a\":1,}",
            "[1 2]",
            "{\"a\"}",
            "{\"a\":}",
            "{a:1}",
            "{'a':1}",
            "[1]x",
            "[1] [2]",
            "nul",
            "tru",
            "NaN",
            "Infinity",
            "[,1]",
            "[",
            "{\"a\":1",
            "{\"a\" 1}",
            "[1,",
            "/* c */ 1",
            "// c\n1",
        ] {
            assert!(
                from_str(text, &JsonOptions::default()).is_err(),
                "{text:?} should be refused"
            );
        }
    }

    #[test]
    fn errors_say_the_line_and_the_column() {
        let message = parse_error("[1,\n 2,]");
        assert!(message.contains("line 2, column 4"), "{message}");
        let message = parse_error("{\"a\": tru}");
        assert!(message.contains("line 1"), "{message}");
        let message = parse_error("[1] x");
        assert!(message.contains("after the value"), "{message}");
        let message = parse_error("");
        assert!(message.contains("end of the input"), "{message}");
        let message = parse_error("é é");
        assert!(message.contains("column 1"), "{message}");
    }

    #[test]
    fn duplicate_keys_are_an_error_unless_allowed() {
        let text = "{\"a\":1,\"a\":2}";
        assert!(parse_error(text).contains("twice"));
        let allow = JsonOptions::default().with_duplicate_keys(DuplicateKeys::Allow);
        let value = from_str(text, &allow).unwrap();
        assert_eq!(value.as_struct().map(<[(String, Value)]>::len), Some(2));
        assert_eq!(value.get("a"), Some(&Value::Int(1)));
    }

    #[test]
    fn a_bom_is_skipped_and_utf8_is_checked() {
        assert_eq!(parse("\u{feff}[1]"), Value::from(vec![Value::Int(1)]));
        let options = JsonOptions::default();
        assert_eq!(
            from_slice(b"[true]", &options).unwrap(),
            Value::from(vec![Value::Bool(true)])
        );
        let err = from_slice(&[b'"', 0xFF, b'"'], &options).unwrap_err();
        assert!(err.to_string().contains("UTF-8"));
    }

    #[test]
    fn limits_apply_while_reading_and_writing() {
        let tight = JsonOptions::default().with_limits(Limits::DEFAULT.with_max_depth(3));
        assert!(from_str("[[1]]", &tight).is_ok());
        assert!(matches!(
            from_str("[[[1]]]", &tight),
            Err(DeserializeError::Limit(_))
        ));
        let short = JsonOptions::default().with_limits(Limits::DEFAULT.with_max_collection_len(2));
        assert!(matches!(
            from_str("[1,2,3]", &short),
            Err(DeserializeError::Limit(_))
        ));
        assert!(matches!(
            from_str("{\"a\":1,\"b\":2,\"c\":3}", &short),
            Err(DeserializeError::Limit(_))
        ));
        let small = JsonOptions::default().with_limits(Limits::DEFAULT.with_max_blob_len(2));
        assert!(matches!(
            from_str("\"abc\"", &small),
            Err(DeserializeError::Limit(_))
        ));
        let few = JsonOptions::default().with_limits(Limits::DEFAULT.with_max_total_nodes(3));
        assert!(matches!(
            from_str("[1,2,3]", &few),
            Err(DeserializeError::Limit(_))
        ));

        let value = Value::from(vec![Value::from(vec![Value::from(vec![Value::Null])])]);
        let err = to_string(&value, &tight).unwrap_err();
        assert!(matches!(err, SerializeError::Limit(_)));
    }

    #[test]
    fn what_is_written_reads_back() {
        let value = Value::Struct(vec![
            ("name".to_string(), Value::from("Ada \"the\" \u{1} é")),
            ("pi".to_string(), Value::F64(std::f64::consts::PI)),
            (
                "list".to_string(),
                Value::from(vec![Value::Int(-1), Value::Null]),
            ),
            (
                "deep".to_string(),
                Value::Struct(vec![("x".to_string(), Value::Bool(false))]),
            ),
        ]);
        for options in [JsonOptions::compact(), JsonOptions::default()] {
            let text = to_string(&value, &options).unwrap();
            assert_eq!(from_str(&text, &options).unwrap(), value);
        }
    }
}
