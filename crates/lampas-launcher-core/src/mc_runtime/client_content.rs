use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rand::Rng;
use serde_json::Value;
use zip::ZipArchive;

use super::internal::{
    HashAlgorithm, Result, RuntimeError, check_ancestors_no_symlinks, check_physical_ancestry,
    current_iso8601_utc, hash_file, is_reparse_or_symlink, is_special_file,
    resolve_and_contain_path, write_atomic_file_sync,
};
use crate::types::{
    CustomClientMod, CustomResourcePack, CustomShaderPack, LauncherConfig, RequiredResourcePack,
    ResourcePackCompatibility, ResourcePackEntry, ResourcePackListing, ResourcePackSource,
};

const LAST_PRE_MINOR_VERSION: i64 = 64;
const MAX_PACK_MCMETA_BYTES: u64 = 1024 * 1024;

pub fn is_valid_server_address(server: &str) -> bool {
    if server.is_empty() || server.trim() != server || server.starts_with('-') {
        return false;
    }
    if server.contains("://")
        || server.contains('/')
        || server.contains('\\')
        || server.chars().any(|c| c.is_whitespace())
        || server.contains('?')
        || server.contains('#')
        || server.contains('@')
    {
        return false;
    }

    let (host, port_str) = if server.starts_with('[') {
        let Some(close) = server.find(']') else {
            return false;
        };
        let h = &server[1..close];
        let rest = &server[close + 1..];
        let p = if rest.is_empty() {
            None
        } else if let Some(stripped) = rest.strip_prefix(':') {
            Some(stripped)
        } else {
            return false;
        };
        (h, p)
    } else if let Some(colon_idx) = server.rfind(':') {
        if server.find(':') == Some(colon_idx) {
            (&server[..colon_idx], Some(&server[colon_idx + 1..]))
        } else {
            (server, None)
        }
    } else {
        (server, None)
    };

    if host.is_empty() {
        return false;
    }

    if let Some(p_str) = port_str {
        if p_str.is_empty() || !p_str.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        let Ok(port) = p_str.parse::<u32>() else {
            return false;
        };
        if !(1..=65535).contains(&port) {
            return false;
        }
    }

    if host.parse::<std::net::Ipv4Addr>().is_ok() || host.parse::<std::net::Ipv6Addr>().is_ok() {
        return true;
    }

    // RFC 1123 hostname
    host.split('.').all(|label| {
        !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    })
}

fn assert_importable_file(
    source_path: &Path,
    expected_ext: &str,
    plural: &str,
    singular: &str,
    label: &str,
) -> Result<()> {
    if !source_path.is_absolute() {
        return Err(RuntimeError::InvalidInput(format!(
            "Only local {expected_ext} files can be added as {plural}."
        )));
    }
    let ext = source_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e.to_ascii_lowercase()))
        .unwrap_or_default();
    if ext != expected_ext {
        return Err(RuntimeError::InvalidInput(format!(
            "Only local {expected_ext} files can be added as {plural}."
        )));
    }
    let lstat = fs::symlink_metadata(source_path).map_err(|_| {
        RuntimeError::InvalidInput(format!("{label} file not found: {}", source_path.display()))
    })?;
    if is_reparse_or_symlink(&lstat) {
        return Err(RuntimeError::PathContainment(format!(
            "Cannot import symbolic link as {singular}."
        )));
    }
    if !lstat.is_file() {
        return Err(RuntimeError::InvalidInput(format!(
            "{label} file not found: {}",
            source_path.display()
        )));
    }
    check_ancestors_no_symlinks(source_path)?;
    Ok(())
}

fn promote_import(
    source_path: &Path,
    dir: &Path,
    destination: &Path,
    filename: &str,
    ext: &str,
    backup_prefix: &str,
    singular: &str,
) -> Result<()> {
    let r: u64 = rand::rng().random();
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let temp_path = dir.join(format!(".importing-{ts}-{r:016x}{ext}"));

    let mut src_file = fs::File::open(source_path)?;
    let mut dst_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)?;
    if let Err(e) = std::io::copy(&mut src_file, &mut dst_file) {
        drop(dst_file);
        let _ = fs::remove_file(&temp_path);
        return Err(RuntimeError::Io(e));
    }
    drop(dst_file);

    let temp_meta = fs::symlink_metadata(&temp_path)?;
    if is_reparse_or_symlink(&temp_meta) {
        let _ = fs::remove_file(&temp_path);
        return Err(RuntimeError::PathContainment(
            "Temporary import staging resolved to a symbolic link.".to_string(),
        ));
    }

    let mut backup_path: Option<PathBuf> = None;
    if destination.exists() {
        let b_path = dir.join(format!("{backup_prefix}-{ts}-{r:016x}.bak"));
        if let Err(e) = fs::rename(destination, &b_path) {
            let _ = fs::remove_file(&temp_path);
            return Err(RuntimeError::Io(e));
        }
        backup_path = Some(b_path);
    }

    if let Err(rename_err) = fs::rename(&temp_path, destination) {
        let _ = fs::remove_file(&temp_path);
        if let Some(ref b_path) = backup_path
            && b_path.exists()
            && fs::rename(b_path, destination).is_err()
        {
            return Err(RuntimeError::Other(format!(
                "Failed to replace {singular} '{filename}' and automatic rollback failed. The original is preserved at '{}'.",
                b_path.file_name().and_then(|n| n.to_str()).unwrap_or("")
            )));
        }
        return Err(RuntimeError::Io(rename_err));
    }

    if let Some(b_path) = backup_path {
        let _ = fs::remove_file(b_path);
    }
    Ok(())
}

