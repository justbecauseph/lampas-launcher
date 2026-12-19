use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use thiserror::Error;

pub const PROTECTED_PLAYER_DATA_ITEMS: &[&str] = &[
    "options.txt",
    "servers.dat",
    "usercache.json",
    "hotbar.nbt",
    "realms_persistence.json",
];

pub const PROTECTED_PLAYER_DATA_DIRS: &[&str] =
    &["saves/", "screenshots/", "logs/", "crash-reports/"];

pub const PROTECTED_PLAYER_DATA: &[&str] = &[
    "saves/",
    "screenshots/",
    "logs/",
    "crash-reports/",
    "options.txt",
    "servers.dat",
    "usercache.json",
    "hotbar.nbt",
    "realms_persistence.json",
];

static DOS_DEVICE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\..*)?$").unwrap());
static OPTIONS_KEYBIND_KEY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^key_[A-Za-z0-9_.-]+$").unwrap());
static OPTIONS_KEYBIND_VALUE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^key\.(keyboard|mouse)\.[A-Za-z0-9_.-]+$").unwrap());

#[derive(Debug, Error)]
#[error("{0}")]
pub struct PathContainmentError(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathOwnershipCategory {
    ReservedInternal,
    ProtectedPlayerData,
    ManagedPackFiles,
    Unprotected,
}

#[derive(Debug, Clone, Default)]
pub struct PhysicalAncestryOptions {
    pub disallow_symlinks: bool,
    pub enforce_ownership: bool,
    pub expected_category: Option<PathOwnershipCategory>,
}

pub fn validate_digest_string(hash: &str, is_sha256: bool) -> Result<String, PathContainmentError> {
    let trimmed = hash.trim().to_ascii_lowercase();
    let expected_len = if is_sha256 { 64 } else { 40 };
    let algo = if is_sha256 { "SHA256" } else { "SHA1" };
    if trimmed.len() != expected_len
        || !trimmed
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(PathContainmentError(format!(
            "Invalid {algo} digest format: '{hash}' (expected {expected_len} hex characters)"
        )));
    }
    Ok(trimmed)
}

pub fn is_valid_digest_string(hash: &str, is_sha256: bool) -> bool {
    validate_digest_string(hash, is_sha256).is_ok()
}

pub fn canonicalize_relative_path(rel_path: &str) -> Result<String, PathContainmentError> {
    if rel_path.is_empty() {
        return Err(PathContainmentError(
            "Relative path must be a non-empty string.".to_string(),
        ));
    }

    if rel_path.bytes().any(|b| b <= 0x1f) {
        return Err(PathContainmentError(
            "Relative path contains prohibited control characters.".to_string(),
        ));
    }

    let trimmed = rel_path.trim();
    let starts_drive = trimmed.as_bytes().get(1) == Some(&b':')
        && trimmed
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic());
    if trimmed.starts_with("//")
        || trimmed.starts_with("\\\\")
        || trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || starts_drive
    {
        return Err(PathContainmentError(format!(
            "Absolute or drive-rooted paths are not permitted: '{rel_path}'"
        )));
    }

    let normalized = rel_path.replace('\\', "/");
    let segments: Vec<&str> = normalized.split('/').collect();
    let mut clean_segments: Vec<&str> = Vec::with_capacity(segments.len());

    for (i, raw_seg) in segments.iter().enumerate() {
        if raw_seg.is_empty() {
            if i == 0 && segments.len() > 1 {
                return Err(PathContainmentError(format!(
                    "Path must not start with a slash: '{rel_path}'"
                )));
            }
            if i == segments.len() - 1 {
                continue;
            }
            return Err(PathContainmentError(format!(
                "Path contains consecutive slashes: '{rel_path}'"
            )));
        }

        if *raw_seg == "." || *raw_seg == ".." {
            return Err(PathContainmentError(format!(
                "Path traversal segment '{raw_seg}' is prohibited: '{rel_path}'"
            )));
        }

        if *raw_seg == "__proto__" || *raw_seg == "constructor" || *raw_seg == "prototype" {
            return Err(PathContainmentError(format!(
                "Prototype-sensitive segment '{raw_seg}' is prohibited: '{rel_path}'"
            )));
        }

        if raw_seg.contains(':') {
            return Err(PathContainmentError(format!(
                "Windows Alternate Data Stream notation is prohibited: '{raw_seg}'"
            )));
        }

        if raw_seg.ends_with('.') || raw_seg.ends_with(' ') {
            return Err(PathContainmentError(format!(
                "Path segment with trailing space or dot is prohibited: '{raw_seg}'"
            )));
        }

        if DOS_DEVICE_RE.is_match(raw_seg) {
            return Err(PathContainmentError(format!(
                "Reserved device name is prohibited: '{raw_seg}'"
            )));
        }

        clean_segments.push(raw_seg);
    }

    if clean_segments.is_empty() {
        return Err(PathContainmentError(
            "Path resolved to empty target.".to_string(),
        ));
    }

    Ok(clean_segments.join("/"))
}

