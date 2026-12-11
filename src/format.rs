//! Pure-Rust output formatters for TOON, JSON, JSONL, YAML, and Markdown.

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
    /// Minimal clean YAML.
    #[value(name = "yaml")]
    Yaml,
    /// GitHub-flavored Markdown tables and headings.
    #[value(name = "md", alias = "markdown")]
    Md,
    /// Compact newline-delimited JSON.
    #[value(name = "jsonl")]
    Jsonl,
}

/// Format a `serde_json::Value` using the requested [`Format`].
pub fn format_value(value: &Value, format: Format) -> String {
    match format {
        Format::Toon => format_toon(value),
        Format::Json => format_json(value),
        Format::Yaml => format_yaml(value),
        Format::Md => format_markdown(value),
        Format::Jsonl => format_jsonl(value),
    }
}

/// Format a `serde_json::Value` as 2-space pretty JSON.
pub fn format_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

/// Format a `serde_json::Value` as compact JSON Lines (one JSON value per line).
pub fn format_jsonl(value: &Value) -> String {
    match value {
        Value::Array(items) => {
            let mut out = String::new();
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push('\n');
                }
                let line = serde_json::to_string(item).unwrap_or_else(|_| item.to_string());
                out.push_str(&line);
            }
            out
        }
        other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
    }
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
    if text.is_empty() {
        return true;
    }
    if text.trim() != text {
        return true;
    }
    if matches!(text, "null" | "true" | "false") {
        return true;
    }
    if text.starts_with("- ") || text == "-" {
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

/// Format a `serde_json::Value` as clean minimal YAML.
pub fn format_yaml(value: &Value) -> String {
    let mut out = String::new();
    write_yaml_value(value, &mut out, 0);
    out
}

fn write_yaml_value(value: &Value, out: &mut String, depth: usize) {
    if depth >= MAX_FORMAT_DEPTH {
        out.push_str(&format_json(value));
        return;
    }

    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(num) => out.push_str(&num.to_string()),
        Value::String(text) => out.push_str(&yaml_string(text)),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            write_yaml_array(items, out, depth);
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            write_yaml_object(map, out, depth);
        }
    }
}

fn write_yaml_object(map: &Map<String, Value>, out: &mut String, depth: usize) {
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
        let encoded_key = yaml_key(key);
        write_yaml_entry(&indent, &encoded_key, val, out, depth);
    }
}

fn write_yaml_entry(indent: &str, key: &str, val: &Value, out: &mut String, depth: usize) {
    match val {
        Value::Object(child) if child.is_empty() => {
            let _ = write!(out, "{indent}{key}: {{}}");
        }
        Value::Array(items) if items.is_empty() => {
            let _ = write!(out, "{indent}{key}: []");
        }
        Value::Object(child) => {
            let _ = writeln!(out, "{indent}{key}:");
            write_yaml_object(child, out, depth + 1);
        }
        Value::Array(items) => {
            let _ = writeln!(out, "{indent}{key}:");
            write_yaml_array(items, out, depth + 1);
        }
        scalar => {
            let _ = write!(out, "{indent}{key}: ");
            write_yaml_value(scalar, out, depth + 1);
        }
    }
}

fn write_yaml_array(items: &[Value], out: &mut String, depth: usize) {
    let indent = "  ".repeat(depth);
    if depth >= MAX_FORMAT_DEPTH {
        let json = serde_json::to_string(&Value::Array(items.to_vec()))
            .unwrap_or_else(|_| "[]".to_owned());
        let _ = write!(out, "{indent}{json}");
        return;
    }

    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        match item {
            Value::Object(map) if !map.is_empty() => {
                let mut iter = map.iter();
                if let Some((first_key, first_val)) = iter.next() {
                    let encoded = yaml_key(first_key);
                    let first_prefix = format!("{indent}- ");
                    write_yaml_entry(&first_prefix, &encoded, first_val, out, depth + 1);
                    let rest_indent = "  ".repeat(depth + 1);
                    for (rest_key, rest_val) in iter {
                        out.push('\n');
                        let rest_encoded = yaml_key(rest_key);
                        write_yaml_entry(&rest_indent, &rest_encoded, rest_val, out, depth + 1);
                    }
                }
            }
            Value::Array(nested) if !nested.is_empty() => {
                let _ = writeln!(out, "{indent}-");
                write_yaml_array(nested, out, depth + 1);
            }
            other => {
                let _ = write!(out, "{indent}- ");
                write_yaml_value(other, out, depth + 1);
            }
        }
    }
}

