//! Dot-path and array-slice projection for `--filter-output`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::error::SquelchError;

const MAX_FILTER_PATHS: usize = 64;
const MAX_PATH_SEGMENTS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Field(String),
    Index(usize),
    Slice {
        start: Option<usize>,
        end: Option<usize>,
    },
    Wildcard,
}

enum Projected {
    Value(Value),
    Object(BTreeMap<String, Projected>),
    Array(BTreeMap<usize, Projected>),
}

impl Projected {
    fn into_value(self) -> Value {
        match self {
            Self::Value(val) => val,
            Self::Object(map) => {
                let out: Map<String, Value> =
                    map.into_iter().map(|(k, v)| (k, v.into_value())).collect();
                Value::Object(out)
            }
            Self::Array(items) => {
                let out = items.into_values().map(Self::into_value).collect();
                Value::Array(out)
            }
        }
    }
}

/// Project `value` using comma-separated dot-paths with optional array indices or slices.
///
/// Examples:
/// - `summary.score`
/// - `items[0].name`
/// - `items[0,5].name,summary.score`
/// - `items[0:3].id`
/// - `items[*].name`
pub fn filter_value(value: &Value, expr: &str) -> Result<Value, SquelchError> {
    let raw_paths = split_top_level_paths(expr)?;
    if raw_paths.is_empty() {
        return Err(SquelchError::invalid_input(
            "filter expression must contain at least one path",
        ));
    }
    if raw_paths.len() > MAX_FILTER_PATHS {
        return Err(SquelchError::invalid_input(format!(
            "filter expression exceeds maximum of {MAX_FILTER_PATHS} paths"
        )));
    }

    let mut parsed_paths = Vec::with_capacity(raw_paths.len());
    for raw in raw_paths {
        parsed_paths.push(parse_path(&raw)?);
    }

    let mut merged: Option<Projected> = None;
    for segments in &parsed_paths {
        if let Some(projected) = project_segments(value, segments) {
            merged = Some(match merged {
                Some(acc) => merge_projected(acc, projected),
                None => projected,
            });
        }
    }

    Ok(merged.map_or_else(|| empty_like(value), Projected::into_value))
}

fn empty_like(value: &Value) -> Value {
    match value {
        Value::Array(_) => Value::Array(Vec::new()),
        Value::Object(_) => Value::Object(Map::new()),
        _ => Value::Null,
    }
}

fn split_top_level_paths(expr: &str) -> Result<Vec<String>, SquelchError> {
    let mut paths = Vec::new();
    let mut current = String::new();
    let mut bracket_depth: usize = 0;

    for ch in expr.chars() {
        match ch {
            '[' => {
                bracket_depth = bracket_depth.saturating_add(1);
                current.push(ch);
            }
            ']' => {
                if bracket_depth == 0 {
                    return Err(SquelchError::invalid_input(
                        "unexpected ']' in filter expression",
                    ));
                }
                bracket_depth -= 1;
                current.push(ch);
            }
            ',' if bracket_depth == 0 => {
                let trimmed = current.trim();
                if trimmed.is_empty() {
                    return Err(SquelchError::invalid_input(
                        "empty path segment in filter expression",
                    ));
                }
                paths.push(trimmed.to_owned());
                current.clear();
            }
            _ => current.push(ch),
        }
    }

    if bracket_depth != 0 {
        return Err(SquelchError::invalid_input(
            "unclosed '[' in filter expression",
        ));
    }

    let trimmed = current.trim();
    if !trimmed.is_empty() {
        paths.push(trimmed.to_owned());
    } else if !paths.is_empty() {
        return Err(SquelchError::invalid_input(
            "trailing ',' in filter expression",
        ));
    }

    Ok(paths)
}

fn push_segment(
    segments: &mut Vec<Segment>,
    segment: Segment,
    raw: &str,
) -> Result<(), SquelchError> {
    if segments.len() >= MAX_PATH_SEGMENTS {
        return Err(SquelchError::invalid_input(format!(
            "filter path '{raw}' exceeds maximum of {MAX_PATH_SEGMENTS} segments"
        )));
    }
    segments.push(segment);
    Ok(())
}

