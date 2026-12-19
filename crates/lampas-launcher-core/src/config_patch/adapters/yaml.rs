use std::collections::HashMap;
use std::sync::LazyLock;

use anyhow::{Result, bail};
use regex::Regex;
use serde_json::Value as JsonValue;
use yaml_rust2::parser::{Event, EventReceiver, Parser};
use yaml_rust2::{Yaml, YamlLoader};

use crate::config_patch::types::{ConfigOperation, ConfigPatchAdapter, PatchResult, PathSegment};

pub struct YamlConfigAdapter;

/// Maximum operations accepted in one patch.
const MAX_OPERATIONS: usize = 1024;
/// Maximum YAML aliases accepted in a document (alias-expansion DoS guard).
const MAX_YAML_ALIASES: usize = 64;
/// Maximum expanded YAML nodes permitted after alias expansion.
const MAX_YAML_EXPANDED_NODES: usize = 100_000;

static KEY_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([^:\s#][^:]*?)(:\s*)(.*)$").expect("valid regex"));

#[derive(Default)]
struct AliasGuard {
    aliases: usize,
    total_nodes: usize,
    stack: Vec<(usize, usize)>,
    anchor_sizes: HashMap<usize, usize>,
    exceeded: Option<&'static str>,
}

impl EventReceiver for AliasGuard {
    fn on_event(&mut self, ev: Event) {
        if self.exceeded.is_some() {
            return;
        }
        match ev {
            Event::Scalar(_, _, anchor, _) => {
                self.total_nodes = self.total_nodes.saturating_add(1);
                if let Some(top) = self.stack.last_mut() {
                    top.1 = top.1.saturating_add(1);
                }
                if anchor != 0 {
                    self.anchor_sizes.insert(anchor, 1);
                }
            }
            Event::SequenceStart(anchor, _) | Event::MappingStart(anchor, _) => {
                self.total_nodes = self.total_nodes.saturating_add(1);
                self.stack.push((anchor, 1));
            }
            Event::SequenceEnd | Event::MappingEnd => {
                if let Some((anchor, size)) = self.stack.pop() {
                    if anchor != 0 {
                        self.anchor_sizes.insert(anchor, size);
                    }
                    if let Some(parent) = self.stack.last_mut() {
                        parent.1 = parent.1.saturating_add(size);
                    }
                }
            }
            Event::Alias(id) => {
                self.aliases += 1;
                let expanded = self.anchor_sizes.get(&id).copied().unwrap_or(1);
                self.total_nodes = self.total_nodes.saturating_add(expanded);
                if let Some(top) = self.stack.last_mut() {
                    top.1 = top.1.saturating_add(expanded);
                }
            }
            _ => {}
        }
        if self.aliases > MAX_YAML_ALIASES {
            self.exceeded = Some("YAML document has too many aliases");
        } else if self.total_nodes > MAX_YAML_EXPANDED_NODES {
            self.exceeded = Some("YAML document exceeds expanded node limit");
        }
    }
}

/// Splits the text after `key:` into the value and its trailing whitespace/comment.
/// A `#` only starts a comment outside quotes and after whitespace.
fn split_value_comment(rest: &str) -> (&str, &str) {
    let bytes = rest.as_bytes();
    let mut i = 0usize;
    if let Some(&q) = bytes.first()
        && (q == b'"' || q == b'\'')
    {
        i = 1;
        while i < bytes.len() {
            if q == b'"' && bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if q == b'\'' && bytes[i] == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                i += 1;
                break;
            }
            if bytes[i] == q {
                i += 1;
                break;
            }
            i += 1;
        }
        i = i.min(bytes.len());
    }
    let mut comment_start = rest.len();
    while i < bytes.len() {
        if bytes[i] == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            comment_start = i;
            break;
        }
        i += 1;
    }
    let val = rest[..comment_start].trim_end();
    (val, &rest[val.len()..])
}