pub fn is_safe_relative_path(rel_path: &str) -> bool {
    canonicalize_relative_path(rel_path).is_ok()
}

pub fn normalize_path_key(rel_path: &str) -> Result<String, PathContainmentError> {
    let canonical = canonicalize_relative_path(rel_path)?;
    if cfg!(windows) {
        Ok(canonical.to_lowercase())
    } else {
        Ok(canonical)
    }
}

fn posix_normalize(input: &str) -> String {
    let replaced = input.replace('\\', "/");
    let mut stack: Vec<&str> = Vec::new();
    for seg in replaced.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    stack.join("/")
}

pub fn get_ownership_category(rel_path: &str) -> PathOwnershipCategory {
    if rel_path.is_empty() {
        return PathOwnershipCategory::Unprotected;
    }
    let normalized = posix_normalize(rel_path);
    let lower = normalized.to_ascii_lowercase();

    if lower == ".lampas" || lower.starts_with(".lampas/") || lower.starts_with(".lampas-moving-") {
        return PathOwnershipCategory::ReservedInternal;
    }

    for item in PROTECTED_PLAYER_DATA_ITEMS {
        if lower == *item {
            return PathOwnershipCategory::ProtectedPlayerData;
        }
    }

    for dir in PROTECTED_PLAYER_DATA_DIRS {
        let bare = &dir[..dir.len() - 1];
        if lower == bare || lower.starts_with(dir) {
            return PathOwnershipCategory::ProtectedPlayerData;
        }
    }

    for dir in ["mods/", "config/", "resourcepacks/"] {
        let bare = &dir[..dir.len() - 1];
        if lower == bare || lower.starts_with(dir) {
            return PathOwnershipCategory::ManagedPackFiles;
        }
    }

    PathOwnershipCategory::Unprotected
}

pub fn is_path_protected(rel_path: &str) -> bool {
    matches!(
        get_ownership_category(rel_path),
        PathOwnershipCategory::ReservedInternal | PathOwnershipCategory::ProtectedPlayerData
    )
}

pub fn is_preserved_seed_file(rel_path: &str, policy: &str) -> bool {
    if policy != "PRESERVE" {
        return false;
    }
    match canonicalize_relative_path(rel_path) {
        Ok(canon) => canon == "options.txt" || canon == "servers.dat",
        Err(_) => false,
    }
}

pub fn is_options_keybind_patch(patch: &Value) -> bool {
    let Some(obj) = patch.as_object() else {
        return false;
    };
    let raw_path = obj
        .get("path")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            obj.get("file")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or("");
    if raw_path.is_empty() {
        return false;
    }
    if canonicalize_relative_path(raw_path).ok().as_deref() != Some("options.txt") {
        return false;
    }
    if obj.get("adapter").and_then(|v| v.as_str()) != Some("properties") {
        return false;
    }
    if obj.get("mode").and_then(|v| v.as_str()) != Some("once") {
        return false;
    }
    if obj.get("missingFile").and_then(|v| v.as_str()) != Some("defer") {
        return false;
    }
    let Some(ops) = obj.get("operations").and_then(|v| v.as_array()) else {
        return false;
    };
    if ops.is_empty() {
        return false;
    }
    ops.iter().all(|item| {
        let Some(op) = item.as_object() else {
            return false;
        };
        if op.get("op").and_then(|v| v.as_str()) != Some("set") {
            return false;
        }
        let Some(path) = op.get("path").and_then(|v| v.as_array()) else {
            return false;
        };
        if path.len() != 1 {
            return false;
        }
        let Some(key) = path[0].as_str() else {
            return false;
        };
        if !OPTIONS_KEYBIND_KEY_RE.is_match(key) {
            return false;
        }
        op.get("value")
            .and_then(|v| v.as_str())
            .is_some_and(|val| OPTIONS_KEYBIND_VALUE_RE.is_match(val))
    })
}

fn strip_extended_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

fn lexical_abs(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(s) => out.push(s),
        }
    }
    out
}

pub fn get_canonical_disk_path(target: &Path) -> PathBuf {
    canonical_with_depth(&lexical_abs(target), 0)
}

