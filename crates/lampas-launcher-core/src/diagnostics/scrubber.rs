use std::collections::HashSet;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::policy_config::privacy::sanitize_log_text;

/// Maximum raw line length kept before running regex redactors.
/// Must remain well below `policy_config::privacy::MAX_RAW_LOG_BYTES` (64 KiB)
/// so `sanitize_log_text` never discards lines as oversized records.
pub const MAX_DIAGNOSTIC_LINE_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticFileKind {
    LauncherLog,
    LatestLog,
    HsErrLog,
    CrashReport,
}

#[derive(Debug, Clone, Default)]
pub struct ScrubContext {
    /// Precompiled case-insensitive regexes for home directory paths (`USERPROFILE`, `HOME`), sorted longest-first.
    home_regexes: Vec<Regex>,
    /// Precompiled case-insensitive word-boundary regexes for OS usernames (`USERNAME`, `USER`).
    user_regexes: Vec<Regex>,
}

impl ScrubContext {
    pub fn from_env() -> Self {
        let mut homes = Vec::new();
        for key in ["USERPROFILE", "HOME"] {
            if let Ok(val) = std::env::var(key) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    homes.push(trimmed.to_string());
                }
            }
        }
        let mut users = Vec::new();
        for key in ["USERNAME", "USER"] {
            if let Ok(val) = std::env::var(key) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    users.push(trimmed.to_string());
                }
            }
        }
        Self::new(homes, users)
    }

    pub fn new(home_dirs: Vec<String>, usernames: Vec<String>) -> Self {
        let mut normalized_homes: Vec<String> = Vec::new();
        let mut seen_homes: HashSet<String> = HashSet::new();
        for raw in home_dirs {
            let trimmed = raw.trim().trim_end_matches(['\\', '/']).to_string();
            if trimmed.len() < 3 {
                continue;
            }
            for variant in [
                trimmed.clone(),
                trimmed.replace('\\', "/"),
                trimmed.replace('/', "\\"),
                trimmed.replace('\\', "\\\\"),
            ] {
                let key = variant.to_ascii_lowercase();
                if seen_homes.insert(key) {
                    normalized_homes.push(variant);
                }
            }
        }
        normalized_homes.sort_by_key(|a| std::cmp::Reverse(a.len()));

        let mut dedup_users: Vec<String> = Vec::new();
        let mut seen_users: HashSet<String> = HashSet::new();
        for raw in usernames {
            let trimmed = raw.trim().to_string();
            if trimmed.len() < 3 {
                continue;
            }
            let key = trimmed.to_ascii_lowercase();
            if seen_users.insert(key) {
                dedup_users.push(trimmed);
            }
        }
        dedup_users.sort_by_key(|a| std::cmp::Reverse(a.len()));

        let home_regexes = normalized_homes
            .iter()
            .filter_map(|needle| Regex::new(&format!("(?i){}", regex::escape(needle))).ok())
            .collect();
        let user_regexes = dedup_users
            .iter()
            .filter_map(|word| Regex::new(&format!(r"(?i)\b{}\b", regex::escape(word))).ok())
            .collect();

        Self {
            home_regexes,
            user_regexes,
        }
    }
}

static DISCORD_TOKEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(?:[MNO][A-Za-z0-9_-]{23,35}\.[A-Za-z0-9_-]{6}\.[A-Za-z0-9_-]{27,45}|mfa\.[A-Za-z0-9_-]{80,90})\b",
    )
    .expect("valid discord token regex")
});

static XBL_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)XBL3\.0\s+x=[^\s"',}\]]+"#).expect("valid xbl token regex"));

static LEGACY_MC_SESSION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\btoken:[A-Za-z0-9._-]{16,}:[0-9a-fA-F-]{32,36}\b")
        .expect("valid legacy mc session regex")
});

static MS_OAUTH_TOKEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(?:M\.C\d+_[A-Z0-9]+\.[A-Za-z0-9.!#$%&*+/=?^_`{|}~-]{20,}|Ew[A-Za-z0-9+/=_-]{60,})\b",
    )
    .expect("valid ms oauth token regex")
});

static ACCESS_TOKEN_ARRAY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(["']--access[-_]?token["']\s*,\s*)(?:"[^"]*"|'[^']*')"#)
        .expect("valid access token array regex")
});