fn parse_path(raw: &str) -> Result<Vec<Segment>, SquelchError> {
    let mut segments = Vec::new();
    let mut chars = raw.chars().peekable();
    let mut field = String::new();
    let mut expect_field = false;
    let mut after_bracket = false;

    while let Some(&ch) = chars.peek() {
        match ch {
            '.' => {
                chars.next();
                if !field.is_empty() {
                    push_segment(
                        &mut segments,
                        Segment::Field(std::mem::take(&mut field)),
                        raw,
                    )?;
                    expect_field = true;
                    after_bracket = false;
                } else if after_bracket {
                    expect_field = true;
                    after_bracket = false;
                } else if segments.is_empty() {
                    return Err(SquelchError::invalid_input(format!(
                        "leading '.' in filter path '{raw}'"
                    )));
                } else {
                    return Err(SquelchError::invalid_input(format!(
                        "consecutive '.' in filter path '{raw}'"
                    )));
                }
            }
            '[' => {
                if expect_field {
                    return Err(SquelchError::invalid_input(format!(
                        "unexpected '[' after '.' in filter path '{raw}'"
                    )));
                }
                if !field.is_empty() {
                    push_segment(
                        &mut segments,
                        Segment::Field(std::mem::take(&mut field)),
                        raw,
                    )?;
                }
                chars.next();
                let mut inside = String::new();
                let mut closed = false;
                for inner in chars.by_ref() {
                    if inner == ']' {
                        closed = true;
                        break;
                    }
                    inside.push(inner);
                }
                if !closed {
                    return Err(SquelchError::invalid_input(format!(
                        "unclosed '[' in filter path '{raw}'"
                    )));
                }
                push_segment(&mut segments, parse_bracket(&inside, raw)?, raw)?;
                after_bracket = true;
                expect_field = false;
            }
            ']' => {
                return Err(SquelchError::invalid_input(format!(
                    "unexpected ']' in filter path '{raw}'"
                )));
            }
            _ => {
                if after_bracket {
                    return Err(SquelchError::invalid_input(format!(
                        "expected '.' or '[' after ']' in filter path '{raw}'"
                    )));
                }
                chars.next();
                field.push(ch);
                expect_field = false;
            }
        }
    }

    if !field.is_empty() {
        push_segment(&mut segments, Segment::Field(field), raw)?;
    }

    if expect_field {
        return Err(SquelchError::invalid_input(format!(
            "trailing '.' in filter path '{raw}'"
        )));
    }

    if segments.is_empty() {
        return Err(SquelchError::invalid_input(format!(
            "empty filter path '{raw}'"
        )));
    }

    Ok(segments)
}

fn parse_bracket(inside: &str, raw: &str) -> Result<Segment, SquelchError> {
    let trimmed = inside.trim();
    if trimmed == "*" {
        return Ok(Segment::Wildcard);
    }

    let separator = if trimmed.contains(':') {
        Some(':')
    } else if trimmed.contains(',') {
        Some(',')
    } else {
        None
    };

    if let Some(sep) = separator {
        let mut parts = trimmed.split(sep);
        let start_str = parts.next().unwrap_or("").trim();
        let end_str = parts.next().unwrap_or("").trim();
        if parts.next().is_some() {
            return Err(SquelchError::invalid_input(format!(
                "invalid slice '[{trimmed}]' in filter path '{raw}'"
            )));
        }
        let start = parse_optional_usize(start_str, raw)?;
        let end = parse_optional_usize(end_str, raw)?;
        return Ok(Segment::Slice { start, end });
    }

    let idx = trimmed.parse::<usize>().map_err(|_| {
        SquelchError::invalid_input(format!(
            "invalid array index '[{trimmed}]' in filter path '{raw}'"
        ))
    })?;
    Ok(Segment::Index(idx))
}