fn assert_zip_header(source_path: &Path, singular: &str) -> Result<()> {
    let mut f = fs::File::open(source_path)?;
    let mut header = [0u8; 4];
    if f.read_exact(&mut header).is_err() || u32::from_le_bytes(header) != 0x0403_4b50 {
        return Err(RuntimeError::InvalidInput(format!(
            "{} is not a valid {singular} (.zip) archive.",
            source_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
        )));
    }
    Ok(())
}

pub fn list_zip_entry_names(archive_path: &Path) -> Result<Vec<String>> {
    let file = fs::File::open(archive_path)?;
    let mut archive = ZipArchive::new(file).map_err(|_| {
        RuntimeError::InvalidInput(format!(
            "{} is not a valid .zip archive.",
            archive_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
        ))
    })?;
    const MAX_ZIP_ENTRIES: usize = 100_000;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(RuntimeError::TransferLimit {
            label: "zip central directory entries".to_string(),
            limit: MAX_ZIP_ENTRIES as u64,
            actual: archive.len() as u64,
        });
    }
    let mut names = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).map_err(|_| {
            RuntimeError::InvalidInput(format!(
                "{} is not a valid .zip archive.",
                archive_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
            ))
        })?;
        let name = entry.name().map_err(|_| {
            RuntimeError::InvalidInput(format!(
                "{} is not a valid .zip archive.",
                archive_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
            ))
        })?;
        names.push(name.into_owned());
    }
    Ok(names)
}