static EXTRA_TOKEN_KV_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b(xbl[-_]?token|xsts[-_]?token|mc[-_]?token|minecraft[-_]?token|minecraft[-_]?access[-_]?token|session[-_]?token|session[-_]?id|access[-_]?token|refresh[-_]?token|id[-_]?token|client[-_]?secret|api[-_]?key|password|passwd|code[-_]?verifier)["']?\s*[:=]\s*(?:"[^"]*"|'[^']*'|[^\s"',;}\]]+)"#,
    )
    .expect("valid extra token kv regex")
});

static WIN_USER_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)([A-Za-z]:(?:\\+|/+)Users(?:\\+|/+))([^\\/\s"'<>|:,;\]\)]+)"#)
        .expect("valid windows user path regex")
});

static UNIX_USER_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(^|[^A-Za-z0-9._-])(/(?:home|Users)/)([^/\s"'<>|:,;\]\)]+)"#)
        .expect("valid unix user path regex")
});

static USER_PROP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(user\.name|username)\s*[:=]\s*([^\r\n,;]+)").expect("valid user prop regex")
});

static USER_HOME_PROP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(user\.home|userprofile)\s*[:=]\s*([^\r\n,;]+)")
        .expect("valid user home prop regex")
});

static BRACKETED_IPV6_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[([0-9a-fA-F:.]{2,45})(?:%[A-Za-z0-9._-]+)?\]")
        .expect("valid bracketed ipv6 regex")
});

static IPV6_CANDIDATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:[0-9a-fA-F]{0,4}:){2,7}[0-9a-fA-F]{0,4}(?:\.\d{1,3}\.\d{1,3}\.\d{1,3})?(?:%[A-Za-z0-9._-]+)?")
        .expect("valid ipv6 candidate regex")
});

static IPV4_CANDIDATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b\d{1,3}(?:\.\d{1,3}){3,}\b").expect("valid ipv4 candidate regex")
});

static ENV_KV_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*=").expect("valid env kv line regex"));

