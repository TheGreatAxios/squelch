//! Pure-Rust output formatters for TOON and JSON.

use std::fmt::Write as _;

use clap::ValueEnum;
use serde_json::{Map, Value};

const MAX_FORMAT_DEPTH: usize = 64;

/// Supported machine-readable output formats.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// Token-Oriented Object Notation (compact tabular arrays and indented maps).
    #[default]
    #[value(name = "toon")]
    Toon,
    /// Two-space pretty-printed JSON.
    #[value(name = "json")]
    Json,
}

/// Format a `serde_json::Value` using the requested [`Format`].
pub fn format_value(value: &Value, format: Format) -> String {
    match format {
        Format::Toon => format_toon(value),
        Format::Json => format_json(value),
    }
}

/// Format a `serde_json::Value` as 2-space pretty JSON.
pub fn format_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

/// Format a `serde_json::Value` in Token-Oriented Object Notation (TOON).
pub fn format_toon(value: &Value) -> String {
    let mut out = String::new();
    write_toon_root(value, &mut out, 0);
    out
}

fn write_toon_root(value: &Value, out: &mut String, depth: usize) {
    if depth >= MAX_FORMAT_DEPTH {
        out.push_str(&format_json(value));
        return;
    }

    match value {
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
            } else {
                write_toon_object(map, out, depth);
            }
        }
        Value::Array(items) => write_toon_array(None, items, out, depth),
        other => out.push_str(&toon_scalar(other)),
    }
}

fn write_toon_object(map: &Map<String, Value>, out: &mut String, depth: usize) {
    let indent = "  ".repeat(depth);
    if depth >= MAX_FORMAT_DEPTH {
        let json =
            serde_json::to_string(&Value::Object(map.clone())).unwrap_or_else(|_| "{}".to_owned());
        let _ = write!(out, "{indent}{json}");
        return;
    }

    let mut first = true;

    for (key, val) in map {
        if !first {
            out.push('\n');
        }
        first = false;

        let encoded_key = toon_key(key);
        match val {
            Value::Object(child) if child.is_empty() => {
                let _ = write!(out, "{indent}{encoded_key}: {{}}");
            }
            Value::Object(child) => {
                let _ = writeln!(out, "{indent}{encoded_key}:");
                write_toon_object(child, out, depth + 1);
            }
            Value::Array(items) => write_toon_array(Some(&encoded_key), items, out, depth),
            scalar => {
                let _ = write!(out, "{indent}{encoded_key}: {}", toon_scalar(scalar));
            }
        }
    }
}

fn write_toon_array(key: Option<&str>, items: &[Value], out: &mut String, depth: usize) {
    write_toon_array_inner(key, items, out, depth, false);
}

fn write_toon_array_inner(
    key: Option<&str>,
    items: &[Value],
    out: &mut String,
    depth: usize,
    inline_header: bool,
) {
    let indent = "  ".repeat(depth);
    let header_indent = if inline_header { "" } else { indent.as_str() };
    let prefix = key.unwrap_or("");

    if depth >= MAX_FORMAT_DEPTH {
        let json = serde_json::to_string(&Value::Array(items.to_vec()))
            .unwrap_or_else(|_| "[]".to_owned());
        if prefix.is_empty() {
            let _ = write!(out, "{header_indent}{json}");
        } else {
            let _ = write!(out, "{header_indent}{prefix}: {json}");
        }
        return;
    }

    if items.is_empty() {
        let _ = write!(out, "{header_indent}{prefix}[0]:");
        return;
    }

    if let Some(columns) = uniform_flat_object_columns(items) {
        let header_cols: Vec<String> = columns.iter().map(|col| toon_key(col)).collect();
        let _ = write!(
            out,
            "{header_indent}{prefix}[{}]{{{}}}:",
            items.len(),
            header_cols.join(",")
        );
        for item in items {
            if let Value::Object(map) = item {
                out.push('\n');
                let _ = write!(out, "{indent}  ");
                for (col_idx, col) in columns.iter().enumerate() {
                    if col_idx > 0 {
                        out.push(',');
                    }
                    let cell = map.get(*col).unwrap_or(&Value::Null);
                    out.push_str(&toon_scalar(cell));
                }
            }
        }
        return;
    }

    if items.iter().all(is_primitive) {
        let encoded: Vec<String> = items.iter().map(toon_scalar).collect();
        let _ = write!(
            out,
            "{header_indent}{prefix}[{}]: {}",
            items.len(),
            encoded.join(",")
        );
        return;
    }

    let _ = write!(out, "{header_indent}{prefix}[{}]:", items.len());
    for item in items {
        out.push('\n');
        write_toon_array_item(item, &indent, depth, out);
    }
}

