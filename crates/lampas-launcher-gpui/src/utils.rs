use std::path::Path;

use lampas_launcher_core::types::DirectoryStatus;

const APPROVED_STORE_URL: &str = "ms-windows-store://pdp/?ProductId=9P9WWSV7L7RS";

#[cfg_attr(not(windows), allow(dead_code))]
pub fn to_nul_safe_wide(s: &str) -> Vec<u16> {
    let sanitized = s.replace('\0', " ");
    sanitized.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn is_allowed_external_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2048
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    if trimmed == APPROVED_STORE_URL {
        return true;
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return false;
    };
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    let path_and_rest = &rest[auth_end..];
    if authority.is_empty() || authority.contains('@') || authority.contains(':') {
        return false;
    }
    let host = authority.to_ascii_lowercase();
    if !host
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        || host.contains("..")
    {
        return false;
    }
    if host == "lampas.town"
        || (host.ends_with(".lampas.town") && host.len() > ".lampas.town".len())
    {
        return true;
    }
    if host == "github.com" {
        let prefix = "/justbecauseph/lampas-launcher";
        if let Some(after) = path_and_rest.strip_prefix(prefix) {
            return after.is_empty()
                || after.starts_with('/')
                || after.starts_with('?')
                || after.starts_with('#');
        }
    }
    false
}

pub fn is_safe_open_target(path: &Path, is_log_file: bool) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return false;
        }
    }
    if is_log_file {
        if !meta.is_file() {
            return false;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        matches!(ext.as_deref(), Some("log" | "txt" | "gz"))
    } else {
        meta.is_dir()
    }
}

pub fn sanitize_ui_error(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(256));
    let single_line = raw
        .split("stack backtrace:")
        .next()
        .unwrap_or(raw)
        .replace(['\r', '\n', '\t', '\0'], " ");

    let mut tokens = single_line.split_whitespace().peekable();
    while let Some(tok) = tokens.next() {
        if !out.is_empty() {
            out.push(' ');
        }
        let lower = tok.to_ascii_lowercase();
        if lower == "bearer" || lower == "--accesstoken" {
            out.push_str(tok);
            if tokens.next().is_some() {
                out.push_str(" [REDACTED]");
            }
            continue;
        }
        if let Some(eq_idx) = tok.find('=') {
            let key = tok[..eq_idx].to_ascii_lowercase();
            if matches!(
                key.as_str(),
                "access_token" | "refresh_token" | "client_secret" | "code" | "state" | "token"
            ) {
                out.push_str(&tok[..=eq_idx]);
                out.push_str("[REDACTED]");
                continue;
            }
        }
        if lower.starts_with("http://") || lower.starts_with("https://") {
            let scheme_end = tok.find("://").unwrap() + 3;
            let rest = &tok[scheme_end..];
            let without_query = rest.split(['?', '#']).next().unwrap_or(rest);
            let auth_end = without_query.find('/').unwrap_or(without_query.len());
            let authority = &without_query[..auth_end];
            let path = &without_query[auth_end..];
            out.push_str(&tok[..scheme_end]);
            if let Some(at_idx) = authority.rfind('@') {
                out.push_str("[REDACTED]@");
                out.push_str(&authority[at_idx + 1..]);
            } else {
                out.push_str(authority);
            }
            out.push_str(path);
            if rest.len() > without_query.len() {
                out.push_str("?[REDACTED]");
            }
            continue;
        }
        out.push_str(tok);
    }

    const MAX_LEN: usize = 240;
    if out.chars().count() > MAX_LEN {
        let truncated: String = out.chars().take(MAX_LEN - 1).collect();
        format!("{truncated}…")
    } else {
        out
    }
}

pub fn strip_error_prefixes(raw: &str) -> String {
    let mut s = raw.trim();
    loop {
        let lower = s.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("error:") {
            let consumed = s.len() - rest.len();
            s = s[consumed..].trim_start();
        } else {
            break;
        }
    }
    s.trim().to_string()
}

