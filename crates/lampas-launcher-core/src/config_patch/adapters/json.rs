use anyhow::{Result, bail};
use jsonc_parser::ParseOptions;
use jsonc_parser::cst::{CstContainerNode, CstNode, CstObject, CstRootNode};
use serde_json::Value as JsonValue;

use crate::config_patch::types::{ConfigOperation, ConfigPatchAdapter, PatchResult, PathSegment};

pub struct JsonConfigAdapter;

/// Maximum operations accepted in one patch.
const MAX_OPERATIONS: usize = 1024;

fn parse_options() -> ParseOptions {
    ParseOptions {
        allow_comments: true,
        allow_trailing_commas: false,
        allow_loose_object_property_names: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    }
}

fn jsonc_val_to_serde(val: jsonc_parser::JsonValue<'_>) -> JsonValue {
    match val {
        jsonc_parser::JsonValue::String(s) => JsonValue::String(s.into_owned()),
        jsonc_parser::JsonValue::Boolean(b) => JsonValue::Bool(b),
        jsonc_parser::JsonValue::Number(n) => {
            if let Ok(i) = n.parse::<i64>() {
                JsonValue::Number(i.into())
            } else if let Ok(f) = n.parse::<f64>() {
                serde_json::Number::from_f64(f)
                    .map(JsonValue::Number)
                    .unwrap_or(JsonValue::Null)
            } else {
                JsonValue::String(n.to_owned())
            }
        }
        jsonc_parser::JsonValue::Null => JsonValue::Null,
        jsonc_parser::JsonValue::Array(arr) => {
            JsonValue::Array(arr.into_iter().map(jsonc_val_to_serde).collect())
        }
        jsonc_parser::JsonValue::Object(obj) => {
            let mut map = serde_json::Map::new();
            for (k, v) in obj {
                map.insert(k.into_owned(), jsonc_val_to_serde(v));
            }
            JsonValue::Object(map)
        }
    }
}

fn json_deep_equal(a: &JsonValue, b: &JsonValue) -> bool {
    match (a, b) {
        (JsonValue::Number(na), JsonValue::Number(nb)) => {
            if let (Some(ia), Some(ib)) = (na.as_i64(), nb.as_i64()) {
                ia == ib
            } else if let (Some(fa), Some(fb)) = (na.as_f64(), nb.as_f64()) {
                fa == fb
            } else {
                na == nb
            }
        }
        (JsonValue::Array(aa), JsonValue::Array(ab)) => {
            aa.len() == ab.len() && aa.iter().zip(ab.iter()).all(|(x, y)| json_deep_equal(x, y))
        }
        (JsonValue::Object(oa), JsonValue::Object(ob)) => {
            oa.len() == ob.len()
                && oa
                    .iter()
                    .all(|(k, va)| ob.get(k).is_some_and(|vb| json_deep_equal(va, vb)))
        }
        _ => a == b,
    }
}

fn get_nested<'a>(root: &'a JsonValue, path: &[PathSegment]) -> Option<&'a JsonValue> {
    let mut cur = root;
    for seg in path {
        match seg {
            PathSegment::Key(k) => cur = cur.as_object()?.get(k)?,
            PathSegment::Index(i) => cur = cur.as_array()?.get(*i)?,
        }
    }
    Some(cur)
}

fn to_cst_input(val: &JsonValue) -> jsonc_parser::cst::CstInputValue {
    use jsonc_parser::cst::CstInputValue;
    match val {
        JsonValue::Null => CstInputValue::Null,
        JsonValue::Bool(b) => CstInputValue::Bool(*b),
        JsonValue::Number(n) => CstInputValue::Number(n.to_string()),
        JsonValue::String(s) => CstInputValue::String(s.clone()),
        JsonValue::Array(arr) => CstInputValue::Array(arr.iter().map(to_cst_input).collect()),
        JsonValue::Object(obj) => CstInputValue::Object(
            obj.iter()
                .map(|(k, v)| (k.clone(), to_cst_input(v)))
                .collect(),
        ),
    }
}

fn set_cst_path(obj: &CstObject, path: &[PathSegment], value: &JsonValue) -> Result<()> {
    if path.is_empty() {
        bail!("JSON path must not be empty");
    }
    if path.len() == 1 {
        let key = path[0].as_str();
        let input = to_cst_input(value);
        if let Some(prop) = obj.get(&key) {
            prop.set_value(input);
        } else {
            obj.append(&key, input);
        }
        return Ok(());
    }

    let key = path[0].as_str();
    if let Some(prop) = obj.get(&key) {
        if let Some(CstNode::Container(CstContainerNode::Object(child_obj))) = prop.value() {
            return set_cst_path(&child_obj, &path[1..], value);
        }
        // Replace non-object with nested object
        let mut cur = value.clone();
        for seg in path[1..].iter().rev() {
            let mut m = serde_json::Map::new();
            m.insert(seg.as_str(), cur);
            cur = JsonValue::Object(m);
        }
        prop.set_value(to_cst_input(&cur));
        return Ok(());
    }

    // Build nested object for missing intermediate keys
    let mut cur = value.clone();
    for seg in path[1..].iter().rev() {
        let mut m = serde_json::Map::new();
        m.insert(seg.as_str(), cur);
        cur = JsonValue::Object(m);
    }
    obj.append(&key, to_cst_input(&cur));
    Ok(())
}

