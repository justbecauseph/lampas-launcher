use lampas_launcher_core::types::DirectoryStatus;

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

pub fn is_auth_error(raw: &str) -> bool {
    let clean = strip_error_prefixes(raw).to_ascii_lowercase();
    clean.contains("unauthorized")
        || clean.contains("invalid credentials")
        || clean.contains("token expired")
        || clean.contains("sign in")
        || clean.contains("signed out")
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
    let sanitized = first_line
        .strip_prefix("IPC_ERROR:")
        .or_else(|| first_line.strip_prefix("Uncaught"))
        .unwrap_or(first_line)
        .trim();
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

pub fn display_game_dir(status: &DirectoryStatus, current_dir: &str) -> String {
    if status.default_is_app_storage && current_dir == status.default_game_dir {
        "Default location".to_string()
    } else {
        current_dir.to_string()
    }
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