fn yaml_to_json(y: &Yaml) -> JsonValue {
    match y {
        Yaml::Real(s) => s
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(JsonValue::Number)
            .unwrap_or_else(|| JsonValue::String(s.clone())),
        Yaml::Integer(i) => JsonValue::Number((*i).into()),
        Yaml::String(s) => JsonValue::String(s.clone()),
        Yaml::Boolean(b) => JsonValue::Bool(*b),
        Yaml::Array(arr) => JsonValue::Array(arr.iter().map(yaml_to_json).collect()),
        Yaml::Hash(map) => {
            let mut obj = serde_json::Map::new();
            for (k, v) in map {
                let key = match k {
                    Yaml::String(s) => s.clone(),
                    Yaml::Integer(i) => i.to_string(),
                    Yaml::Boolean(b) => b.to_string(),
                    _ => format!("{k:?}"),
                };
                obj.insert(key, yaml_to_json(v));
            }
            JsonValue::Object(obj)
        }
        Yaml::Null | Yaml::BadValue | Yaml::Alias(_) => JsonValue::Null,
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

fn format_yaml_scalar(val: &JsonValue) -> String {
    match val {
        JsonValue::Null => "null".to_string(),
        JsonValue::Bool(b) => b.to_string(),
        JsonValue::Number(n) => n.to_string(),
        JsonValue::String(s) => {
            if s.is_empty()
                || s.contains(':')
                || s.contains('#')
                || s.chars().any(char::is_control)
                || s.starts_with(|c: char| "[{&*!|>'\"%@`,".contains(c))
                || s.starts_with("- ")
                || s.starts_with("? ")
                || s == "-"
                || s == "?"
                || s.starts_with(' ')
                || s.ends_with(' ')
                || matches!(
                    s.to_ascii_lowercase().as_str(),
                    "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "~"
                )
                || s.parse::<f64>().is_ok()
            {
                serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
            } else {
                s.clone()
            }
        }
        JsonValue::Array(_) | JsonValue::Object(_) => val.to_string(),
    }
}

fn format_nested_yaml_lines(path: &[String], value: &JsonValue, base_indent: usize) -> Vec<String> {
    let mut out = Vec::new();
    for (idx, key) in path.iter().enumerate() {
        let indent = " ".repeat(base_indent + idx * 2);
        if idx == path.len() - 1 {
            out.push(format!("{indent}{key}: {}", format_yaml_scalar(value)));
        } else {
            out.push(format!("{indent}{key}:"));
        }
    }
    out
}

fn key_indent(line: &str) -> Option<(usize, &str, &str, &str, &str)> {
    let trimmed_start = line.trim_start_matches(' ');
    if trimmed_start.is_empty() || trimmed_start.starts_with('#') || trimmed_start.starts_with('-')
    {
        return None;
    }
    let indent = line.len() - trimmed_start.len();
    let caps = KEY_LINE_RE.captures(trimmed_start)?;
    let key = caps.get(1)?.as_str().trim_matches('"').trim_matches('\'');
    let colon_ws = caps.get(2)?.as_str();
    let (val, comment) = split_value_comment(caps.get(3)?.as_str());
    Some((indent, key, colon_ws, val, comment))
}

impl ConfigPatchAdapter for YamlConfigAdapter {
    fn can_create(&self) -> bool {
        true
    }

    fn validate(&self, source: &str) -> Result<()> {
        if source.trim().is_empty() {
            return Ok(());
        }
        let mut guard = AliasGuard::default();
        Parser::new_from_str(source)
            .load(&mut guard, true)
            .map_err(|e| anyhow::anyhow!("YAML parse error: {e}"))?;
        if let Some(msg) = guard.exceeded {
            bail!("{msg}");
        }
        YamlLoader::load_from_str(source).map_err(|e| anyhow::anyhow!("YAML parse error: {e}"))?;
        Ok(())
    }

    fn apply(&self, source: &str, operations: &[ConfigOperation]) -> Result<PatchResult> {
        self.validate(source)?;
        // eemeli/yaml doc.toString() normalizes line endings to LF on output
        let eol = "\n";
        let mut current = source.to_string();
        let mut changed = false;
        let mut details = Vec::new();
        if operations.len() > MAX_OPERATIONS {
            bail!("YAML patch has more than {MAX_OPERATIONS} operations");
        }
        let mut parsed_cache: Option<JsonValue> = None;

        for op in operations {
            let path = match op {
                ConfigOperation::Set { path, .. } | ConfigOperation::Remove { path } => path,
                ConfigOperation::ReplaceLiteral { .. } => {
                    bail!("YAML adapter does not support 'replaceLiteral' operations");
                }
            };
            if path.is_empty() {
                bail!("YAML operation path must not be empty");
            }

            if parsed_cache.is_none() {
                let docs = YamlLoader::load_from_str(&current)
                    .map_err(|e| anyhow::anyhow!("YAML parse error: {e}"))?;
                parsed_cache = Some(
                    docs.first()
                        .map(yaml_to_json)
                        .unwrap_or_else(|| JsonValue::Object(serde_json::Map::new())),
                );
            }
            let existing: Option<JsonValue> = parsed_cache
                .as_ref()
                .and_then(|root| get_nested(root, path))
                .cloned();
            let existing = existing.as_ref();
            let str_path: Vec<String> = path.iter().map(|p| p.as_str()).collect();
            let path_label = str_path.join(".");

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

                    if current.trim().is_empty() {
                        let mut lines = format_nested_yaml_lines(&str_path, value, 0);
                        lines.push(String::new());
                        current = lines.join(eol);
                        parsed_cache = None;
                        changed = true;
                        continue;
                    }

                    let had_trailing_nl = current.ends_with('\n');
                    let mut lines: Vec<String> = current
                        .split("\r\n")
                        .flat_map(|s| s.split('\n'))
                        .map(|s| s.to_string())
                        .collect();
                    if had_trailing_nl && lines.last().is_some_and(|l| l.is_empty()) {
                        lines.pop();
                    }

                    // Walk lines tracking indentation stack to find deepest matching prefix
                    let mut stack: Vec<(usize, String, usize)> = Vec::new();
                    let mut matched_idx: Option<usize> = None;
                    let mut best_prefix_len = 0usize;
                    let mut best_prefix_line = 0usize;
                    let mut best_prefix_indent = 0usize;
                    let mut best_child_indent: Option<usize> = None;

                    for (idx, line) in lines.iter().enumerate() {
                        let Some((indent, key, _, _, _)) = key_indent(line) else {
                            continue;
                        };
                        while let Some(&(top_indent, _, _)) = stack.last() {
                            if indent <= top_indent {
                                stack.pop();
                            } else {
                                break;
                            }
                        }
                        if stack.len() == best_prefix_len
                            && best_prefix_len > 0
                            && indent > best_prefix_indent
                            && best_child_indent.is_none()
                        {
                            best_child_indent = Some(indent);
                        }
                        stack.push((indent, key.to_string(), idx));

                        if stack.len() <= str_path.len()
                            && stack
                                .iter()
                                .zip(str_path.iter())
                                .all(|((_, k, _), target)| k == target)
                        {
                            if stack.len() == str_path.len() {
                                matched_idx = Some(idx);
                                break;
                            } else if stack.len() > best_prefix_len {
                                best_prefix_len = stack.len();
                                best_prefix_line = idx;
                                best_prefix_indent = indent;
                                best_child_indent = None;
                            }
                        }
                    }

                    if let Some(idx) = matched_idx {
                        let line = &lines[idx];
                        if let Some((indent, key, colon_ws, _val, comment)) = key_indent(line) {
                            let ws = " ".repeat(indent);
                            let sep = if colon_ws.trim_end() == ":" && colon_ws.len() > 1 {
                                colon_ws
                            } else {
                                ": "
                            };
                            lines[idx] =
                                format!("{ws}{key}{sep}{}{comment}", format_yaml_scalar(value));
                            changed = true;
                        }
                    } else if best_prefix_len > 0 {
                        // Insert at end of the matched parent block
                        let mut insert_at = best_prefix_line + 1;
                        while insert_at < lines.len() {
                            let l = &lines[insert_at];
                            let t = l.trim();
                            if t.is_empty() || t.starts_with('#') {
                                insert_at += 1;
                                continue;
                            }
                            let ind = l.len() - l.trim_start_matches(' ').len();
                            if ind <= best_prefix_indent {
                                break;
                            }
                            insert_at += 1;
                        }
                        // Backtrack over trailing blank lines before next sibling
                        while insert_at > best_prefix_line + 1
                            && lines[insert_at - 1].trim().is_empty()
                        {
                            insert_at -= 1;
                        }
                        let child_indent = best_child_indent.unwrap_or(best_prefix_indent + 2);
                        let new_lines = format_nested_yaml_lines(
                            &str_path[best_prefix_len..],
                            value,
                            child_indent,
                        );
                        for (offset, nl) in new_lines.into_iter().enumerate() {
                            lines.insert(insert_at + offset, nl);
                        }
                        changed = true;
                    } else {
                        let new_lines = format_nested_yaml_lines(&str_path, value, 0);
                        lines.extend(new_lines);
                        changed = true;
                    }

                    if had_trailing_nl {
                        lines.push(String::new());
                    }
                    current = lines.join(eol);
                    parsed_cache = None;
                }
                ConfigOperation::Remove { .. } => {
                    let Some(ex) = existing else {
                        continue;
                    };
                    details.push(format!("{path_label}: removed ({ex})"));

                    let had_trailing_nl = current.ends_with('\n');
                    let mut lines: Vec<String> = current
                        .split("\r\n")
                        .flat_map(|s| s.split('\n'))
                        .map(|s| s.to_string())
                        .collect();
                    if had_trailing_nl && lines.last().is_some_and(|l| l.is_empty()) {
                        lines.pop();
                    }

                    let mut stack: Vec<(usize, String)> = Vec::new();
                    let mut remove_range: Option<(usize, usize)> = None;
                    for (idx, line) in lines.iter().enumerate() {
                        let Some((indent, key, _, _, _)) = key_indent(line) else {
                            continue;
                        };
                        while let Some(&(top_indent, _)) = stack.last() {
                            if indent <= top_indent {
                                stack.pop();
                            } else {
                                break;
                            }
                        }
                        stack.push((indent, key.to_string()));
                        if stack.len() == str_path.len()
                            && stack
                                .iter()
                                .zip(str_path.iter())
                                .all(|((_, k), target)| k == target)
                        {
                            let mut end = idx + 1;
                            while end < lines.len() {
                                let t = lines[end].trim();
                                if t.is_empty() || t.starts_with('#') {
                                    break;
                                }
                                let ind =
                                    lines[end].len() - lines[end].trim_start_matches(' ').len();
                                if ind <= indent {
                                    break;
                                }
                                end += 1;
                            }
                            remove_range = Some((idx, end));
                            break;
                        }
                    }

                    if let Some((mut start, end)) = remove_range {
                        // Match eemeli/yaml commentBefore attachment: remove contiguous comment lines
                        // immediately preceding the removed key at the same indentation.
                        let target_indent =
                            lines[start].len() - lines[start].trim_start_matches(' ').len();
                        while start > 0 {
                            let prev = &lines[start - 1];
                            let prev_trimmed = prev.trim_start_matches(' ');
                            let prev_indent = prev.len() - prev_trimmed.len();
                            if prev_trimmed.starts_with('#') && prev_indent == target_indent {
                                start -= 1;
                            } else {
                                break;
                            }
                        }
                        lines.drain(start..end);
                        changed = true;
                    }
                    if had_trailing_nl {
                        lines.push(String::new());
                    }
                    current = lines.join(eol);
                    if remove_range.is_some() {
                        parsed_cache = None;
                    }
                }
                ConfigOperation::ReplaceLiteral { .. } => unreachable!(),
            }
        }

        self.validate(&current)?;
        Ok(PatchResult {
            changed,
            output: current,
            details,
        })
    }
}