fn parse_optional_usize(text: &str, raw: &str) -> Result<Option<usize>, SquelchError> {
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<usize>().map(Some).map_err(|_| {
        SquelchError::invalid_input(format!("invalid bound '{text}' in filter path '{raw}'"))
    })
}

fn project_segments(value: &Value, segments: &[Segment]) -> Option<Projected> {
    let Some((head, tail)) = segments.split_first() else {
        return Some(Projected::Value(value.clone()));
    };

    match head {
        Segment::Field(name) => {
            let Value::Object(map) = value else {
                return None;
            };
            let child = map.get(name)?;
            let projected = project_segments(child, tail)?;
            let mut out = BTreeMap::new();
            out.insert(name.clone(), projected);
            Some(Projected::Object(out))
        }
        Segment::Index(idx) => {
            let Value::Array(items) = value else {
                return None;
            };
            let child = items.get(*idx)?;
            let projected = project_segments(child, tail)?;
            let mut out = BTreeMap::new();
            out.insert(*idx, projected);
            Some(Projected::Array(out))
        }
        Segment::Slice { start, end } => {
            let Value::Array(items) = value else {
                return None;
            };
            let from = start.unwrap_or(0).min(items.len());
            let to = end.unwrap_or(items.len()).min(items.len());
            let mut out = BTreeMap::new();
            if from < to {
                for (offset, item) in items[from..to].iter().enumerate() {
                    if let Some(projected) = project_segments(item, tail) {
                        out.insert(from + offset, projected);
                    }
                }
            }
            Some(Projected::Array(out))
        }
        Segment::Wildcard => {
            let Value::Array(items) = value else {
                return None;
            };
            let mut out = BTreeMap::new();
            for (idx, item) in items.iter().enumerate() {
                if let Some(projected) = project_segments(item, tail) {
                    out.insert(idx, projected);
                }
            }
            Some(Projected::Array(out))
        }
    }
}