fn yaml_key(key: &str) -> String {
    if !key.is_empty()
        && !needs_yaml_quoting(key)
        && key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        key.to_owned()
    } else {
        quote_json_string(key)
    }
}

fn yaml_string(text: &str) -> String {
    if needs_yaml_quoting(text) {
        quote_json_string(text)
    } else {
        text.to_owned()
    }
}

fn needs_yaml_quoting(text: &str) -> bool {
    if text.is_empty() || text.trim() != text {
        return true;
    }
    if is_yaml_reserved_word(text) || text == "..." {
        return true;
    }
    if text.parse::<i64>().is_ok() || text.parse::<f64>().is_ok() {
        return true;
    }
    if let Some(first) = text.chars().next()
        && matches!(
            first,
            '-' | '?'
                | ':'
                | ','
                | '['
                | ']'
                | '{'
                | '}'
                | '#'
                | '&'
                | '*'
                | '!'
                | '|'
                | '>'
                | '\''
                | '"'
                | '%'
                | '@'
                | '`'
        )
    {
        return true;
    }
    if text.contains(": ") || text.contains(" #") || text.ends_with(':') {
        return true;
    }
    text.chars()
        .any(|ch| ch == '\n' || ch == '\r' || ch == '\t' || ch.is_control())
}

fn is_yaml_reserved_word(text: &str) -> bool {
    matches!(
        text.to_ascii_lowercase().as_str(),
        "null" | "~" | "true" | "false" | "yes" | "no" | "on" | "off" | ".inf" | "-.inf" | ".nan"
    )
}

fn quote_json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| format!("\"{text}\""))
}

/// Format a `serde_json::Value` as GitHub-flavored Markdown tables and headings.
pub fn format_markdown(value: &Value) -> String {
    let mut out = String::new();
    write_markdown_value(value, &mut out, 2, 0);
    out.trim_end_matches('\n').to_owned()
}

fn write_markdown_value(value: &Value, out: &mut String, heading_level: usize, depth: usize) {
    if depth >= MAX_FORMAT_DEPTH {
        let _ = writeln!(out, "```json\n{}\n```", format_json(value));
        return;
    }

    match value {
        Value::Object(map) => write_markdown_object(map, out, heading_level, depth),
        Value::Array(items) => write_markdown_array(items, out),
        scalar => {
            let _ = writeln!(out, "{}", markdown_scalar(scalar));
        }
    }
}

fn write_markdown_object(
    map: &Map<String, Value>,
    out: &mut String,
    heading_level: usize,
    depth: usize,
) {
    let mut flat = Vec::new();
    let mut nested = Vec::new();

    for (key, val) in map {
        if is_primitive(val) {
            flat.push((key, val));
        } else {
            nested.push((key, val));
        }
    }

    if !flat.is_empty() {
        let mut table = MarkdownTable::new(["Key", "Value"]);
        for (key, val) in flat {
            table.push_row([key.as_str(), &markdown_scalar(val)]);
        }
        out.push_str(&table.render());
    }

    let hashes = "#".repeat(heading_level.min(6));
    for (key, val) in nested {
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
        let _ = writeln!(out, "{hashes} {key}\n");
        write_markdown_value(val, out, heading_level.saturating_add(1), depth + 1);
    }
}