pub fn read_zip_entry(archive_path: &Path, name: &str, max_bytes: u64) -> Option<Vec<u8>> {
    if name.contains("..") || name.starts_with('/') || name.starts_with('\\') {
        return None;
    }
    let file = fs::File::open(archive_path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let entry = archive.by_name(name).ok()?;
    if let Some(mode) = entry.unix_mode()
        && (mode & 0o170000) == 0o120000
    {
        return None;
    }
    if entry.size() > max_bytes {
        return None;
    }
    let mut buf = Vec::new();
    entry.take(max_bytes + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > max_bytes {
        return None;
    }
    Some(buf)
}

pub fn assert_resource_pack_archive(archive_path: &Path) -> Result<()> {
    let filename = archive_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if !filename.ends_with(".zip") {
        return Err(RuntimeError::InvalidInput(format!(
            "Minecraft only lists resource packs whose name ends in lowercase .zip. Rename {filename} and try again."
        )));
    }
    if filename.contains("..") {
        return Err(RuntimeError::InvalidInput(format!(
            "Rename {filename} without \"..\" and try again."
        )));
    }
    let names: Vec<String> = list_zip_entry_names(archive_path)?
        .into_iter()
        .map(|n| n.replace('\\', "/"))
        .collect();
    if names.iter().any(|n| n == "pack.mcmeta") {
        return Ok(());
    }
    if let Some(nested) = names.iter().find(|n| n.ends_with("/pack.mcmeta")) {
        let folder = &nested[..nested.len() - "pack.mcmeta".len()];
        return Err(RuntimeError::InvalidInput(format!(
            "{filename} has its pack.mcmeta inside a folder ({folder}). Minecraft only lists packs with pack.mcmeta at the top of the zip."
        )));
    }
    if names.iter().any(|n| n.starts_with("shaders/")) {
        return Err(RuntimeError::InvalidInput(format!(
            "{filename} is a shader pack. Add it in Mods under Shaders."
        )));
    }
    Err(RuntimeError::InvalidInput(format!(
        "{filename} has no pack.mcmeta, so it isn't a resource pack."
    )))
}

pub type PackFormat = (i64, i64);

pub fn game_resource_pack_format(minecraft_version: Option<&str>) -> Option<PackFormat> {
    match minecraft_version {
        Some("26.2") => Some((88, 0)),
        _ => None,
    }
}

fn read_format(value: &Value, default_minor: i64) -> Option<PackFormat> {
    if let Some(n) = value.as_i64()
        && n >= 0
    {
        return Some((n, default_minor));
    }
    if let Some(arr) = value.as_array()
        && !arr.is_empty()
        && arr.iter().all(|v| v.as_i64().is_some_and(|n| n >= 0))
    {
        let maj = arr[0].as_i64()?;
        let min = if arr.len() > 1 {
            arr[1].as_i64()?
        } else {
            default_minor
        };
        return Some((maj, min));
    }
    None
}

pub fn declared_pack_formats(mcmeta: &str) -> Option<(PackFormat, PackFormat)> {
    let trimmed = mcmeta.trim_start_matches('\u{FEFF}');
    let root: Value = serde_json::from_str(trimmed).ok()?;
    let pack = root.get("pack")?.as_object()?;

    if pack.contains_key("min_format") || pack.contains_key("max_format") {
        let min = read_format(pack.get("min_format")?, 0)?;
        let max = read_format(pack.get("max_format")?, i32::MAX as i64)?;
        if min <= max {
            return Some((min, max));
        }
        return None;
    }

    if let Some(supported) = pack.get("supported_formats") {
        let range: Option<(i64, i64)> = if let Some(n) = supported.as_i64() {
            Some((n, n))
        } else if let Some(arr) = supported.as_array() {
            if arr.len() == 2 {
                Some((arr[0].as_i64()?, arr[1].as_i64()?))
            } else {
                None
            }
        } else if let Some(obj) = supported.as_object() {
            Some((
                obj.get("min_inclusive")?.as_i64()?,
                obj.get("max_inclusive")?.as_i64()?,
            ))
        } else {
            None
        };
        if let Some((min_f, max_f)) = range
            && min_f <= max_f
            && max_f <= LAST_PRE_MINOR_VERSION
        {
            return Some(((min_f, 0), (max_f, 0)));
        }
        return None;
    }

    if let Some(pf) = pack.get("pack_format").and_then(|v| v.as_i64())
        && pf <= LAST_PRE_MINOR_VERSION
    {
        return Some(((pf, 0), (pf, 0)));
    }
    None
}

pub fn resource_pack_compatibility(
    archive_path: &Path,
    game: Option<PackFormat>,
) -> ResourcePackCompatibility {
    let Some(game_fmt) = game else {
        return ResourcePackCompatibility::Unknown;
    };
    let Some(bytes) = read_zip_entry(archive_path, "pack.mcmeta", MAX_PACK_MCMETA_BYTES) else {
        return ResourcePackCompatibility::Unknown;
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return ResourcePackCompatibility::Unknown;
    };
    let Some((min_fmt, max_fmt)) = declared_pack_formats(&text) else {
        return ResourcePackCompatibility::Unknown;
    };
    if max_fmt < game_fmt {
        ResourcePackCompatibility::Old
    } else if game_fmt < min_fmt {
        ResourcePackCompatibility::New
    } else {
        ResourcePackCompatibility::Compatible
    }
}

pub fn resource_pack_identifier(filename: &str) -> String {
    if filename.starts_with("file/") {
        filename.to_string()
    } else {
        format!("file/{filename}")
    }
}

fn names_pack(entry: &str, filename: &str) -> bool {
    entry == resource_pack_identifier(filename) || entry == filename
}

fn parse_pack_list(raw_val: &str) -> Option<Vec<String>> {
    let arr: Vec<Value> = serde_json::from_str(raw_val).ok()?;
    Some(
        arr.into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
    )
}

fn safe_options_path(game_dir: &Path) -> Result<PathBuf> {
    let options_path = resolve_and_contain_path(game_dir, "options.txt")?;
    check_physical_ancestry(game_dir, &options_path, true)?;
    if options_path.exists() {
        let meta = fs::symlink_metadata(&options_path)?;
        if is_special_file(&meta) {
            return Err(RuntimeError::PathContainment(
                "Safety violation: options.txt is a symbolic link or special file.".to_string(),
            ));
        }
    }
    Ok(options_path)
}

pub fn read_selected_resource_packs(game_dir: &Path) -> Result<Option<Vec<String>>> {
    let options_path = safe_options_path(game_dir)?;
    if !options_path.exists() {
        return Ok(Some(Vec::new()));
    }
    let content = fs::read_to_string(&options_path)?;
    let Some(line) = content.lines().find(|l| l.starts_with("resourcePacks:")) else {
        return Ok(Some(Vec::new()));
    };
    Ok(parse_pack_list(line["resourcePacks:".len()..].trim()))
}

pub fn is_resource_pack_selected(selected: &[String], filename: &str) -> bool {
    selected.iter().any(|entry| names_pack(entry, filename))
}

pub fn set_resource_pack_selected(
    game_dir: &Path,
    filename: &str,
    selected: bool,
    keep_on_top: &[String],
    incompatible: bool,
) -> Result<()> {
    let options_path = safe_options_path(game_dir)?;
    if !options_path.exists() {
        if !selected {
            return Ok(());
        }
        return Err(RuntimeError::GameOptionsMissing);
    }

    let content = fs::read_to_string(&options_path)?;
    let eol = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines: Vec<String> = if content.contains("\r\n") {
        content.split("\r\n").map(str::to_string).collect()
    } else {
        content.split('\n').map(str::to_string).collect()
    };

    let mut insert_at = if lines.last().is_some_and(|l| l.is_empty()) {
        lines.len() - 1
    } else {
        lines.len()
    };

    let read_line = |key: &str, lines: &[String]| -> Result<(Option<usize>, Vec<String>)> {
        let prefix = format!("{key}:");
        let Some(idx) = lines.iter().position(|l| l.starts_with(&prefix)) else {
            return Ok((None, Vec::new()));
        };
        let list = parse_pack_list(lines[idx][prefix.len()..].trim()).ok_or_else(|| {
            RuntimeError::Other(
                "The resource pack list in your game options can't be read. Turn the pack on in Minecraft under Options -> Resource Packs instead.".to_string(),
            )
        })?;
        Ok((Some(idx), list))
    };

    let (packs_idx, packs_list) = read_line("resourcePacks", &lines)?;
    let (incompat_idx, incompat_list) = read_line("incompatibleResourcePacks", &lines)?;

    let mut entry = resource_pack_identifier(filename);
    let next_packs: Vec<String> = if selected {
        if let Some(existing) = packs_list.iter().find(|item| names_pack(item, filename)) {
            entry = existing.clone();
            packs_list.clone()
        } else {
            let mut next = packs_list.clone();
            let top: HashSet<String> = keep_on_top
                .iter()
                .map(|n| resource_pack_identifier(n))
                .collect();
            let first_top = next.iter().position(|item| {
                top.contains(item) || top.contains(&resource_pack_identifier(item))
            });
            if packs_idx.is_none() && !next.iter().any(|x| x == "vanilla") {
                next.push("vanilla".to_string());
            }
            match first_top {
                None => next.push(entry.clone()),
                Some(idx) => next.insert(idx, entry.clone()),
            }
            next
        }
    } else {
        packs_list
            .iter()
            .filter(|item| !names_pack(item, filename))
            .cloned()
            .collect()
    };

    let mut next_incompat: Vec<String> = incompat_list
        .iter()
        .filter(|item| !names_pack(item, filename))
        .cloned()
        .collect();
    if selected && incompatible {
        next_incompat.push(entry);
    }

    let mut changed = false;
    let mut write_line = |key: &str, idx: Option<usize>, current: &[String], next: &[String]| {
        if current == next {
            return;
        }
        if idx.is_none() && next.is_empty() {
            return;
        }
        let serialized = serde_json::to_string(next).unwrap_or_else(|_| "[]".to_string());
        let line = format!("{key}:{serialized}");
        match idx {
            None => {
                lines.insert(insert_at, line);
                insert_at += 1;
            }
            Some(i) => lines[i] = line,
        }
        changed = true;
    };

    write_line(
        "incompatibleResourcePacks",
        incompat_idx,
        &incompat_list,
        &next_incompat,
    );
    write_line("resourcePacks", packs_idx, &packs_list, &next_packs);

    if changed {
        write_atomic_file_sync(&options_path, lines.join(eol).as_bytes())?;
    }
    Ok(())
}

pub fn reconcile_resource_packs(
    existing_packs: &[String],
    current_required: &[String],
    old_managed: &[String],
) -> Vec<String> {
    let current_set: HashSet<&str> = current_required.iter().map(String::as_str).collect();
    let old_set: HashSet<&str> = old_managed.iter().map(String::as_str).collect();

    let mut reconciled: Vec<String> = existing_packs
        .iter()
        .filter(|item| !old_set.contains(item.as_str()) && !current_set.contains(item.as_str()))
        .cloned()
        .collect();

    for req in current_required {
        if !reconciled.contains(req) {
            reconciled.push(req.clone());
        }
    }

    if existing_packs.iter().any(|x| x == "vanilla") && !reconciled.iter().any(|x| x == "vanilla") {
        reconciled.insert(0, "vanilla".to_string());
    }

    reconciled
}

pub async fn verify_required_resource_packs(
    game_dir: &Path,
    required_packs: &[RequiredResourcePack],
) -> Result<()> {
    for pack in required_packs {
        let candidates = [
            game_dir.join(&pack.path),
            game_dir.join("resourcepacks").join(&pack.filename),
        ];
        let resolved = candidates.into_iter().find(|p| p.exists()).ok_or_else(|| {
            RuntimeError::Other(format!(
                "Unable to prepare required Lampas resource pack ({}): File missing at {}. Run Repair and try again.",
                pack.id, pack.path
            ))
        })?;
        if !pack.sha256.is_empty() {
            let actual = hash_file(&resolved, HashAlgorithm::Sha256).await?;
            if !actual.eq_ignore_ascii_case(&pack.sha256) {
                return Err(RuntimeError::Other(format!(
                    "Required resource pack '{}' failed integrity verification.",
                    pack.id
                )));
            }
        }
    }
    Ok(())
}

fn clear_stale_fabric_default_pack_tracker(game_dir: &Path) {
    for rel in [
        "data/fabric_default_resource_packs.json",
        "data/fabricDefaultResourcePacks.dat",
    ] {
        let Ok(tracker_path) = resolve_and_contain_path(game_dir, rel) else {
            continue;
        };
        if check_physical_ancestry(game_dir, &tracker_path, true).is_err() {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(&tracker_path)
            && meta.is_file()
            && !is_special_file(&meta)
        {
            let _ = fs::remove_file(&tracker_path);
        }
    }
}

pub async fn reconcile_required_resource_packs(
    game_dir: &Path,
    required: &[RequiredResourcePack],
    previous_managed: &[String],
) -> Result<Vec<String>> {
    if !required.is_empty() {
        verify_required_resource_packs(game_dir, required).await?;
    }

    let options_path = safe_options_path(game_dir)?;
    let existing_content = if !options_path.exists() {
        clear_stale_fabric_default_pack_tracker(game_dir);
        None
    } else {
        let content = fs::read_to_string(&options_path)?;
        if !content.lines().any(|l| l.starts_with("resourcePacks:")) {
            clear_stale_fabric_default_pack_tracker(game_dir);
        }
        Some(content)
    };

    if required.is_empty() && previous_managed.is_empty() {
        return Ok(Vec::new());
    }

    let old_ids: Vec<String> = previous_managed
        .iter()
        .map(|f| resource_pack_identifier(f))
        .collect();
    let mut current_ids: Vec<String> = Vec::new();
    for p in required {
        let id = resource_pack_identifier(&p.filename);
        if !current_ids.contains(&id) {
            current_ids.push(id);
        }
    }
    let current_filenames: Vec<String> = required.iter().map(|p| p.filename.clone()).collect();

    let Some(content) = existing_content else {
        if !required.is_empty() {
            let mut packs = vec!["vanilla".to_string()];
            for id in &current_ids {
                if !packs.contains(id) {
                    packs.push(id.clone());
                }
            }
            let content = format!("resourcePacks:{}\n", serde_json::to_string(&packs).unwrap());
            write_atomic_file_sync(&options_path, content.as_bytes())?;
        }
        return Ok(current_filenames);
    };
    let eol = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines: Vec<String> = if content.contains("\r\n") {
        content.split("\r\n").map(str::to_string).collect()
    } else {
        content.split('\n').map(str::to_string).collect()
    };

    if let Some(idx) = lines.iter().position(|l| l.starts_with("resourcePacks:")) {
        let raw_val = lines[idx]["resourcePacks:".len()..].trim().to_string();
        if let Some(parsed) = parse_pack_list(&raw_val) {
            let reconciled = reconcile_resource_packs(&parsed, &current_ids, &old_ids);
            let new_val = serde_json::to_string(&reconciled).unwrap();
            if new_val != raw_val {
                lines[idx] = format!("resourcePacks:{new_val}");
                write_atomic_file_sync(&options_path, lines.join(eol).as_bytes())?;
            }
        } else {
            let backup_path = resolve_and_contain_path(game_dir, "options.txt.lampas-backup")?;
            check_physical_ancestry(game_dir, &backup_path, true)?;
            write_atomic_file_sync(&backup_path, content.as_bytes())?;
            clear_stale_fabric_default_pack_tracker(game_dir);
            let mut reconstructed = vec!["vanilla".to_string()];
            for id in &current_ids {
                if !reconstructed.contains(id) {
                    reconstructed.push(id.clone());
                }
            }
            lines[idx] = format!(
                "resourcePacks:{}",
                serde_json::to_string(&reconstructed).unwrap()
            );
            write_atomic_file_sync(&options_path, lines.join(eol).as_bytes())?;
        }
    } else if !required.is_empty() {
        let mut packs = vec!["vanilla".to_string()];
        for id in &current_ids {
            if !packs.contains(id) {
                packs.push(id.clone());
            }
        }
        let new_line = format!("resourcePacks:{}", serde_json::to_string(&packs).unwrap());
        let new_content = if content.ends_with('\n') || content.ends_with('\r') {
            format!("{content}{new_line}{eol}")
        } else {
            format!("{content}{eol}{new_line}{eol}")
        };
        write_atomic_file_sync(&options_path, new_content.as_bytes())?;
    }

    Ok(current_filenames)
}

fn mod_path(game_dir: &Path, filename: &str, enabled: bool) -> Result<PathBuf> {
    let base = Path::new(filename)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if base != filename || !filename.to_ascii_lowercase().ends_with(".jar") {
        return Err(RuntimeError::InvalidInput(
            "Invalid local mod filename.".to_string(),
        ));
    }
    let rel = if enabled {
        format!("mods/{filename}")
    } else {
        format!("mods/{filename}.disabled")
    };
    resolve_and_contain_path(game_dir, &rel)
}

pub struct ClientModManager;

impl ClientModManager {
    pub fn list(config: &LauncherConfig) -> Vec<CustomClientMod> {
        config.custom_client_mods.clone().unwrap_or_default()
    }

    pub fn add(
        config: &mut LauncherConfig,
        source_paths: &[PathBuf],
    ) -> Result<Vec<CustomClientMod>> {
        let game_dir = Path::new(&config.game_dir);
        let mods_dir = resolve_and_contain_path(game_dir, "mods")?;
        fs::create_dir_all(&mods_dir)?;
        check_physical_ancestry(game_dir, &mods_dir, true)?;

        let mut mods = config.custom_client_mods.clone().unwrap_or_default();
        let mut selected = Vec::with_capacity(source_paths.len());

        for src in source_paths {
            assert_importable_file(src, ".jar", "client mods", "client mod", "Mod")?;
            let filename = src
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| RuntimeError::InvalidInput("Invalid mod filename".to_string()))?
                .to_string();
            let existing = mods
                .iter()
                .any(|m| m.filename.eq_ignore_ascii_case(&filename));
            let destination = mod_path(game_dir, &filename, true)?;
            check_physical_ancestry(game_dir, &destination, true)?;

            let dest_existed = destination.exists();
            if dest_existed {
                let meta = fs::symlink_metadata(&destination)?;
                if is_special_file(&meta) {
                    return Err(RuntimeError::PathContainment(format!(
                        "Cannot overwrite symbolic link or special file at destination mod: {filename}"
                    )));
                }
                if !existing && src != &destination {
                    return Err(RuntimeError::ModPolicy(format!(
                        "{filename} already exists in the mods folder and is not a launcher-managed local mod."
                    )));
                }
            }
            selected.push((src.clone(), filename, destination, dest_existed));
        }

        let mut created: Vec<PathBuf> = Vec::new();
        let res = (|| -> Result<()> {
            for (src, filename, dest, existed) in &selected {
                if !existed {
                    created.push(dest.clone());
                }
                promote_import(
                    src,
                    &mods_dir,
                    dest,
                    filename,
                    ".jar",
                    ".mod-backup",
                    "client mod",
                )?;
            }
            for (_, filename, dest, _) in &selected {
                let size = fs::metadata(dest)?.len();
                if let Some(existing) = mods
                    .iter_mut()
                    .find(|m| m.filename.eq_ignore_ascii_case(filename))
                {
                    let disabled_path = mod_path(game_dir, filename, false)?;
                    if disabled_path.exists() {
                        let _ = fs::remove_file(&disabled_path);
                        created.retain(|p| p != dest);
                    }
                    existing.filename = filename.clone();
                    existing.enabled = true;
                    existing.added_at = current_iso8601_utc();
                    existing.size = size;
                } else {
                    mods.push(CustomClientMod {
                        filename: filename.clone(),
                        enabled: true,
                        added_at: current_iso8601_utc(),
                        size,
                    });
                }
            }
            config.custom_client_mods = Some(mods.clone());
            Ok(())
        })();

        if let Err(e) = res {
            for target in created {
                let _ = fs::remove_file(target);
            }
            return Err(e);
        }
        Ok(mods)
    }

    pub fn set_enabled(
        config: &mut LauncherConfig,
        filename: &str,
        enabled: bool,
    ) -> Result<Vec<CustomClientMod>> {
        let game_dir = Path::new(&config.game_dir);
        let mut mods = config.custom_client_mods.clone().unwrap_or_default();
        let Some(entry) = mods.iter_mut().find(|m| m.filename == filename) else {
            return Err(RuntimeError::InvalidInput(format!(
                "Unknown local mod: {filename}"
            )));
        };
        if entry.enabled == enabled {
            return Ok(mods);
        }
        let source = mod_path(game_dir, filename, entry.enabled)?;
        let destination = mod_path(game_dir, filename, enabled)?;
        check_physical_ancestry(game_dir, &source, true)?;
        check_physical_ancestry(game_dir, &destination, true)?;
        if !source.exists() {
            return Err(RuntimeError::ModPolicy(format!(
                "{filename} is missing from the mods folder."
            )));
        }
        if destination.exists() {
            return Err(RuntimeError::ModPolicy(format!(
                "Cannot toggle {filename}: destination already exists."
            )));
        }
        fs::rename(&source, &destination)?;
        entry.enabled = enabled;
        config.custom_client_mods = Some(mods.clone());
        Ok(mods)
    }

    pub fn remove(config: &mut LauncherConfig, filename: &str) -> Result<Vec<CustomClientMod>> {
        let game_dir = Path::new(&config.game_dir);
        let mods = config.custom_client_mods.clone().unwrap_or_default();
        let Some(entry) = mods.iter().find(|m| m.filename == filename) else {
            return Err(RuntimeError::InvalidInput(format!(
                "Unknown local mod: {filename}"
            )));
        };
        let target = mod_path(game_dir, filename, entry.enabled)?;
        check_physical_ancestry(game_dir, &target, true)?;
        let _ = fs::remove_file(&target);
        let updated: Vec<CustomClientMod> = mods
            .into_iter()
            .filter(|m| m.filename != filename)
            .collect();
        config.custom_client_mods = Some(updated.clone());
        Ok(updated)
    }

    pub fn set_official_enabled(
        config: &mut LauncherConfig,
        mod_id: &str,
        enabled: bool,
    ) -> Vec<String> {
        let mut disabled: HashSet<String> = config
            .disabled_client_mods
            .clone()
            .unwrap_or_default()
            .into_iter()
            .collect();
        if enabled {
            disabled.remove(mod_id);
        } else {
            disabled.insert(mod_id.to_string());
        }
        let mut updated: Vec<String> = disabled.into_iter().collect();
        updated.sort();
        config.disabled_client_mods = Some(updated.clone());
        updated
    }
}

fn zip_pack_path(game_dir: &Path, folder: &str, filename: &str, singular: &str) -> Result<PathBuf> {
    let base = Path::new(filename)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if base != filename || !filename.to_ascii_lowercase().ends_with(".zip") {
        return Err(RuntimeError::InvalidInput(format!(
            "Invalid {singular} filename."
        )));
    }
    resolve_and_contain_path(game_dir, &format!("{folder}/{filename}"))
}

pub struct ShaderPackManager;

impl ShaderPackManager {
    pub fn list(config: &LauncherConfig) -> Vec<CustomShaderPack> {
        config.custom_shader_packs.clone().unwrap_or_default()
    }

    pub fn add(
        config: &mut LauncherConfig,
        source_paths: &[PathBuf],
    ) -> Result<Vec<CustomShaderPack>> {
        let game_dir = Path::new(&config.game_dir);
        let pack_dir = resolve_and_contain_path(game_dir, "shaderpacks")?;
        fs::create_dir_all(&pack_dir)?;
        check_physical_ancestry(game_dir, &pack_dir, true)?;

        let mut packs = config.custom_shader_packs.clone().unwrap_or_default();
        let mut selected = Vec::with_capacity(source_paths.len());

        for src in source_paths {
            assert_importable_file(src, ".zip", "shader packs", "shader pack", "Shader pack")?;
            assert_zip_header(src, "shader pack")?;
            let filename = src
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| {
                    RuntimeError::InvalidInput("Invalid shader pack filename".to_string())
                })?
                .to_string();
            let existing = packs
                .iter()
                .any(|p| p.filename.eq_ignore_ascii_case(&filename));
            let dest = zip_pack_path(game_dir, "shaderpacks", &filename, "shader pack")?;
            check_physical_ancestry(game_dir, &dest, true)?;
            let existed = dest.exists();
            if existed {
                let meta = fs::symlink_metadata(&dest)?;
                if is_special_file(&meta) {
                    return Err(RuntimeError::PathContainment(format!(
                        "Cannot overwrite symbolic link or special file at destination shader pack: {filename}"
                    )));
                }
                if !existing && src != &dest {
                    return Err(RuntimeError::InvalidInput(format!(
                        "{filename} already exists in the shaderpacks folder and is not a launcher-managed local shader pack."
                    )));
                }
            }
            selected.push((src.clone(), filename, dest, existed));
        }

        let mut created = Vec::new();
        let res = (|| -> Result<()> {
            for (src, filename, dest, existed) in &selected {
                if !existed {
                    created.push(dest.clone());
                }
                promote_import(
                    src,
                    &pack_dir,
                    dest,
                    filename,
                    ".zip",
                    ".shader-backup",
                    "shader pack",
                )?;
            }
            for (_, filename, dest, _) in &selected {
                let size = fs::metadata(dest)?.len();
                if let Some(existing) = packs
                    .iter_mut()
                    .find(|p| p.filename.eq_ignore_ascii_case(filename))
                {
                    existing.filename = filename.clone();
                    existing.added_at = current_iso8601_utc();
                    existing.size = size;
                } else {
                    packs.push(CustomShaderPack {
                        filename: filename.clone(),
                        added_at: current_iso8601_utc(),
                        size,
                    });
                }
            }
            config.custom_shader_packs = Some(packs.clone());
            Ok(())
        })();

        if let Err(e) = res {
            for target in created {
                let _ = fs::remove_file(target);
            }
            return Err(e);
        }
        Ok(packs)
    }

    pub fn remove(config: &mut LauncherConfig, filename: &str) -> Result<Vec<CustomShaderPack>> {
        let game_dir = Path::new(&config.game_dir);
        let packs = config.custom_shader_packs.clone().unwrap_or_default();
        if !packs.iter().any(|p| p.filename == filename) {
            return Err(RuntimeError::InvalidInput(format!(
                "Unknown local shader pack: {filename}"
            )));
        }
        let target = zip_pack_path(game_dir, "shaderpacks", filename, "shader pack")?;
        check_physical_ancestry(game_dir, &target, true)?;
        let _ = fs::remove_file(&target);
        let updated: Vec<CustomShaderPack> = packs
            .into_iter()
            .filter(|p| p.filename != filename)
            .collect();
        config.custom_shader_packs = Some(updated.clone());
        Ok(updated)
    }
}

fn read_json_value(path: &Path) -> Option<Value> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn read_server_resource_packs(game_dir: &Path) -> Vec<(String, String)> {
    let Some(release) = read_json_value(&game_dir.join(".lampas").join("release.json")) else {
        return Vec::new();
    };
    let Some(list) = release
        .get("launch")
        .and_then(|l| l.get("requiredResourcePacks"))
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in list {
        if let Some(filename) = item.get("filename").and_then(|v| v.as_str()) {
            let base = Path::new(filename)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if !filename.is_empty() && base == filename {
                let id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or(filename)
                    .to_string();
                out.push((id, filename.to_string()));
            }
        }
    }
    out
}

fn server_owned_resource_pack_names(game_dir: &Path) -> HashSet<String> {
    let mut names: HashSet<String> = read_server_resource_packs(game_dir)
        .into_iter()
        .map(|(_, f)| f.to_ascii_lowercase())
        .collect();
    if let Some(state) = read_json_value(&game_dir.join(".lampas").join("installation.json")) {
        if let Some(arr) = state.get("managedResourcePacks").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(s) = item.as_str() {
                    let stripped = s.strip_prefix("file/").unwrap_or(s);
                    if let Some(base) = Path::new(stripped).file_name().and_then(|n| n.to_str()) {
                        names.insert(base.to_ascii_lowercase());
                    }
                }
            }
        }
        if let Some(files) = state.get("files").and_then(|v| v.as_object()) {
            for rel in files.keys() {
                let norm = rel.replace('\\', "/");
                if norm.to_ascii_lowercase().starts_with("resourcepacks/")
                    && let Some(base) = norm.rsplit('/').next()
                {
                    names.insert(base.to_ascii_lowercase());
                }
            }
        }
    }
    names
}