/// True when a line starts with a Minecraft log timestamp `[HH:MM:SS]`.
fn is_mc_log_timestamp_line(line: &str) -> bool {
    let b = line.as_bytes();
    b.len() >= 10
        && b[0] == b'['
        && b[3] == b':'
        && b[6] == b':'
        && b[9] == b']'
        && [1, 2, 4, 5, 7, 8].iter().all(|&i| b[i].is_ascii_digit())
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn scrub_ipv6_addresses(input: &str) -> String {
    let step1 = BRACKETED_IPV6_RE.replace_all(input, |caps: &Captures| {
        let addr_part = &caps[1];
        if addr_part.matches(':').count() >= 2 && addr_part.parse::<Ipv6Addr>().is_ok() {
            "[[IP_REDACTED]]".to_string()
        } else {
            caps[0].to_string()
        }
    });

    let bytes = step1.as_bytes();
    let mut out = String::with_capacity(step1.len());
    let mut last_end = 0;

    for m in IPV6_CANDIDATE_RE.find_iter(&step1) {
        let start = m.start();
        let end = m.end();

        let prev_is_word =
            start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
        let next_is_word =
            end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
        if prev_is_word || next_is_word {
            continue;
        }

        let raw = m.as_str();
        let addr_only = raw.split('%').next().unwrap_or(raw);
        let colon_count = addr_only.bytes().filter(|&b| b == b':').count();
        if addr_only == "::" {
            continue;
        }
        // Avoid false positives on hex-only scope pairs like `dead::beef` when unbracketed.
        let looks_like_ipv6 = colon_count >= 3 || addr_only.bytes().any(|b| b.is_ascii_digit());
        if looks_like_ipv6 && addr_only.parse::<Ipv6Addr>().is_ok() {
            out.push_str(&step1[last_end..start]);
            out.push_str("[IP_REDACTED]");
            last_end = end;
        }
    }

    if last_end == 0 {
        step1.into_owned()
    } else {
        out.push_str(&step1[last_end..]);
        out
    }
}

fn scrub_ipv4_addresses(input: &str) -> String {
    IPV4_CANDIDATE_RE
        .replace_all(input, |caps: &Captures| {
            let candidate = &caps[0];
            if candidate.matches('.').count() == 3 && candidate.parse::<Ipv4Addr>().is_ok() {
                "[IP_REDACTED]".to_string()
            } else {
                candidate.to_string()
            }
        })
        .into_owned()
}

/// Scrubs a single log line safely without ever tripping the 64 KiB whole-record
/// discard threshold of `sanitize_log_text`.
pub fn scrub_diagnostic_line(line: &str, ctx: &ScrubContext) -> String {
    let trimmed_cr = line.strip_suffix('\r').unwrap_or(line);
    if trimmed_cr.is_empty() {
        return String::new();
    }

    let bounded = if trimmed_cr.len() > MAX_DIAGNOSTIC_LINE_BYTES {
        let cut = truncate_utf8_bytes(trimmed_cr, MAX_DIAGNOSTIC_LINE_BYTES);
        format!("{cut}...[truncated]")
    } else {
        trimmed_cr.to_string()
    };

    // 1. Existing core log scrubber (URLs, HTTP headers, Bearer, JWT, JSON secret fields, CLI flags, KV secrets).
    let mut s = sanitize_log_text(&bounded);

    // 2. Non-JWT tokens (Discord, XBL3.0, legacy MC session, MS OAuth, array-formatted --accessToken, extra KV fields).
    s = ACCESS_TOKEN_ARRAY_RE
        .replace_all(&s, r#"$1"[REDACTED]""#)
        .into_owned();
    s = DISCORD_TOKEN_RE
        .replace_all(&s, "[TOKEN_REDACTED]")
        .into_owned();
    s = XBL_TOKEN_RE
        .replace_all(&s, "XBL3.0 [TOKEN_REDACTED]")
        .into_owned();
    s = LEGACY_MC_SESSION_RE
        .replace_all(&s, "token:[TOKEN_REDACTED]")
        .into_owned();
    s = MS_OAUTH_TOKEN_RE
        .replace_all(&s, "[TOKEN_REDACTED]")
        .into_owned();
    s = EXTRA_TOKEN_KV_RE
        .replace_all(&s, "$1=[TOKEN_REDACTED]")
        .into_owned();

    // 3. OS home directories and usernames.
    for home_re in &ctx.home_regexes {
        s = home_re.replace_all(&s, "[HOME_DIR]").into_owned();
    }
    s = WIN_USER_PATH_RE.replace_all(&s, "${1}[USER]").into_owned();
    s = UNIX_USER_PATH_RE
        .replace_all(&s, "${1}${2}[USER]")
        .into_owned();
    s = USER_PROP_RE.replace_all(&s, "$1=[USER]").into_owned();
    s = USER_HOME_PROP_RE
        .replace_all(&s, "$1=[HOME_DIR]")
        .into_owned();
    for user_re in &ctx.user_regexes {
        s = user_re.replace_all(&s, "[USER]").into_owned();
    }

    // 4. Raw IPv6 (before IPv4 so IPv4-mapped IPv6 is redacted cleanly) and IPv4 addresses.
    s = scrub_ipv6_addresses(&s);
    s = scrub_ipv4_addresses(&s);

    s
}

/// Scrubs a full diagnostic text file line-by-line according to its file kind.
/// - Never calls `sanitize_log_text` on the whole file (safe for files > 64 KiB).
/// - For `LatestLog`: strips `[CHAT]` lines (and immediate multiline continuations).
/// - For `HsErrLog`: strips the entire `Environment Variables:` section.
pub fn scrub_diagnostic_text(text: &str, kind: DiagnosticFileKind, ctx: &ScrubContext) -> String {
    let mut out = String::with_capacity(text.len().min(512 * 1024));
    let mut in_env_section = false;
    let mut env_saw_blank = false;
    let mut in_chat_continuation = false;

    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

        if kind == DiagnosticFileKind::LatestLog {
            if line.contains("[CHAT]") {
                in_chat_continuation = true;
                continue;
            }
            if in_chat_continuation {
                // Standard Minecraft log entries start with `[HH:MM:SS]`.
                // Drop immediate multiline continuations of a `[CHAT]` line.
                if !is_mc_log_timestamp_line(line) {
                    continue;
                }
                in_chat_continuation = false;
            }
        }

        if kind == DiagnosticFileKind::HsErrLog {
            if in_env_section {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    env_saw_blank = true;
                    continue;
                }
                if trimmed.starts_with("---------------") {
                    in_env_section = false;
                    env_saw_blank = false;
                    out.push('\n');
                } else if env_saw_blank {
                    if ENV_KV_LINE_RE.is_match(trimmed) {
                        continue;
                    }
                    in_env_section = false;
                    env_saw_blank = false;
                    out.push('\n');
                } else {
                    continue;
                }
            }

            if line.trim().eq_ignore_ascii_case("Environment Variables:") {
                out.push_str("Environment Variables:\n[Environment variables redacted]\n");
                in_env_section = true;
                env_saw_blank = false;
                continue;
            }
        }

        let scrubbed = scrub_diagnostic_line(line, ctx);
        out.push_str(&scrubbed);
        out.push('\n');
    }

    out
}