/// Canonicalizes `resolved`, following dangling symlinks/junctions by hand so
/// that a link whose target does not exist cannot hide its real destination.
fn canonical_with_depth(resolved: &Path, link_depth: usize) -> PathBuf {
    const MAX_LINK_DEPTH: usize = 32;
    if link_depth > MAX_LINK_DEPTH {
        return resolved.to_path_buf();
    }
    if fs::symlink_metadata(resolved).is_ok() {
        if let Ok(real) = fs::canonicalize(resolved) {
            return strip_extended_prefix(real);
        }
        if let Ok(link) = fs::read_link(resolved) {
            let next = lexical_abs(
                &resolved
                    .parent()
                    .unwrap_or_else(|| Path::new(""))
                    .join(link),
            );
            return canonical_with_depth(&next, link_depth + 1);
        }
        return resolved.to_path_buf();
    }
    let (Some(parent), Some(name)) = (resolved.parent(), resolved.file_name()) else {
        return resolved.to_path_buf();
    };
    let mut base = canonical_with_depth(parent, link_depth);
    base.push(name);
    base
}

/// Strips `base` from `target`, comparing components case-insensitively on Windows.
fn strip_base_prefix(target: &Path, base: &Path) -> Option<PathBuf> {
    if let Ok(rel) = target.strip_prefix(base) {
        return Some(rel.to_path_buf());
    }
    if !cfg!(windows) {
        return None;
    }
    let mut remaining = target.components();
    for base_comp in base.components() {
        let target_comp = remaining.next()?;
        let lhs = base_comp.as_os_str().to_string_lossy().to_lowercase();
        let rhs = target_comp.as_os_str().to_string_lossy().to_lowercase();
        if lhs != rhs {
            return None;
        }
    }
    Some(remaining.as_path().to_path_buf())
}
pub fn resolve_and_contain_path(
    base_dir: &Path,
    target_rel_or_abs: &Path,
    allow_equal: bool,
) -> Result<PathBuf, PathContainmentError> {
    let resolved_base = lexical_abs(base_dir);
    let resolved_target = if target_rel_or_abs.is_absolute() {
        lexical_abs(target_rel_or_abs)
    } else {
        lexical_abs(&resolved_base.join(target_rel_or_abs))
    };

    let comp_base = if cfg!(windows) {
        resolved_base.to_string_lossy().to_ascii_lowercase()
    } else {
        resolved_base.to_string_lossy().into_owned()
    };
    let comp_target = if cfg!(windows) {
        resolved_target.to_string_lossy().to_ascii_lowercase()
    } else {
        resolved_target.to_string_lossy().into_owned()
    };

    if comp_target == comp_base {
        if allow_equal {
            return Ok(resolved_target);
        }
        return Err(PathContainmentError(format!(
            "Target path cannot be identical to base directory: '{}'",
            target_rel_or_abs.display()
        )));
    }

    let sep = std::path::MAIN_SEPARATOR;
    let base_prefix = if comp_base.ends_with(sep) {
        comp_base.clone()
    } else {
        format!("{comp_base}{sep}")
    };

    if !comp_target.starts_with(&base_prefix) {
        if cfg!(windows) {
            let canon_base = get_canonical_disk_path(&resolved_base)
                .to_string_lossy()
                .to_ascii_lowercase();
            let canon_target = get_canonical_disk_path(&resolved_target)
                .to_string_lossy()
                .to_ascii_lowercase();
            let canon_prefix = if canon_base.ends_with(sep) {
                canon_base.clone()
            } else {
                format!("{canon_base}{sep}")
            };
            if canon_target == canon_base {
                if allow_equal {
                    return Ok(resolved_target);
                }
                return Err(PathContainmentError(format!(
                    "Target path cannot be identical to base directory: '{}'",
                    target_rel_or_abs.display()
                )));
            }
            if canon_target.starts_with(&canon_prefix) {
                return Ok(resolved_target);
            }
        }
        return Err(PathContainmentError(format!(
            "Path containment violation: '{}' resolves outside base directory '{}'",
            target_rel_or_abs.display(),
            base_dir.display()
        )));
    }

    Ok(resolved_target)
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        if meta.file_type().is_symlink() {
            return true;
        }
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

pub fn check_physical_ancestry_sync(
    base_dir: &Path,
    full_path: &Path,
    options: &PhysicalAncestryOptions,
) -> Result<(), PathContainmentError> {
    let resolved_base = lexical_abs(base_dir);
    let resolved_target = lexical_abs(full_path);

    resolve_and_contain_path(&resolved_base, &resolved_target, true)?;

    let canon_base = get_canonical_disk_path(&resolved_base);
    let rel = strip_base_prefix(&resolved_target, &resolved_base).ok_or_else(|| {
        PathContainmentError(format!(
            "Path '{}' is not inside '{}'",
            resolved_target.display(),
            resolved_base.display()
        ))
    })?;

    let mut cursor = resolved_base.clone();
    for comp in rel.components() {
        if let Component::Normal(seg) = comp {
            cursor.push(seg);
            match fs::symlink_metadata(&cursor) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(PathContainmentError(format!(
                        "Failed to inspect path ancestry '{}': {e}",
                        cursor.display()
                    )));
                }
                Ok(meta) => {
                    if is_symlink_or_reparse(&meta) {
                        if options.disallow_symlinks {
                            return Err(PathContainmentError(format!(
                                "Symbolic link or junction is prohibited in path ancestry: '{}'",
                                cursor.display()
                            )));
                        }
                        let real_cursor = get_canonical_disk_path(&cursor);
                        resolve_and_contain_path(&canon_base, &real_cursor, true)?;
                    } else if !meta.is_file() && !meta.is_dir() {
                        return Err(PathContainmentError(format!(
                            "Special filesystem entry is prohibited: '{}'",
                            cursor.display()
                        )));
                    }
                }
            }
        }
    }

    if let Ok(meta) = fs::symlink_metadata(&resolved_target)
        && !is_symlink_or_reparse(&meta)
        && !meta.is_file()
        && !meta.is_dir()
    {
        return Err(PathContainmentError(format!(
            "Special filesystem entry is prohibited: '{}'",
            resolved_target.display()
        )));
    }

    if options.enforce_ownership {
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let actual = get_ownership_category(&rel_str);
        if let Some(expected) = options.expected_category {
            if actual != expected {
                return Err(PathContainmentError(format!(
                    "Ownership mismatch for '{rel_str}': expected {expected:?}, got {actual:?}"
                )));
            }
        } else if is_path_protected(&rel_str) {
            return Err(PathContainmentError(format!(
                "Target path falls into protected namespace: '{rel_str}'"
            )));
        }
    }

    Ok(())
}

