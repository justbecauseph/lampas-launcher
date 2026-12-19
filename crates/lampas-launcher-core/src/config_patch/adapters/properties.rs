use anyhow::{Result, bail};
use regex::Regex;

use crate::config_patch::types::{ConfigOperation, ConfigPatchAdapter, PatchResult};

pub struct PropertiesConfigAdapter;

fn ends_with_continuation(line: &str) -> bool {
    let backslashes = line.chars().rev().take_while(|&c| c == '\\').count();
    backslashes % 2 == 1
}

fn group_logical_lines<'a>(lines: &[&'a str]) -> Vec<Vec<&'a str>> {
    let physical_count = if lines.last().is_some_and(|l| l.is_empty()) {
        lines.len() - 1
    } else {
        lines.len()
    };
    let mut groups = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let mut group = vec![lines[i]];
        let trimmed = lines[i].trim();
        if !trimmed.starts_with('#') && !trimmed.starts_with('!') && !trimmed.is_empty() {
            while i + 1 < physical_count && ends_with_continuation(lines[i]) {
                i += 1;
                group.push(lines[i]);
            }
        }
        groups.push(group);
        i += 1;
    }
    groups
}

fn append_delimiter(groups: &[Vec<&str>], kv_re: &Regex) -> &'static str {
    let mut delimiter = "=";
    for group in groups {
        let line = group[0];
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.starts_with('!') || trimmed.is_empty() {
            continue;
        }
        if let Some(caps) = kv_re.captures(line) {
            let sep = caps.get(3).map(|m| m.as_str()).unwrap_or("");
            if sep.contains('=') {
                delimiter = "=";
            } else if sep.ends_with(' ') || sep.ends_with('\t') {
                delimiter = ": ";
            } else {
                delimiter = ":";
            }
        }
    }
    delimiter
}

impl ConfigPatchAdapter for PropertiesConfigAdapter {
    fn can_create(&self) -> bool {
        true
    }

    fn validate(&self, source: &str) -> Result<()> {
        if source.contains('\0') {
            bail!("Invalid properties file: null bytes detected");
        }
        Ok(())
    }

    fn apply(&self, source: &str, operations: &[ConfigOperation]) -> Result<PatchResult> {
        self.validate(source)?;
        let mut current = source.to_string();
        let mut changed = false;
        let mut details = Vec::new();
        let eol = if source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let kv_re = Regex::new(r"^([ \t]*)([^=: \t]+)([ \t]*[=:][ \t]*)(.*)$")?;

        for op in operations {
            let path = match op {
                ConfigOperation::Set { path, .. } | ConfigOperation::Remove { path } => path,
                ConfigOperation::ReplaceLiteral { .. } => {
                    bail!("Properties adapter does not support 'replaceLiteral' operations");
                }
            };
            if path.len() != 1 {
                let joined: Vec<String> = path.iter().map(|p| p.as_str()).collect();
                bail!(
                    "Properties adapter requires 1-element path [key], got [{}]",
                    joined.join(", ")
                );
            }

            let key = path[0].as_str();
            validate_properties_key(&key)?;
            let lines: Vec<&str> = current.split("\r\n").flat_map(|s| s.split('\n')).collect();
            let mut key_found = false;

            match op {
                ConfigOperation::Set { value, .. } => {
                    let target_val = json_val_to_string(value);
                    if ends_with_continuation(&target_val)
                        || target_val.contains('\r')
                        || target_val.contains('\n')
                    {
                        bail!(
                            "Properties value for '{key}' contains a line break or ends in an odd number of backslashes"
                        );
                    }

                    let groups = group_logical_lines(&lines);
                    let mut new_lines: Vec<String> = Vec::with_capacity(lines.len() + 2);
                    for group in &groups {
                        let line = group[0];
                        let trimmed = line.trim();
                        if trimmed.starts_with('#')
                            || trimmed.starts_with('!')
                            || trimmed.is_empty()
                        {
                            new_lines.extend(group.iter().map(|s| (*s).to_string()));
                            continue;
                        }
                        if let Some(caps) = kv_re.captures(line)
                            && caps.get(2).map(|m| m.as_str()) == Some(key.as_str())
                        {
                            key_found = true;
                            let existing_val = caps.get(4).map(|m| m.as_str()).unwrap_or("");
                            if group.len() == 1 && existing_val.trim() == target_val {
                                new_lines.extend(group.iter().map(|s| (*s).to_string()));
                                continue;
                            }
                            changed = true;
                            details.push(format!("{key}: {} → {target_val}", existing_val.trim()));
                            let p1 = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                            let p3 = caps.get(3).map(|m| m.as_str()).unwrap_or("");
                            new_lines.push(format!("{p1}{key}{p3}{target_val}"));
                            continue;
                        }
                        new_lines.extend(group.iter().map(|s| (*s).to_string()));
                    }

                    if !key_found {
                        if let Some(last_group) = groups.last() {
                            let last_trimmed = last_group[0].trim();
                            if !last_trimmed.starts_with('#')
                                && !last_trimmed.starts_with('!')
                                && ends_with_continuation(last_group[last_group.len() - 1])
                            {
                                new_lines.push(String::new());
                            }
                        }
                        let delim = append_delimiter(&groups, &kv_re);
                        new_lines.push(format!("{key}{delim}{target_val}"));
                        changed = true;
                        details.push(format!("{key}: (unset) → {target_val}"));
                    }

                    current = new_lines.join(eol);
                }
                ConfigOperation::Remove { .. } => {
                    let groups = group_logical_lines(&lines);
                    let mut new_lines: Vec<String> = Vec::with_capacity(lines.len());
                    for group in &groups {
                        let line = group[0];
                        let trimmed = line.trim();
                        if trimmed.starts_with('#')
                            || trimmed.starts_with('!')
                            || trimmed.is_empty()
                        {
                            new_lines.extend(group.iter().map(|s| (*s).to_string()));
                            continue;
                        }
                        if let Some(caps) = kv_re.captures(line)
                            && caps.get(2).map(|m| m.as_str()) == Some(key.as_str())
                        {
                            changed = true;
                            let existing_val = caps.get(4).map(|m| m.as_str()).unwrap_or("");
                            details.push(format!("{key}: removed ({})", existing_val.trim()));
                            continue;
                        }
                        new_lines.extend(group.iter().map(|s| (*s).to_string()));
                    }
                    current = new_lines.join(eol);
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

fn validate_properties_key(key: &str) -> Result<()> {
    if key.is_empty()
        || key
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '=' || c == ':')
        || key.starts_with('#')
        || key.starts_with('!')
    {
        bail!(
            "Properties key '{}' must be non-empty with no control characters, whitespace, '=', ':' or leading '#'/'!'",
            key.escape_debug()
        );
    }
    Ok(())
}

fn json_val_to_string(val: &serde_json::Value) -> String {
    match val {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Null => "null".to_string(),
        other => other.to_string(),
    }
}