pub struct ResourcePackManager;

impl ResourcePackManager {
    fn game_format(game_dir: &Path) -> Option<PackFormat> {
        let release = read_json_value(&game_dir.join(".lampas").join("release.json"))?;
        game_resource_pack_format(release.get("minecraft").and_then(|v| v.as_str()))
    }

    pub fn list(config: &LauncherConfig, message: Option<String>) -> ResourcePackListing {
        let game_dir = Path::new(&config.game_dir);
        let game_options_exist = game_dir.join("options.txt").exists();
        let selected = read_selected_resource_packs(game_dir).ok().flatten();
        let is_on = |filename: &str| {
            selected
                .as_ref()
                .is_some_and(|sel| is_resource_pack_selected(sel, filename))
        };
        let file_size = |filename: &str| -> Option<u64> {
            let p = zip_pack_path(game_dir, "resourcepacks", filename, "resource pack").ok()?;
            let meta = fs::metadata(p).ok()?;
            meta.is_file().then_some(meta.len())
        };
        let game_fmt = Self::game_format(game_dir);
        let owned = server_owned_resource_pack_names(game_dir);

        let mut packs = Vec::new();
        for (id, filename) in read_server_resource_packs(game_dir) {
            let size = file_size(&filename);
            packs.push(ResourcePackEntry {
                filename: filename.clone(),
                source: ResourcePackSource::Pack,
                id: Some(id),
                enabled: is_on(&filename),
                installed: size.is_some(),
                size,
                compatibility: None,
            });
        }

        for pack in config.custom_resource_packs.as_deref().unwrap_or(&[]) {
            if owned.contains(&pack.filename.to_ascii_lowercase()) {
                continue;
            }
            let size = file_size(&pack.filename);
            let compat = if size.is_none() {
                ResourcePackCompatibility::Unknown
            } else if let Ok(p) =
                zip_pack_path(game_dir, "resourcepacks", &pack.filename, "resource pack")
            {
                resource_pack_compatibility(&p, game_fmt)
            } else {
                ResourcePackCompatibility::Unknown
            };
            packs.push(ResourcePackEntry {
                filename: pack.filename.clone(),
                source: ResourcePackSource::Custom,
                id: None,
                enabled: is_on(&pack.filename),
                installed: size.is_some(),
                size: size.or(Some(pack.size)),
                compatibility: Some(compat),
            });
        }

        ResourcePackListing {
            packs,
            options_readable: selected.is_some(),
            game_options_exist,
            message,
        }
    }