pub fn assert_subordinate_root(
    game_dir: &Path,
    sub_dir: &Path,
) -> Result<PathBuf, PathContainmentError> {
    let resolved_game = lexical_abs(game_dir);
    let resolved_sub = if sub_dir.is_absolute() {
        lexical_abs(sub_dir)
    } else {
        lexical_abs(&resolved_game.join(sub_dir))
    };

    resolve_and_contain_path(&resolved_game, &resolved_sub, true)?;

    let canon_game = get_canonical_disk_path(&resolved_game);
    let rel = strip_base_prefix(&resolved_sub, &resolved_game)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
        .to_ascii_lowercase();

    let expected_category = if rel == ".lampas" || rel.starts_with(".lampas/") {
        Some(PathOwnershipCategory::ReservedInternal)
    } else if rel == "mods" || rel.starts_with("mods/") {
        Some(PathOwnershipCategory::ManagedPackFiles)
    } else {
        None
    };

    let sub_meta = match fs::symlink_metadata(&resolved_sub) {
        Ok(meta) => Some(meta),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(PathContainmentError(format!(
                "Failed to stat subordinate root: {e}"
            )));
        }
    };

    if let Some(meta) = sub_meta {
        if is_symlink_or_reparse(&meta) {
            return Err(PathContainmentError(format!(
                "Subordinate root cannot be a symbolic link: '{}'",
                resolved_sub.display()
            )));
        }
        check_physical_ancestry_sync(
            &resolved_game,
            &resolved_sub,
            &PhysicalAncestryOptions {
                disallow_symlinks: true,
                enforce_ownership: expected_category.is_some(),
                expected_category,
            },
        )?;
        let real_sub = get_canonical_disk_path(&resolved_sub);
        resolve_and_contain_path(&canon_game, &real_sub, true)?;
    } else {
        let mut parent = resolved_sub.parent().map(Path::to_path_buf);
        while let Some(p) = &parent {
            if strip_base_prefix(p, &resolved_game).is_some_and(|r| r.as_os_str().is_empty()) {
                break;
            }
            match fs::symlink_metadata(p) {
                Ok(_) => break,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(PathContainmentError(format!(
                        "Failed to inspect parent '{}': {e}",
                        p.display()
                    )));
                }
            }
            parent = p.parent().map(Path::to_path_buf);
        }
        if let Some(existing_parent) = parent
            && fs::symlink_metadata(&existing_parent).is_ok()
        {
            check_physical_ancestry_sync(
                &resolved_game,
                &existing_parent,
                &PhysicalAncestryOptions {
                    disallow_symlinks: true,
                    enforce_ownership: false,
                    expected_category: None,
                },
            )?;
            let real_parent = get_canonical_disk_path(&existing_parent);
            resolve_and_contain_path(&canon_game, &real_parent, true)?;
        }
    }

    Ok(resolved_sub)
}