pub fn format_friendly_error(raw: &str) -> String {
    let fallback = "Something went wrong. Open Logs for details.";
    if raw.trim().is_empty() {
        return fallback.to_string();
    }
    let clean = strip_error_prefixes(raw);
    let lower = clean.to_ascii_lowercase();

    if lower.contains("unexpected internal error") {
        return fallback.to_string();
    }
    if lower.contains("minecraft is running") {
        return "Close Minecraft first, then try again.".to_string();
    }
    if lower.contains("is currently in progress")
        || (lower.contains("operation") && lower.contains("in progress"))
    {
        return "The launcher is busy with something else. Try again when it's done.".to_string();
    }
    if lower.contains("unresolved startup recovery failure") {
        return "The launcher needs a restart. Close it and open it again.".to_string();
    }
    if lower.contains("destination already exists") {
        return "You already have a mod file with this name.".to_string();
    }
    if lower.contains("missing from the mods folder") {
        return "That mod file is no longer in your mods folder.".to_string();
    }
    if lower.contains("already exists in the mods folder and is not a launcher-managed") {
        return "A file with this name is already in your mods folder.".to_string();
    }
    if lower.contains("only .jar and .zip mod files are allowed") || lower.contains("assertjar") {
        return "Only .jar and .zip mod files are supported.".to_string();
    }
    if lower.contains("ebusy") || lower.contains("resource locked") {
        return "A file is in use by another program. Close Minecraft and anything else using it, then try again.".to_string();
    }
    if lower.contains("eperm") || lower.contains("eacces") || lower.contains("permission denied") {
        return "The launcher isn't allowed to change these files. Check that the folder isn't read-only.".to_string();
    }
    if lower.contains("enoent") || lower.contains("no such file or directory") {
        return "A file or folder is missing.".to_string();
    }
    if lower.contains("enospc") || lower.contains("no space left on device") {
        return "Your disk is full. Free up some space and try again.".to_string();
    }
    if lower.contains("failed to fetch")
        || lower.contains("fetch failed")
        || lower.contains("econnrefused")
        || lower.contains("enotfound")
        || lower.contains("etimedout")
        || lower.contains("networkerror")
    {
        return "Can't connect. Check your internet connection and try again.".to_string();
    }
    if lower.contains("unauthorized")
        || lower.contains("invalid credentials")
        || lower.contains("token expired")
    {
        return "You've been signed out. Sign in again.".to_string();
    }

    let first_line = clean.lines().next().unwrap_or("").trim();
    if first_line.is_empty() {
        return fallback.to_string();
    }
    let sanitized = sanitize_ui_error(
        first_line
            .strip_prefix("IPC_ERROR:")
            .or_else(|| first_line.strip_prefix("Uncaught"))
            .unwrap_or(first_line)
            .trim(),
    );
    if sanitized.is_empty() {
        return fallback.to_string();
    }
    let mut chars = sanitized.chars();
    let first_ch = chars.next().unwrap().to_uppercase().to_string();
    let formatted = format!("{first_ch}{}", chars.as_str());
    if formatted.ends_with('.') {
        formatted
    } else {
        format!("{formatted}.")
    }
}

pub fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", (bytes as f64) / 1024.0)
    } else {
        format!("{:.2} MB", (bytes as f64) / (1024.0 * 1024.0))
    }
}

pub fn format_bytes_for_dialog(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{} KB", ((bytes as f64) / 1024.0).round() as u64)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{} MB", ((bytes as f64) / (1024.0 * 1024.0)).round() as u64)
    } else {
        format!("{:.1} GB", (bytes as f64) / (1024.0 * 1024.0 * 1024.0))
    }
}

pub fn format_storage_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;

    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        let kb = ((bytes as f64) / KB).round().max(1.0) as u64;
        format!("{kb} KB")
    } else if (bytes as f64) < GB {
        let mb = (bytes as f64) / MB;
        if mb < 10.0 {
            format!("{mb:.1} MB")
        } else {
            format!("{:.0} MB", mb.round())
        }
    } else if (bytes as f64) < TB {
        let gb = (bytes as f64) / GB;
        if gb < 100.0 {
            format!("{gb:.1} GB")
        } else {
            format!("{:.0} GB", gb.round())
        }
    } else {
        format!("{:.2} TB", (bytes as f64) / TB)
    }
}

pub fn format_storage_percent(bytes: u64, total_bytes: u64) -> String {
    if bytes == 0 || total_bytes == 0 {
        return "0%".to_string();
    }
    let pct = (bytes as f64 / total_bytes as f64) * 100.0;
    if pct < 1.0 {
        "<1%".to_string()
    } else {
        format!("{}%", pct.round().clamp(1.0, 100.0) as u32)
    }
}