    pub fn add(
        config: &mut LauncherConfig,
        source_paths: &[PathBuf],
    ) -> Result<ResourcePackListing> {
        let game_dir = Path::new(&config.game_dir);
        let pack_dir = resolve_and_contain_path(game_dir, "resourcepacks")?;
        fs::create_dir_all(&pack_dir)?;
        check_physical_ancestry(game_dir, &pack_dir, true)?;

        let owned = server_owned_resource_pack_names(game_dir);
        let mut packs = config.custom_resource_packs.clone().unwrap_or_default();
        let mut selected = Vec::with_capacity(source_paths.len());

        for src in source_paths {
            assert_importable_file(
                src,
                ".zip",
                "resource packs",
                "resource pack",
                "Resource pack",
            )?;
            assert_zip_header(src, "resource pack")?;
            assert_resource_pack_archive(src)?;
            let filename = src
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| {
                    RuntimeError::InvalidInput("Invalid resource pack filename".to_string())
                })?
                .to_string();
            if owned.contains(&filename.to_ascii_lowercase()) {
                return Err(RuntimeError::InvalidInput(format!(
                    "{filename} has the same name as one of the server's resource packs. Rename it and try again."
                )));
            }
            let existing = packs
                .iter()
                .any(|p| p.filename.eq_ignore_ascii_case(&filename));
            let dest = zip_pack_path(game_dir, "resourcepacks", &filename, "resource pack")?;
            check_physical_ancestry(game_dir, &dest, true)?;
            let existed = dest.exists();
            if existed {
                let meta = fs::symlink_metadata(&dest)?;
                if is_special_file(&meta) {
                    return Err(RuntimeError::PathContainment(format!(
                        "Cannot overwrite symbolic link or special file at destination resource pack: {filename}"
                    )));
                }
                if !existing && src != &dest {
                    return Err(RuntimeError::InvalidInput(format!(
                        "{filename} already exists in the resourcepacks folder and is not a launcher-managed local resource pack."
                    )));
                }
            }
            selected.push((src.clone(), filename, dest, existed));
        }