fn remove_cst_path(obj: &CstObject, path: &[PathSegment]) -> bool {
    if path.is_empty() {
        return false;
    }
    let key = path[0].as_str();
    let Some(prop) = obj.get(&key) else {
        return false;
    };
    if path.len() == 1 {
        prop.remove();
        return true;
    }
    if let Some(CstNode::Container(CstContainerNode::Object(child_obj))) = prop.value() {
        return remove_cst_path(&child_obj, &path[1..]);
    }
    false
}

/// Drops a standalone `//` comment left directly before a closing brace, but only
/// in the vicinity of the edit (between `before` and `s`'s changed region), so
/// unrelated comments elsewhere in the file are preserved.
fn strip_orphan_comment_before_close(before: &str, s: &str) -> String {
    let old_lines: Vec<&str> = before.split('\n').collect();
    let lines: Vec<&str> = s.split('\n').collect();
    let prefix = old_lines
        .iter()
        .zip(lines.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let max_suffix =
        old_lines.len().min(lines.len()) - prefix.min(old_lines.len().min(lines.len()));
    let suffix = old_lines
        .iter()
        .rev()
        .zip(lines.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    let window_start = prefix.saturating_sub(1);
    let window_end = lines.len().saturating_sub(suffix);

    let mut out = Vec::with_capacity(lines.len());
    for i in 0..lines.len() {
        let trimmed = lines[i].trim();
        let next_is_close = lines
            .get(i + 1)
            .is_some_and(|n| matches!(n.trim(), "}" | "},"));
        if trimmed.starts_with("//") && next_is_close && i >= window_start && i <= window_end {
            continue;
        }
        out.push(lines[i]);
    }
    out.join("\n")
}
impl ConfigPatchAdapter for JsonConfigAdapter {
    fn can_create(&self) -> bool {
        true
    }

    fn validate(&self, source: &str) -> Result<()> {
        if source.trim().is_empty() {
            return Ok(());
        }
        jsonc_parser::parse_to_value(source, &parse_options())
            .map_err(|e| anyhow::anyhow!("JSON parse error: {e}"))?;
        Ok(())
    }

    fn apply(&self, source: &str, operations: &[ConfigOperation]) -> Result<PatchResult> {
        self.validate(source)?;
        let mut current = if source.trim().is_empty() {
            "{}".to_string()
        } else {
            source.to_string()
        };
        let mut changed = false;
        let mut details = Vec::new();
        if operations.len() > MAX_OPERATIONS {
            bail!("JSON patch has more than {MAX_OPERATIONS} operations");
        }

        for op in operations {
            let path = match op {
                ConfigOperation::Set { path, .. } | ConfigOperation::Remove { path } => path,
                ConfigOperation::ReplaceLiteral { .. } => {
                    bail!("JSON adapter does not support 'replaceLiteral' operations");
                }
            };

            let parsed_opt = jsonc_parser::parse_to_value(&current, &parse_options())
                .map_err(|e| anyhow::anyhow!("JSON parse error: {e}"))?;
            let parsed_json = parsed_opt
                .map(jsonc_val_to_serde)
                .unwrap_or(JsonValue::Null);
            let existing = get_nested(&parsed_json, path);
            let joined: Vec<String> = path.iter().map(|p| p.as_str()).collect();
            let path_label = joined.join(".");

            match op {
                ConfigOperation::Set { value, .. } => {
                    if let Some(ex) = existing
                        && json_deep_equal(ex, value)
                    {
                        continue;
                    }
                    details.push(format!(
                        "{path_label}: {} → {}",
                        existing
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "(unset)".to_string()),
                        value
                    ));

                    let root = CstRootNode::parse(&current, &parse_options())
                        .map_err(|e| anyhow::anyhow!("JSON parse error: {e}"))?;
                    let obj = root
                        .object_value()
                        .ok_or_else(|| anyhow::anyhow!("JSON root is not an object"))?;
                    set_cst_path(&obj, path, value)?;
                    current = if source.trim().is_empty() && current == "{}" {
                        // Match TypeScript jsonc-parser 2-space pretty formatting (including multi-line arrays)
                        let v = jsonc_parser::parse_to_value(&root.to_string(), &parse_options())?
                            .map(jsonc_val_to_serde)
                            .unwrap_or(JsonValue::Null);
                        serde_json::to_string_pretty(&v)?
                    } else {
                        root.to_string()
                    };
                    changed = true;
                }
                ConfigOperation::Remove { .. } => {
                    let Some(ex) = existing else {
                        continue;
                    };
                    details.push(format!("{path_label}: removed ({ex})"));

                    let root = CstRootNode::parse(&current, &parse_options())
                        .map_err(|e| anyhow::anyhow!("JSON parse error: {e}"))?;
                    if let Some(obj) = root.object_value()
                        && remove_cst_path(&obj, path)
                    {
                        let rendered = root.to_string();
                        // TypeScript jsonc-parser modify(..., undefined) also drops a standalone
                        // line comment immediately preceding the removed property.
                        current = strip_orphan_comment_before_close(&current, &rendered);
                        changed = true;
                    }
                }
                ConfigOperation::ReplaceLiteral { .. } => unreachable!(),
            }
        }

        Ok(PatchResult {
            changed,
            output: current,
            details,
        })
    }
}