pub fn is_store_app_storage_dir(status: &DirectoryStatus, dir: &str) -> bool {
    if status.default_is_app_storage && dir.eq_ignore_ascii_case(&status.default_game_dir) {
        return true;
    }
    let normalized = dir.replace('\\', "/").to_ascii_lowercase();
    normalized.contains("/appdata/local/packages/59450pupprogguild.lampaslauncher_")
        && normalized.ends_with("/localcache/.minecraft-lampas")
}

pub fn display_game_dir(status: &DirectoryStatus, current_dir: &str) -> String {
    if is_store_app_storage_dir(status, current_dir) {
        "Default location".to_string()
    } else {
        current_dir.to_string()
    }
}

pub fn parse_reduced_motion_override(raw: Option<&str>) -> Option<bool> {
    let val = raw?.trim();
    if val == "1" || val.eq_ignore_ascii_case("true") {
        Some(true)
    } else if val == "0" || val.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

pub fn prefers_reduced_motion() -> bool {
    if let Some(override_val) =
        parse_reduced_motion_override(std::env::var("LAMPAS_REDUCED_MOTION").ok().as_deref())
    {
        return override_val;
    }
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use windows::Win32::UI::WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
        };
        let mut enabled: i32 = 1;
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&mut enabled as *mut i32).cast::<c_void>()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        if ok.is_ok() && enabled == 0 {
            return true;
        }
    }
    false
}

pub fn clean_mod_display_name(filename: Option<&str>, fallback: &str) -> String {
    let Some(name) = filename else {
        return fallback.to_string();
    };
    let s = name.trim_end_matches(".disabled");
    let s = s
        .strip_suffix(".jar")
        .or_else(|| s.strip_suffix(".zip"))
        .unwrap_or(s);
    if s.is_empty() {
        fallback.to_string()
    } else {
        s.to_string()
    }
}

