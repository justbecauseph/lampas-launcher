use anyhow::{Result, bail};
use serde_json::Value as JsonValue;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value as TomlEditValue};

use crate::config_patch::types::{ConfigOperation, ConfigPatchAdapter, PatchResult, PathSegment};

pub struct TomlConfigAdapter;

fn json_to_toml_edit_value(val: &JsonValue) -> Result<TomlEditValue> {
    match val {
        JsonValue::Bool(b) => Ok(TomlEditValue::from(*b)),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(TomlEditValue::from(i))
            } else if let Some(f) = n.as_f64() {
                Ok(TomlEditValue::from(f))
            } else {
                bail!("Unsupported TOML number: {n}")
            }
        }
        JsonValue::String(s) => Ok(TomlEditValue::from(s.as_str())),
        JsonValue::Array(arr) => {
            let mut toml_arr = Array::new();
            for item in arr {
                toml_arr.push(json_to_toml_edit_value(item)?);
            }
            Ok(TomlEditValue::Array(toml_arr))
        }
        JsonValue::Object(map) => {
            let mut tbl = InlineTable::new();
            for (k, v) in map {
                tbl.insert(k, json_to_toml_edit_value(v)?);
            }
            Ok(TomlEditValue::InlineTable(tbl))
        }
        JsonValue::Null => bail!("TOML does not support null values"),
    }
}

fn toml_val_to_json(val: &toml::Value) -> JsonValue {
    match val {
        toml::Value::Boolean(b) => JsonValue::Bool(*b),
        toml::Value::Integer(i) => JsonValue::Number((*i).into()),
        toml::Value::Float(f) => serde_json::Number::from_f64(*f)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null),
        toml::Value::String(s) => JsonValue::String(s.clone()),
        toml::Value::Datetime(dt) => JsonValue::String(dt.to_string()),
        toml::Value::Array(arr) => JsonValue::Array(arr.iter().map(toml_val_to_json).collect()),
        toml::Value::Table(tbl) => {
            let mut map = serde_json::Map::new();
            for (k, v) in tbl {
                map.insert(k.clone(), toml_val_to_json(v));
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

fn get_nested_toml<'a>(doc: &'a toml::Value, path: &[PathSegment]) -> Option<&'a toml::Value> {
    let mut cur = doc;
    for seg in path {
        match seg {
            PathSegment::Key(k) => cur = cur.as_table()?.get(k)?,
            PathSegment::Index(i) => cur = cur.as_array()?.get(*i)?,
        }
    }
    Some(cur)
}

fn apply_crlf(s: &str) -> String {
    let normalized = s.replace("\r\n", "\n");
    normalized.replace('\n', "\r\n")
}

/// Maximum operations accepted in one patch.
const MAX_OPERATIONS: usize = 1024;

impl ConfigPatchAdapter for TomlConfigAdapter {
    fn can_create(&self) -> bool {
        true
    }

    fn validate(&self, source: &str) -> Result<()> {
        if source.trim().is_empty() {
            return Ok(());
        }
        toml::from_str::<toml::Table>(source)
            .map_err(|e| anyhow::anyhow!("TOML parse error: {e}"))?;
        Ok(())
    }

    fn apply(&self, source: &str, operations: &[ConfigOperation]) -> Result<PatchResult> {
        self.validate(source)?;
        let is_crlf = source.contains("\r\n");
        let mut doc = source
            .parse::<DocumentMut>()
            .map_err(|e| anyhow::anyhow!("TOML parse error: {e}"))?;
        let mut changed = false;
        let mut details = Vec::new();
        if operations.len() > MAX_OPERATIONS {
            bail!("TOML patch has more than {MAX_OPERATIONS} operations");
        }

        for op in operations {
            let path = match op {
                ConfigOperation::Set { path, .. } | ConfigOperation::Remove { path } => path,
                ConfigOperation::ReplaceLiteral { .. } => {
                    bail!("TOML adapter does not support 'replaceLiteral' operations");
                }
            };
            if path.is_empty() {
                bail!("TOML operation path must not be empty");
            }

            let cur_str = doc.to_string();
            let parsed: toml::Value = if cur_str.trim().is_empty() {
                toml::Value::Table(toml::map::Map::new())
            } else {
                toml::Value::Table(toml::from_str::<toml::Table>(&cur_str)?)
            };
            let existing_json = get_nested_toml(&parsed, path).map(toml_val_to_json);
            let joined: Vec<String> = path.iter().map(|p| p.as_str()).collect();
            let path_label = joined.join(".");

            match op {
                ConfigOperation::Set { value, .. } => {
                    if let Some(ref ex) = existing_json
                        && json_deep_equal(ex, value)
                    {
                        continue;
                    }
                    details.push(format!(
                        "{path_label}: {} → {}",
                        existing_json
                            .as_ref()
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "(unset)".to_string()),
                        value
                    ));

                    let new_val = json_to_toml_edit_value(value)?;
                    let mut table: &mut Table = doc.as_table_mut();
                    for seg in &path[..path.len() - 1] {
                        let key = seg.as_str();
                        if !table.contains_key(&key) {
                            let mut new_tbl = Table::new();
                            new_tbl.set_implicit(false);
                            table.insert(&key, Item::Table(new_tbl));
                        }
                        table = table
                            .get_mut(&key)
                            .and_then(|item| item.as_table_mut())
                            .ok_or_else(|| {
                                anyhow::anyhow!("Cannot traverse non-table TOML segment '{key}'")
                            })?;
                    }
                    let leaf_key = path[path.len() - 1].as_str();
                    if let Some(existing_item) = table.get_mut(&leaf_key) {
                        if let Some(existing_val) = existing_item.as_value_mut() {
                            let decor = existing_val.decor().clone();
                            *existing_val = new_val;
                            *existing_val.decor_mut() = decor;
                        } else {
                            *existing_item = Item::Value(new_val);
                        }
                    } else {
                        table.insert(&leaf_key, Item::Value(new_val));
                    }
                    changed = true;
                }
                ConfigOperation::Remove { .. } => {
                    if existing_json.is_none() {
                        continue;
                    }
                    details.push(format!(
                        "{path_label}: removed ({})",
                        existing_json.as_ref().unwrap()
                    ));
                    let mut table: &mut Table = doc.as_table_mut();
                    let mut missing = false;
                    for seg in &path[..path.len() - 1] {
                        let key = seg.as_str();
                        if !table.get(&key).is_some_and(|i| i.is_table()) {
                            missing = true;
                            break;
                        }
                        table = table.get_mut(&key).unwrap().as_table_mut().unwrap();
                    }
                    if !missing {
                        let leaf_key = path[path.len() - 1].as_str();
                        table.remove(&leaf_key);
                        changed = true;
                    }
                }
                ConfigOperation::ReplaceLiteral { .. } => unreachable!(),
            }
        }

        let output = if changed {
            let rendered = doc.to_string();
            let with_create_eol = if source.is_empty() && !rendered.starts_with('\n') {
                format!("\n\n{rendered}")
            } else {
                rendered
            };
            if is_crlf {
                apply_crlf(&with_create_eol)
            } else {
                with_create_eol
            }
        } else {
            source.to_string()
        };

        Ok(PatchResult {
            changed,
            output,
            details,
        })
    }
}
