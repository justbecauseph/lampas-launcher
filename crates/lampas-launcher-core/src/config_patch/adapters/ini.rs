use anyhow::{Result, bail};
use regex::Regex;

use crate::config_patch::types::{ConfigOperation, ConfigPatchAdapter, PatchResult};

pub struct IniConfigAdapter;

impl ConfigPatchAdapter for IniConfigAdapter {
    fn can_create(&self) -> bool {
        true
    }

    fn validate(&self, source: &str) -> Result<()> {
        if source.contains('\0') {
            bail!("Invalid INI file: null bytes detected");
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

        let sec_re = Regex::new(r"^\s*\[([^\]]+)\]\s*(?:[;#].*)?$")?;
        let kv_re = Regex::new(r"^([ \t]*)([^=:\s]+)([ \t]*[=:][ \t]*)(.*)$")?;

        for op in operations {
            let path = match op {
                ConfigOperation::Set { path, .. } | ConfigOperation::Remove { path } => path,
                ConfigOperation::ReplaceLiteral { .. } => {
                    bail!("INI adapter does not support 'replaceLiteral' operations");
                }
            };
            if path.len() != 1 && path.len() != 2 {
                let joined: Vec<String> = path.iter().map(|p| p.as_str()).collect();
                bail!(
                    "INI adapter requires path [section, key] or [key], got [{}]",
                    joined.join(", ")
                );
            }

            let section = if path.len() == 2 {
                path[0].as_str()
            } else {
                String::new()
            };
            let key = if path.len() == 2 {
                path[1].as_str()
            } else {
                path[0].as_str()
            };
            validate_ini_names(&section, &key)?;
            let lines: Vec<&str> = current.split("\r\n").flat_map(|s| s.split('\n')).collect();

            let mut in_section = section.is_empty();
            let mut section_found = section.is_empty();
            let mut key_found = false;
            let mut insert_index: isize = -1;

            match op {
                ConfigOperation::Set { value, .. } => {
                    let target_val = json_val_to_string(value);
                    if target_val.contains('\r') || target_val.contains('\n') {
                        bail!("INI value for '{key}' must not contain line breaks");
                    }
                    let mut new_lines: Vec<String> = Vec::with_capacity(lines.len() + 2);

                    for line in &lines {
                        if let Some(sec_caps) = sec_re.captures(line) {
                            if in_section && !key_found {
                                insert_index = new_lines.len() as isize;
                            }
                            let sec_name = sec_caps.get(1).map(|m| m.as_str()).unwrap_or("");
                            in_section =
                                !section.is_empty() && sec_name.eq_ignore_ascii_case(&section);
                            if in_section {
                                section_found = true;
                            }
                        }

                        if in_section
                            && !key_found
                            && let Some(kv_caps) = kv_re.captures(line)
                        {
                            let k = kv_caps.get(2).map(|m| m.as_str()).unwrap_or("");
                            if k.eq_ignore_ascii_case(&key) {
                                key_found = true;
                                let existing_val = kv_caps.get(4).map(|m| m.as_str()).unwrap_or("");
                                if existing_val.trim() == target_val {
                                    new_lines.push((*line).to_string());
                                    continue;
                                }
                                changed = true;
                                details.push(format!(
                                    "{}{}: {} → {}",
                                    if section.is_empty() {
                                        String::new()
                                    } else {
                                        format!("{section}.")
                                    },
                                    key,
                                    existing_val.trim(),
                                    target_val
                                ));
                                let p1 = kv_caps.get(1).map(|m| m.as_str()).unwrap_or("");
                                let p3 = kv_caps.get(3).map(|m| m.as_str()).unwrap_or("");
                                new_lines.push(format!("{p1}{k}{p3}{target_val}"));
                                continue;
                            }
                        }

                        new_lines.push((*line).to_string());
                    }

                    if section_found && !key_found {
                        let new_entry = format!("{key}={target_val}");
                        if insert_index != -1 {
                            new_lines.insert(insert_index as usize, new_entry);
                        } else {
                            new_lines.push(new_entry);
                        }
                        changed = true;
                        details.push(format!(
                            "{}{}: (unset) → {}",
                            if section.is_empty() {
                                String::new()
                            } else {
                                format!("{section}.")
                            },
                            key,
                            target_val
                        ));
                    } else if !section_found {
                        if let Some(last) = new_lines.last()
                            && !last.trim().is_empty()
                        {
                            new_lines.push(String::new());
                        }
                        new_lines.push(format!("[{section}]"));
                        new_lines.push(format!("{key}={target_val}"));
                        changed = true;
                        details.push(format!(
                            "{}{}: (unset) → {}",
                            if section.is_empty() {
                                String::new()
                            } else {
                                format!("{section}.")
                            },
                            key,
                            target_val
                        ));
                    }

                    current = new_lines.join(eol);
                }
                ConfigOperation::Remove { .. } => {
                    let mut new_lines: Vec<String> = Vec::with_capacity(lines.len());
                    for line in &lines {
                        if let Some(sec_caps) = sec_re.captures(line) {
                            let sec_name = sec_caps.get(1).map(|m| m.as_str()).unwrap_or("");
                            in_section =
                                !section.is_empty() && sec_name.eq_ignore_ascii_case(&section);
                        }

                        if in_section
                            && !key_found
                            && let Some(kv_caps) = kv_re.captures(line)
                        {
                            let k = kv_caps.get(2).map(|m| m.as_str()).unwrap_or("");
                            if k.eq_ignore_ascii_case(&key) {
                                key_found = true;
                                changed = true;
                                let existing_val = kv_caps.get(4).map(|m| m.as_str()).unwrap_or("");
                                details.push(format!(
                                    "{}{}: removed ({})",
                                    if section.is_empty() {
                                        String::new()
                                    } else {
                                        format!("{section}.")
                                    },
                                    key,
                                    existing_val.trim()
                                ));
                                continue;
                            }
                        }

                        new_lines.push((*line).to_string());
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

fn validate_ini_names(section: &str, key: &str) -> Result<()> {
    if section.contains(['\r', '\n']) || key.contains(['\r', '\n']) {
        bail!("INI section and key must not contain line breaks");
    }
    if section.contains(['[', ']']) {
        bail!("INI section '{section}' must not contain '[' or ']'");
    }
    if key.is_empty() || key.contains(['=', ':']) || key.chars().any(char::is_whitespace) {
        bail!("INI key '{key}' must be non-empty and contain no '=', ':' or whitespace");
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