/// Converts a Unix timestamp in seconds into a compact UTC string (`YYYYMMDD-HHMMSS`)
/// suitable for default diagnostic archive filenames.
pub fn format_utc_filename_timestamp(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let secs_of_day = unix_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant's civil-from-days algorithm (UTC)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

pub fn format_iso_expiry(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 16
        && trimmed.as_bytes().get(4) == Some(&b'-')
        && trimmed.as_bytes().get(7) == Some(&b'-')
        && matches!(trimmed.as_bytes().get(10), Some(b'T' | b't' | b' '))
        && trimmed.as_bytes().get(13) == Some(&b':')
    {
        let date = &trimmed[..10];
        let time = &trimmed[11..16];
        if trimmed.ends_with('Z') || trimmed.ends_with('z') {
            return format!("{date} {time} UTC");
        }
        return format!("{date} {time}");
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status_with(default_dir: &str, is_store: bool) -> DirectoryStatus {
        DirectoryStatus {
            game_dir: default_dir.to_string(),
            is_configured: true,
            default_game_dir: default_dir.to_string(),
            default_is_app_storage: is_store,
            exists: true,
            has_installation: true,
        }
    }

    #[test]
    fn store_localcache_displays_default_location_even_unpackaged() {
        let store_path = r"C:\Users\player\AppData\Local\Packages\59450PUPProgGuild.LampasLauncher_bdagfy06snw12\LocalCache\.minecraft-lampas";
        let unpackaged_status =
            status_with(r"C:\Users\player\AppData\Roaming\.minecraft-lampas", false);
        assert!(is_store_app_storage_dir(&unpackaged_status, store_path));
        assert_eq!(
            display_game_dir(&unpackaged_status, store_path),
            "Default location"
        );

        let packaged_status = status_with(store_path, true);
        assert!(is_store_app_storage_dir(&packaged_status, store_path));
        assert_eq!(
            display_game_dir(&packaged_status, store_path),
            "Default location"
        );
    }

    #[test]
    fn long_custom_path_is_preserved_verbatim() {
        let long_path = r"D:\Games\Minecraft\Instances\Lampas-Skyfall-Very-Long-Directory-Name-For-Overflow-Testing\Subfolder-Alpha-Beta-Gamma-Delta-Epsilon-Zeta-Eta-Theta-Iota-Kappa\.minecraft-lampas";
        assert!(long_path.len() > 160);
        let status = status_with(r"C:\Users\player\AppData\Roaming\.minecraft-lampas", false);
        assert!(!is_store_app_storage_dir(&status, long_path));
        assert_eq!(display_game_dir(&status, long_path), long_path);
    }

    #[test]
    fn external_url_allowlist_enforces_strict_hosts_and_schemes() {
        assert!(is_allowed_external_url("https://wiki.lampas.town/"));
        assert!(is_allowed_external_url("https://dev.lampas.town/privacy"));
        assert!(is_allowed_external_url("https://lampas.town/docs"));
        assert!(is_allowed_external_url(
            "https://github.com/justbecauseph/lampas-launcher/releases/tag/v1.13.0"
        ));
        assert!(is_allowed_external_url(
            "ms-windows-store://pdp/?ProductId=9P9WWSV7L7RS"
        ));

        assert!(!is_allowed_external_url("http://wiki.lampas.town/"));
        assert!(!is_allowed_external_url(
            "file:///C:/Windows/System32/calc.exe"
        ));
        assert!(!is_allowed_external_url("javascript:alert(1)"));
        assert!(!is_allowed_external_url(
            "ms-windows-store://pdp/?ProductId=OTHER"
        ));
        assert!(!is_allowed_external_url("https://evil.com/lampas.town"));
        assert!(!is_allowed_external_url(
            "https://user:pass@wiki.lampas.town/"
        ));
        assert!(!is_allowed_external_url("https://github.com/other/repo"));
        assert!(!is_allowed_external_url("https://wiki.lampas.town/\ncalc"));
    }

    #[test]
    fn nul_safe_wide_replaces_interior_nuls() {
        let wide = to_nul_safe_wide("abc\0def");
        assert_eq!(wide.last().copied(), Some(0));
        let interior = &wide[..wide.len() - 1];
        assert!(!interior.contains(&0));
        assert_eq!(String::from_utf16_lossy(interior), "abc def");
    }

    #[test]
    fn sanitize_ui_error_redacts_secrets_and_truncates() {
        let raw = "Bearer tok123 --accessToken secret.jwt.val https://u:p@portal.lampas.town/cb?code=abc&state=xyz\nstack backtrace:\n0: foo";
        let clean = sanitize_ui_error(raw);
        assert!(!clean.contains("tok123"));
        assert!(!clean.contains("secret.jwt.val"));
        assert!(!clean.contains("u:p"));
        assert!(!clean.contains("abc"));
        assert!(!clean.contains("stack backtrace"));

        let long = "x".repeat(400);
        assert!(sanitize_ui_error(&long).chars().count() <= 240);
    }

    #[test]
    fn reduced_motion_override_parses_truthy_and_falsy_values() {
        assert_eq!(parse_reduced_motion_override(Some("1")), Some(true));
        assert_eq!(parse_reduced_motion_override(Some(" TRUE ")), Some(true));
        assert_eq!(parse_reduced_motion_override(Some("0")), Some(false));
        assert_eq!(parse_reduced_motion_override(Some("false")), Some(false));
        assert_eq!(parse_reduced_motion_override(Some("auto")), None);
        assert_eq!(parse_reduced_motion_override(None), None);
    }

    #[test]
    fn utc_filename_timestamp_and_iso_expiry_format_cleanly() {
        assert_eq!(format_utc_filename_timestamp(0), "19700101-000000");
        assert_eq!(
            format_utc_filename_timestamp(1_735_689_600),
            "20250101-000000"
        );
        assert_eq!(
            format_iso_expiry("2027-01-01T14:30:00.000Z"),
            "2027-01-01 14:30 UTC"
        );
        assert_eq!(format_iso_expiry("in 14 days"), "in 14 days");
    }

    #[test]
    fn storage_size_and_percent_format_across_scales() {
        assert_eq!(format_storage_size(0), "0 B");
        assert_eq!(format_storage_size(512), "512 B");
        assert_eq!(format_storage_size(1_536), "2 KB");
        assert_eq!(format_storage_size(4_800_000), "4.6 MB");
        assert_eq!(format_storage_size(641_728_512), "612 MB");
        assert_eq!(format_storage_size(9_234_179_686), "8.6 GB");
        assert_eq!(format_storage_size(142 * 1024 * 1024 * 1024), "142 GB");
        assert_eq!(format_storage_size(1_231_453_023_109), "1.12 TB");

        assert_eq!(format_storage_percent(0, 1000), "0%");
        assert_eq!(format_storage_percent(100, 0), "0%");
        assert_eq!(format_storage_percent(4, 1000), "<1%");
        assert_eq!(format_storage_percent(500, 1000), "50%");
        assert_eq!(format_storage_percent(1000, 1000), "100%");
    }
}