fn write_markdown_array(items: &[Value], out: &mut String) {
    if items.is_empty() {
        out.push_str("_empty_\n");
        return;
    }

    if items.iter().all(Value::is_object) {
        let mut columns: Vec<String> = Vec::new();
        for item in items {
            if let Some(map) = item.as_object() {
                for key in map.keys() {
                    if !columns.contains(key) {
                        columns.push(key.clone());
                    }
                }
            }
        }
        if !columns.is_empty() {
            let mut table = MarkdownTable::new(columns.iter().map(String::as_str));
            for item in items {
                if let Some(map) = item.as_object() {
                    let row: Vec<String> = columns
                        .iter()
                        .map(|col| map.get(col).map_or_else(String::new, markdown_scalar))
                        .collect();
                    table.push_row(row);
                }
            }
            out.push_str(&table.render());
            return;
        }
    }

    for item in items {
        let _ = writeln!(out, "- {}", markdown_scalar(item));
    }
}

fn markdown_scalar(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(num) => num.to_string(),
        Value::String(text) => text.clone(),
        other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
    }
}

/// Builder for GitHub-flavored Markdown tables with pipe and newline escaping.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarkdownTable {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl MarkdownTable {
    /// Create a new table with the given column headers.
    pub fn new(headers: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            headers: headers.into_iter().map(Into::into).collect(),
            rows: Vec::new(),
        }
    }

    /// Append a row and return the builder for chaining.
    #[must_use]
    pub fn row(mut self, cells: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.push_row(cells);
        self
    }

    /// Append a row in place for loop-based construction.
    pub fn push_row(&mut self, cells: impl IntoIterator<Item = impl Into<String>>) -> &mut Self {
        self.rows.push(cells.into_iter().map(Into::into).collect());
        self
    }

    /// Render the table as GitHub-flavored Markdown.
    pub fn render(&self) -> String {
        if self.headers.is_empty() {
            return String::new();
        }

        let width = self.headers.len();
        let mut out = String::new();
        write_table_row(&mut out, &self.headers, width);

        out.push('|');
        for _ in 0..width {
            out.push_str(" --- |");
        }
        out.push('\n');

        for row in &self.rows {
            write_table_row(&mut out, row, width);
        }

        out
    }
}

fn write_table_row(out: &mut String, cells: &[String], width: usize) {
    out.push('|');
    for idx in 0..width {
        let cell = cells.get(idx).map_or("", String::as_str);
        let escaped = escape_cell(cell);
        let _ = write!(out, " {escaped} |");
    }
    out.push('\n');
}