fn merge_projected(left: Projected, right: Projected) -> Projected {
    match (left, right) {
        (Projected::Object(mut left_map), Projected::Object(right_map)) => {
            for (key, right_val) in right_map {
                let merged = match left_map.remove(&key) {
                    Some(left_val) => merge_projected(left_val, right_val),
                    None => right_val,
                };
                left_map.insert(key, merged);
            }
            Projected::Object(left_map)
        }
        (Projected::Array(mut left_arr), Projected::Array(right_arr)) => {
            for (idx, right_val) in right_arr {
                let merged = match left_arr.remove(&idx) {
                    Some(left_val) => merge_projected(left_val, right_val),
                    None => right_val,
                };
                left_arr.insert(idx, merged);
            }
            Projected::Array(left_arr)
        }
        (Projected::Value(left_val), Projected::Object(_) | Projected::Array(_)) => {
            Projected::Value(left_val)
        }
        (_, right_val) => right_val,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::filter_value;

    #[test]
    fn projects_dot_paths_and_array_slices() {
        let payload = json!({
            "items": [
                { "id": 1, "name": "alpha", "extra": true },
                { "id": 2, "name": "beta", "extra": false },
                { "id": 3, "name": "gamma", "extra": true }
            ],
            "summary": { "score": 98, "grade": "A" },
            "unused": "drop"
        });

        let filtered = filter_value(&payload, "items[0,2].name,summary.score");
        assert!(filtered.is_ok());
        assert_eq!(
            filtered.ok(),
            Some(json!({
                "items": [
                    { "name": "alpha" },
                    { "name": "beta" }
                ],
                "summary": { "score": 98 }
            }))
        );
    }

    #[test]
    fn merges_multiple_fields_on_same_slice() {
        let payload = json!({
            "items": [
                { "id": 1, "name": "alpha", "secret": "x" },
                { "id": 2, "name": "beta", "secret": "y" }
            ]
        });

        let filtered = filter_value(&payload, "items[*].id,items[*].name");
        assert!(filtered.is_ok());
        assert_eq!(
            filtered.ok(),
            Some(json!({
                "items": [
                    { "id": 1, "name": "alpha" },
                    { "id": 2, "name": "beta" }
                ]
            }))
        );
    }

    #[test]
    fn supports_single_index_and_colon_slice() {
        let payload = json!({
            "items": [
                { "name": "a" },
                { "name": "b" },
                { "name": "c" }
            ]
        });

        let single = filter_value(&payload, "items[1].name");
        assert_eq!(single.ok(), Some(json!({ "items": [{ "name": "b" }] })));

        let colon = filter_value(&payload, "items[1:3].name");
        assert_eq!(
            colon.ok(),
            Some(json!({ "items": [{ "name": "b" }, { "name": "c" }] }))
        );
    }

    #[test]
    fn rejects_malformed_filter_expressions() {
        let payload = json!({ "a": 1 });
        assert!(filter_value(&payload, "").is_err());
        assert!(filter_value(&payload, "items[0").is_err());
        assert!(filter_value(&payload, "items[abc]").is_err());
        assert!(filter_value(&payload, "a,,b").is_err());
        assert!(filter_value(&payload, "a..b").is_err());
        assert!(filter_value(&payload, ".a").is_err());
        assert!(filter_value(&payload, "a.").is_err());
        assert!(filter_value(&payload, "items[0].").is_err());
        assert!(filter_value(&payload, "items[0]name").is_err());
        assert!(filter_value(&payload, "items.[0]").is_err());

        let exact_limit = (0..32)
            .map(|i| format!("k{i}"))
            .collect::<Vec<_>>()
            .join(".");
        assert!(filter_value(&payload, &exact_limit).is_ok());

        let over_limit = (0..33)
            .map(|i| format!("k{i}"))
            .collect::<Vec<_>>()
            .join(".");
        assert!(filter_value(&payload, &over_limit).is_err());
    }

    #[test]
    fn preserves_original_array_indices_when_merging_multiple_paths() {
        let payload = json!({
            "items": [
                { "id": 1, "name": "alpha", "optional": "x" },
                { "id": 2, "name": "beta" },
                { "id": 3, "name": "gamma", "optional": "z" }
            ],
            "matrix": [[10, 20], [30, 40]]
        });

        assert_eq!(
            filter_value(&payload, "items[0].id,items[1].name").ok(),
            Some(json!({
                "items": [
                    { "id": 1 },
                    { "name": "beta" }
                ]
            }))
        );

        assert_eq!(
            filter_value(&payload, "items[0].name,items[1].name").ok(),
            Some(json!({
                "items": [
                    { "name": "alpha" },
                    { "name": "beta" }
                ]
            }))
        );

        assert_eq!(
            filter_value(&payload, "items[*].id,items[*].optional").ok(),
            Some(json!({
                "items": [
                    { "id": 1, "optional": "x" },
                    { "id": 2 },
                    { "id": 3, "optional": "z" }
                ]
            }))
        );

        assert_eq!(
            filter_value(&payload, "matrix[0][1]").ok(),
            Some(json!({ "matrix": [[20]] }))
        );
    }

    #[test]
    fn keeps_full_ancestor_subtree_when_narrower_descendant_follows() {
        let payload = json!({
            "summary": { "score": 98, "grade": "A" },
            "items": [
                { "id": 1, "name": "alpha" },
                { "id": 2, "name": "beta" }
            ],
            "unused": "drop"
        });

        assert_eq!(
            filter_value(&payload, "summary,summary.score").ok(),
            Some(json!({
                "summary": { "score": 98, "grade": "A" }
            }))
        );

        assert_eq!(
            filter_value(&payload, "items,items[0].name").ok(),
            Some(json!({
                "items": [
                    { "id": 1, "name": "alpha" },
                    { "id": 2, "name": "beta" }
                ]
            }))
        );
    }
}