fn write_toon_array_item(item: &Value, indent: &str, depth: usize, out: &mut String) {
    if depth + 1 >= MAX_FORMAT_DEPTH {
        let json = serde_json::to_string(item).unwrap_or_else(|_| item.to_string());
        let _ = write!(out, "{indent}  - {json}");
        return;
    }

    match item {
        Value::Object(map) if !map.is_empty() => {
            let mut iter = map.iter();
            if let Some((first_key, first_val)) = iter.next() {
                let encoded_key = toon_key(first_key);
                match first_val {
                    Value::Object(child) if !child.is_empty() => {
                        let _ = writeln!(out, "{indent}  - {encoded_key}:");
                        write_toon_object(child, out, depth + 3);
                    }
                    Value::Array(arr) => {
                        let _ = write!(out, "{indent}  - ");
                        write_toon_array_inner(Some(&encoded_key), arr, out, depth + 2, true);
                    }
                    other => {
                        let _ = write!(out, "{indent}  - {encoded_key}: {}", toon_scalar(other));
                    }
                }
                let sub_indent = "  ".repeat(depth + 2);
                for (rest_key, rest_val) in iter {
                    out.push('\n');
                    let rest_encoded = toon_key(rest_key);
                    match rest_val {
                        Value::Object(child) if child.is_empty() => {
                            let _ = write!(out, "{sub_indent}{rest_encoded}: {{}}");
                        }
                        Value::Object(child) => {
                            let _ = writeln!(out, "{sub_indent}{rest_encoded}:");
                            write_toon_object(child, out, depth + 3);
                        }
                        Value::Array(arr) => {
                            write_toon_array(Some(&rest_encoded), arr, out, depth + 2);
                        }
                        other => {
                            let _ =
                                write!(out, "{sub_indent}{rest_encoded}: {}", toon_scalar(other));
                        }
                    }
                }
            }
        }
        Value::Object(_) => {
            let _ = write!(out, "{indent}  - {{}}");
        }
        Value::Array(nested) => {
            let _ = write!(out, "{indent}  - ");
            write_toon_array_inner(None, nested, out, depth + 1, true);
        }
        other => {
            let _ = write!(out, "{indent}  - {}", toon_scalar(other));
        }
    }
}

fn uniform_flat_object_columns(items: &[Value]) -> Option<Vec<&str>> {
    let first_map = items.first()?.as_object()?;
    if first_map.is_empty() {
        return None;
    }

    let columns: Vec<&str> = first_map.keys().map(String::as_str).collect();
    for item in items {
        let map = item.as_object()?;
        if map.len() != columns.len() {
            return None;
        }
        for col in &columns {
            let val = map.get(*col)?;
            if !is_primitive(val) {
                return None;
            }
        }
    }

    Some(columns)
}

fn is_primitive(value: &Value) -> bool {
    matches!(
        value,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)
    )
}

fn toon_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.')
    {
        key.to_owned()
    } else {
        quote_json_string(key)
    }
}

fn toon_scalar(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(num) => num.to_string(),
        Value::String(text) => toon_string(text),
        other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
    }
}

fn toon_string(text: &str) -> String {
    if needs_toon_quoting(text) {
        quote_json_string(text)
    } else {
        text.to_owned()
    }
}

fn needs_toon_quoting(text: &str) -> bool {
    if text.is_empty() || text.trim() != text {
        return true;
    }
    if matches!(text, "null" | "true" | "false") || text.starts_with("- ") || text == "-" {
        return true;
    }
    if text.parse::<f64>().is_ok() {
        return true;
    }
    text.chars().any(|ch| {
        matches!(
            ch,
            ',' | ':' | '"' | '\\' | '\n' | '\r' | '\t' | '[' | ']' | '{' | '}'
        ) || ch.is_control()
    })
}

fn quote_json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| format!("\"{text}\""))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Format, format_json, format_toon, format_value};

    #[test]
    fn toon_renders_compact_tabular_arrays_and_nested_maps() {
        let value = json!({
            "items": [
                { "id": 1, "name": "alpha" },
                { "id": 2, "name": "beta, two" },
                { "id": 3, "name": "gamma" }
            ],
            "summary": {
                "score": 95,
                "ok": true
            }
        });

        let toon = format_value(&value, Format::Toon);
        let expected = "\
items[3]{id,name}:
  1,alpha
  2,\"beta, two\"
  3,gamma
summary:
  ok: true
  score: 95";
        assert_eq!(toon, expected);
        assert!(toon.len() < format_json(&value).len());
    }

    #[test]
    fn toon_indents_nested_arrays_and_enforces_max_depth() {
        let nested = json!([
            [
                { "id": 1, "name": "a" },
                { "id": 2, "name": "b" }
            ]
        ]);
        assert_eq!(
            format_toon(&nested),
            "[1]:\n  - [2]{id,name}:\n    1,a\n    2,b"
        );

        let obj_first_arr = json!([
            {
                "a": [
                    { "id": 1, "name": "x" },
                    { "id": 2, "name": "y" }
                ],
                "z": 9
            }
        ]);
        assert_eq!(
            format_toon(&obj_first_arr),
            "[1]:\n  - a[2]{id,name}:\n      1,x\n      2,y\n    z: 9"
        );

        let mut deep_obj = json!(1);
        for _ in 0..128 {
            deep_obj = json!({ "a": deep_obj });
        }
        assert!(format_toon(&deep_obj).contains("{\"a\":"));
    }

    #[test]
    fn toon_array_item_depth_guard_emits_compact_single_line_json() {
        let mut nested = json!([{ "a": 1, "b": { "c": 2 } }]);
        for _ in 0..63 {
            nested = json!([nested]);
        }
        let rendered = format_toon(&nested);

        assert!(rendered.contains("  - {\"a\":1,\"b\":{\"c\":2}}"));
        assert!(!rendered.contains("  - {\n"));
    }
}
