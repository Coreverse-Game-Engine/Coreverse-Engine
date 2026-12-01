//! A very small JSON writer for the schema export; the crate has no dependency on a JSON library.

/// A JSON value. Objects keep the order of their members, so the output is the same every time.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    /// A whole number (positions, lengths).
    Int(u64),
    /// A floating-point number; NaN and infinity cannot be written in JSON and become `null`.
    Number(f64),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(&'static str, Json)>),
}

impl Json {
    /// The value as text: two spaces per level, one member or item per line, a newline at the end.
    pub(crate) fn to_pretty_string(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out.push('\n');
        out
    }

    fn write(&self, out: &mut String, depth: usize) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            Self::Int(value) => out.push_str(&value.to_string()),
            Self::Number(value) => {
                if value.is_finite() {
                    out.push_str(&value.to_string());
                } else {
                    out.push_str("null");
                }
            }
            Self::Str(text) => write_string(out, text),
            Self::Array(items) => {
                if items.is_empty() {
                    out.push_str("[]");
                    return;
                }
                out.push_str("[\n");
                for (position, item) in items.iter().enumerate() {
                    indent(out, depth + 1);
                    item.write(out, depth + 1);
                    if position + 1 < items.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                indent(out, depth);
                out.push(']');
            }
            Self::Object(members) => {
                if members.is_empty() {
                    out.push_str("{}");
                    return;
                }
                out.push_str("{\n");
                for (position, (key, value)) in members.iter().enumerate() {
                    indent(out, depth + 1);
                    write_string(out, key);
                    out.push_str(": ");
                    value.write(out, depth + 1);
                    if position + 1 < members.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                indent(out, depth);
                out.push('}');
            }
        }
    }
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

/// Writes `text` as a JSON string: quotes, backslashes and control characters are escaped, everything else
/// (non-ASCII included) is written as it is.
fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_nested_values_one_item_per_line() {
        let value = Json::Object(vec![
            ("a", Json::Int(1)),
            ("b", Json::Array(vec![Json::Str("x".to_string())])),
            ("c", Json::Array(Vec::new())),
            ("d", Json::Object(Vec::new())),
            ("e", Json::Bool(true)),
            ("f", Json::Null),
        ]);
        assert_eq!(
            value.to_pretty_string(),
            "{\n  \"a\": 1,\n  \"b\": [\n    \"x\"\n  ],\n  \"c\": [],\n  \"d\": {},\n  \"e\": true,\n  \"f\": null\n}\n"
        );
    }

    #[test]
    fn escapes_strings() {
        let value = Json::Str("a\"b\\c\n\t\u{1}é".to_string());
        assert_eq!(value.to_pretty_string(), "\"a\\\"b\\\\c\\n\\t\\u0001é\"\n");
    }

    #[test]
    fn numbers_that_json_cannot_hold_become_null() {
        assert_eq!(Json::Number(0.5).to_pretty_string(), "0.5\n");
        assert_eq!(Json::Number(100.0).to_pretty_string(), "100\n");
        assert_eq!(Json::Number(-3.0).to_pretty_string(), "-3\n");
        assert_eq!(Json::Number(f64::NAN).to_pretty_string(), "null\n");
        assert_eq!(Json::Number(f64::INFINITY).to_pretty_string(), "null\n");
    }
}
