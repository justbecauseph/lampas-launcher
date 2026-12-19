use std::sync::LazyLock;

use regex::{Captures, Regex};
use url::Url;

pub const MAX_RAW_LOG_BYTES: usize = 64 * 1024;
pub const DISCARDED_LOG_RECORD: &str = "[Oversized log record discarded]";

static SECRET_FIELD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:token|accesstoken|refreshtoken|minecraftaccesstoken|publishsecret|secret|password|codeverifier|code|authorization|auth|cookie|setcookie|key|apikey|clientsecret|signature|xamzcredential|xamzsignature|xamzsecuritytoken)$",
    )
    .expect("valid secret field regex")
});

static URL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)https?://[^\s<>"']+"#).expect("valid URL regex"));

static HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:set-cookie|cookie|authorization|x-api-key|x-auth-token)\s*:\s*[^\r\n]+")
        .expect("valid header regex")
});

static BEARER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\bBearer\s+[^\s,;"']+"#).expect("valid bearer regex"));

static JWT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"eyJ[a-zA-Z0-9_-]{20,}\.[a-zA-Z0-9_-]{20,}\.[a-zA-Z0-9_-]+")
        .expect("valid jwt regex")
});

static JSON_FIELD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#""([^"\\]+)"\s*:\s*"(?:\\.|[^"\\])*(?:"|$)"#).expect("valid json field regex")
});

static CLI_FLAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(--(?:access[-_]?token|refresh[-_]?token|minecraft[-_]?access[-_]?token|auth[-_]?token|api[-_]?key|x[-_]?api[-_]?key|client[-_]?secret|password|secret|token|code[-_]?verifier))(?:=|\s+)(?:"[^"]*"|'[^']*'|\S+)"#,
    )
    .expect("valid cli flag regex")
});

static KV_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(access_token|refresh_token|client[-_]?secret|code_verifier|code|authorization|auth|api[-_]?key|x[-_]?api[-_]?key|password|secret|token)(\s*[=:]\s*)([^&\s]+)",
    )
    .expect("valid kv regex")
});

pub fn is_secret_field(key: &str) -> bool {
    let normalized: String = key.chars().filter(|&c| c != '-' && c != '_').collect();
    SECRET_FIELD_RE.is_match(&normalized)
}

pub fn sanitize_log_text(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    if text.len() > MAX_RAW_LOG_BYTES {
        return DISCARDED_LOG_RECORD.to_string();
    }

    let step1 = URL_RE.replace_all(text, |caps: &Captures| {
        let raw = &caps[0];
        match Url::parse(raw) {
            Ok(mut parsed) => {
                let _ = parsed.set_username("");
                let _ = parsed.set_password(None);
                if parsed.query().is_some() {
                    parsed.set_query(Some("redacted"));
                }
                parsed.set_fragment(None);
                parsed.to_string()
            }
            Err(_) => "[Invalid URL]".to_string(),
        }
    });

    let step2 = HEADER_RE.replace_all(&step1, |caps: &Captures| {
        let raw = &caps[0];
        let header_name = raw.split(':').next().unwrap_or(raw);
        format!("{header_name}: [REDACTED]")
    });

    let step3 = BEARER_RE.replace_all(&step2, "Bearer [REDACTED]");
    let step4 = JWT_RE.replace_all(&step3, "[JWT_REDACTED]");

    let step5 = JSON_FIELD_RE.replace_all(&step4, |caps: &Captures| {
        let key = &caps[1];
        if is_secret_field(key) {
            format!("\"{key}\": \"[REDACTED]\"")
        } else {
            caps[0].to_string()
        }
    });

    let step6 = CLI_FLAG_RE.replace_all(&step5, "$1 [REDACTED]");
    let step7 = KV_RE.replace_all(&step6, |caps: &Captures| {
        let key = &caps[1];
        let sep = &caps[2];
        let ambiguous_key = matches!(
            key.to_ascii_lowercase().as_str(),
            "code" | "auth" | "authorization"
        );
        if sep.contains(':') && ambiguous_key {
            // `code: 404` is prose; headers are handled by HEADER_RE.
            return caps[0].to_string();
        }
        let sep = if sep.contains('=') { "=" } else { sep };
        format!("{key}{sep}[REDACTED]")
    });
    step7.into_owned()
}