fn escape_cell(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "<br>")
        .replace('|', "\\|")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        MarkdownTable, format_json, format_jsonl, format_markdown, format_toon, format_yaml,
    };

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

        let toon = format_toon(&value);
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
    fn yaml_quotes_special_strings_and_formats_nested_structures() {
        let value = json!({
            "plain": "hello",
            "keyword": "true",
            "colon": "a: b",
            "number_like": "42",
            "empty": "",
            "tags": ["fast", "rust"],
            "nested": { "count": 2 }
        });

        let yaml = format_yaml(&value);
        assert!(yaml.contains("plain: hello"));
        assert!(yaml.contains("keyword: \"true\""));
        assert!(yaml.contains("colon: \"a: b\""));
        assert!(yaml.contains("number_like: \"42\""));
        assert!(yaml.contains("empty: \"\""));
        assert!(yaml.contains("tags:\n  - fast\n  - rust"));
        assert!(yaml.contains("nested:\n  count: 2"));
    }

    #[test]
    fn jsonl_emits_one_compact_line_per_array_item() {
        let value = json!([
            { "id": 1, "ok": true },
            { "id": 2, "ok": false }
        ]);
        let jsonl = format_jsonl(&value);
        let lines: Vec<&str> = jsonl.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "{\"id\":1,\"ok\":true}");
        assert_eq!(lines[1], "{\"id\":2,\"ok\":false}");
    }

    #[test]
    fn markdown_formats_flat_objects_arrays_and_nested_headings() {
        let value = json!({
            "status": "ok",
            "items": [
                { "id": 1, "name": "alpha" },
                { "id": 2, "name": "beta" }
            ]
        });

        let md = format_markdown(&value);
        assert!(md.contains("| Key | Value |"));
        assert!(md.contains("| status | ok |"));
        assert!(md.contains("## items"));
        assert!(md.contains("| id | name |"));
        assert!(md.contains("| 1 | alpha |"));
    }

    #[test]
    fn markdown_table_escapes_pipes_and_newlines() {
        let table = MarkdownTable::new(["Name", "Notes"])
            .row(["A | B", "Line 1\nLine 2"])
            .row(["OnlyOne"])
            .render();

        let expected = "\
| Name | Notes |
| --- | --- |
| A \\| B | Line 1<br>Line 2 |
| OnlyOne |  |
";
        assert_eq!(table, expected);
    }

    #[test]
    fn toon_indents_nested_arrays_and_enforces_max_depth() {
        let nested = json!([
            [
                { "id": 1, "name": "a" },
                { "id": 2, "name": "b" }
            ]
        ]);
        let rendered = format_toon(&nested);
        let expected = "\
[1]:
  - [2]{id,name}:
    1,a
    2,b";
        assert_eq!(rendered, expected);

        let obj_first_arr = json!([
            {
                "a": [
                    { "id": 1, "name": "x" },
                    { "id": 2, "name": "y" }
                ],
                "z": 9
            }
        ]);
        let obj_rendered = format_toon(&obj_first_arr);
        let obj_expected = "\
[1]:
  - a[2]{id,name}:
      1,x
      2,y
    z: 9";
        assert_eq!(obj_rendered, obj_expected);

        let mut deep_arr = json!(1);
        for _ in 0..128 {
            deep_arr = json!([deep_arr]);
        }
        let deep_toon = format_toon(&deep_arr);
        assert_ne!(deep_toon, "");
        assert!(deep_toon.contains("[1]"));

        let mut deep_obj = json!(1);
        for _ in 0..128 {
            deep_obj = json!({ "a": deep_obj });
        }
        let deep_obj_toon = format_toon(&deep_obj);
        assert_ne!(deep_obj_toon, "");
        assert!(deep_obj_toon.contains("{\"a\":"));
    }

    #[test]
    fn yaml_enforces_max_depth_for_nested_objects_and_arrays() {
        let mut deep_obj = json!(1);
        for _ in 0..128 {
            deep_obj = json!({ "k": deep_obj });
        }
        let yaml_obj = format_yaml(&deep_obj);
        assert_ne!(yaml_obj, "");
        assert!(yaml_obj.contains("{\"k\":"));

        let mut deep_arr = json!(1);
        for _ in 0..128 {
            deep_arr = json!([deep_arr]);
        }
        let yaml_arr = format_yaml(&deep_arr);
        assert_ne!(yaml_arr, "");
        assert!(yaml_arr.contains("[["));
    }

    #[test]
    fn markdown_renders_arrays_of_empty_objects_as_bullet_list() {
        let value = json!([{}, {}]);
        let md = format_markdown(&value);
        assert_eq!(md, "- {}\n- {}");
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

    #[test]
    fn yaml_quotes_dash_numeric_keys_and_document_end_marker() {
        let value = json!({
            "-": {},
            "---": "doc",
            "123": "num-key",
            "end": "..."
        });
        let yaml = format_yaml(&value);
        assert!(yaml.contains("\"-\": {}"));
        assert!(yaml.contains("\"---\": doc"));
        assert!(yaml.contains("\"123\": num-key"));
        assert!(yaml.contains("end: \"...\""));
    }

    #[test]
    fn markdown_table_escapes_backslashes_before_pipes() {
        let table = MarkdownTable::new(["k\\|v", "Notes"])
            .row(["a\\|b", "c\\d"])
            .render();

        let expected = "\
| k\\\\\\|v | Notes |
| --- | --- |
| a\\\\\\|b | c\\\\d |
";
        assert_eq!(table, expected);
    }
}
