use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

const MIN_NAMED_KEY_VERSION: u64 = 1344;

// Same strict contract as `policy_config::path_policy::is_options_keybind_patch`.
static KEY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^key_[A-Za-z0-9_.-]+$").expect("valid regex"));
static VALUE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^key\.(keyboard|mouse)\.[A-Za-z0-9_.-]+$").expect("valid regex"));
static VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^version:(\d+)$").expect("valid regex"));

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeybindUpdate {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeybindPlan {
    pub malformed_key: Option<String>,
    pub missing_version_for_append: Option<String>,
    pub changed: bool,
    pub output: String,
    pub details: Vec<String>,
}

#[derive(Debug, Clone)]
struct SourceLine {
    body: String,
    carriage_returns: String,
}

fn has_named_key_version(lines: &[SourceLine]) -> bool {
    lines.iter().any(|line| {
        VERSION_RE
            .captures(&line.body)
            .and_then(|caps| caps.get(1))
            .and_then(|m| m.as_str().parse::<u64>().ok())
            .is_some_and(|v| v >= MIN_NAMED_KEY_VERSION)
    })
}

fn split_lines(source: &str) -> Vec<SourceLine> {
    source
        .split('\n')
        .map(|part| {
            let trimmed_len = part.trim_end_matches('\r').len();
            SourceLine {
                body: part[..trimmed_len].to_string(),
                carriage_returns: part[trimmed_len..].to_string(),
            }
        })
        .collect()
}

fn append_key_line(lines: &mut Vec<SourceLine>, key: &str, value: &str, crlf: bool) {
    let body = format!("{key}:{value}");
    if let Some(last) = lines.last()
        && last.body.is_empty()
        && last.carriage_returns.is_empty()
    {
        let idx = lines.len() - 1;
        lines.insert(
            idx,
            SourceLine {
                body,
                carriage_returns: if crlf {
                    "\r".to_string()
                } else {
                    String::new()
                },
            },
        );
        return;
    }
    if crlf
        && let Some(last) = lines.last_mut()
        && last.carriage_returns.is_empty()
    {
        last.carriage_returns = "\r".to_string();
    }
    lines.push(SourceLine {
        body,
        carriage_returns: String::new(),
    });
}

pub fn plan_keybind_rewrite(source: &str, updates: &[KeybindUpdate]) -> KeybindPlan {
    for u in updates {
        let has_line_break = |s: &str| s.contains('\r') || s.contains('\n');
        if has_line_break(&u.key)
            || has_line_break(&u.value)
            || !KEY_RE.is_match(&u.key)
            || !VALUE_RE.is_match(&u.value)
        {
            return KeybindPlan {
                malformed_key: Some(u.key.clone()),
                missing_version_for_append: None,
                changed: false,
                output: source.to_string(),
                details: Vec::new(),
            };
        }
    }
    let mut order: Vec<String> = Vec::new();
    let mut last_values: HashMap<String, String> = HashMap::new();
    for u in updates {
        if !last_values.contains_key(&u.key) {
            order.push(u.key.clone());
        }
        last_values.insert(u.key.clone(), u.value.clone());
    }
    let deduped: Vec<KeybindUpdate> = order
        .into_iter()
        .map(|key| KeybindUpdate {
            value: last_values[&key].clone(),
            key,
        })
        .collect();

    let mut lines = split_lines(source);
    let crlf = source.contains("\r\n");
    let mut details = Vec::new();
    let mut changed = false;

    for update in &deduped {
        let escaped = regex::escape(&update.key);
        // Note: in Rust regex crate, `.` does NOT match `\n`, and by default
        // does match `\r`. Match `[^\r\n]*` for the value so a lone `\r` inside
        // the value fails the value pattern, matching JS RegExp `.` behavior.
        let pattern =
            Regex::new(&format!(r"^([ \t]*{escaped}[ \t]*:[ \t]*)([^\r\n]*)$")).expect("regex");
        let prefix = Regex::new(&format!(r"^[ \t]*{escaped}[ \t]*:")).expect("regex");

        if lines
            .iter()
            .any(|line| prefix.is_match(&line.body) && !pattern.is_match(&line.body))
        {
            return KeybindPlan {
                malformed_key: Some(update.key.clone()),
                missing_version_for_append: None,
                changed: false,
                output: source.to_string(),
                details: Vec::new(),
            };
        }

        let mut matches = 0usize;
        for line in &mut lines {
            if let Some(caps) = pattern.captures(&line.body) {
                matches += 1;
                let head = caps.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
                let current_val = caps.get(2).map(|m| m.as_str()).unwrap_or("").to_string();
                if current_val != update.value {
                    line.body = format!("{head}{}", update.value);
                    details.push(format!("{}: {current_val} → {}", update.key, update.value));
                    changed = true;
                }
            }
        }
        if matches > 0 {
            continue;
        }

        if !has_named_key_version(&lines) {
            return KeybindPlan {
                malformed_key: None,
                missing_version_for_append: Some(update.key.clone()),
                changed: false,
                output: source.to_string(),
                details: Vec::new(),
            };
        }

        append_key_line(&mut lines, &update.key, &update.value, crlf);
        details.push(format!("{}: (unset) → {}", update.key, update.value));
        changed = true;
    }

    let output = if changed {
        lines
            .iter()
            .map(|l| format!("{}{}", l.body, l.carriage_returns))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        source.to_string()
    };

    KeybindPlan {
        malformed_key: None,
        missing_version_for_append: None,
        changed,
        output,
        details,
    }
}