        let mut created = Vec::new();
        let res = (|| -> Result<()> {
            for (src, filename, dest, existed) in &selected {
                if !existed {
                    created.push(dest.clone());
                }
                promote_import(
                    src,
                    &pack_dir,
                    dest,
                    filename,
                    ".zip",
                    ".resourcepack-backup",
                    "resource pack",
                )?;
            }
            for (_, filename, dest, _) in &selected {
                let size = fs::metadata(dest)?.len();
                if let Some(existing) = packs
                    .iter_mut()
                    .find(|p| p.filename.eq_ignore_ascii_case(filename))
                {
                    existing.filename = filename.clone();
                    existing.added_at = current_iso8601_utc();
                    existing.size = size;
                } else {
                    packs.push(CustomResourcePack {
                        filename: filename.clone(),
                        added_at: current_iso8601_utc(),
                        size,
                    });
                }
            }
            config.custom_resource_packs = Some(packs);
            Ok(())
        })();

        if let Err(e) = res {
            for target in created {
                let _ = fs::remove_file(target);
            }
            return Err(e);
        }

        let mut msg: Option<String> = None;
        let keep_on_top: Vec<String> = read_server_resource_packs(game_dir)
            .into_iter()
            .map(|(_, f)| f)
            .collect();
        let game_fmt = Self::game_format(game_dir);

        for (_, filename, dest, _) in &selected {
            let compat = resource_pack_compatibility(dest, game_fmt);
            let incompat = matches!(
                compat,
                ResourcePackCompatibility::Old | ResourcePackCompatibility::New
            );
            if let Err(e) =
                set_resource_pack_selected(game_dir, filename, true, &keep_on_top, incompat)
            {
                msg = Some(e.to_string());
            }
        }

        Ok(Self::list(config, msg))
    }

    pub fn set_enabled(
        config: &LauncherConfig,
        filename: &str,
        enabled: bool,
    ) -> Result<ResourcePackListing> {
        let game_dir = Path::new(&config.game_dir);
        let packs = config.custom_resource_packs.as_deref().unwrap_or(&[]);
        if !packs.iter().any(|p| p.filename == filename) {
            return Err(RuntimeError::InvalidInput(format!(
                "Unknown local resource pack: {filename}"
            )));
        }
        if server_owned_resource_pack_names(game_dir).contains(&filename.to_ascii_lowercase()) {
            return Err(RuntimeError::InvalidInput(format!(
                "{filename} is now one of the server's resource packs, so the launcher manages it."
            )));
        }
        let keep_on_top: Vec<String> = read_server_resource_packs(game_dir)
            .into_iter()
            .map(|(_, f)| f)
            .collect();
        let incompat = if enabled {
            let p = zip_pack_path(game_dir, "resourcepacks", filename, "resource pack")?;
            matches!(
                resource_pack_compatibility(&p, Self::game_format(game_dir)),
                ResourcePackCompatibility::Old | ResourcePackCompatibility::New
            )
        } else {
            false
        };
        set_resource_pack_selected(game_dir, filename, enabled, &keep_on_top, incompat)?;
        Ok(Self::list(config, None))
    }

    pub fn remove(config: &mut LauncherConfig, filename: &str) -> Result<ResourcePackListing> {
        let game_dir = Path::new(&config.game_dir);
        let packs = config.custom_resource_packs.clone().unwrap_or_default();
        if !packs.iter().any(|p| p.filename == filename) {
            return Err(RuntimeError::InvalidInput(format!(
                "Unknown local resource pack: {filename}"
            )));
        }
        if server_owned_resource_pack_names(game_dir).contains(&filename.to_ascii_lowercase()) {
            return Err(RuntimeError::InvalidInput(format!(
                "{filename} is now one of the server's resource packs, so the launcher manages it."
            )));
        }
        let target = zip_pack_path(game_dir, "resourcepacks", filename, "resource pack")?;
        check_physical_ancestry(game_dir, &target, true)?;
        let _ = fs::remove_file(&target);
        config.custom_resource_packs = Some(
            packs
                .into_iter()
                .filter(|p| p.filename != filename)
                .collect(),
        );
        let _ = set_resource_pack_selected(game_dir, filename, false, &[], false);
        Ok(Self::list(config, None))
    }
}
