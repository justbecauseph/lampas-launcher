use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::types::GameFilesRemovalResultDto;

use super::file_transfer::is_reparse_or_symlink;

const LAUNCHER_MANAGED_TOP_LEVEL: &[&str] = &[
    ".lampas",
    "mods",
    "config",
    "resourcepacks",
    "shaderpacks",
    "libraries",
    "assets",
    "versions",
    "runtime",
    "natives",
    "logs",
    "crash-reports",
    "saves",
    "screenshots",
    "options.txt",
    "servers.dat",
    "usercache.json",
    "hotbar.nbt",
    "realms_persistence.json",
];

#[derive(Debug, Clone)]
pub struct RemovalPlan {
    pub game_dir: PathBuf,
    pub entries_to_remove: Vec<PathBuf>,
    pub preexisting_kept: usize,
    pub leftover_entry_names: Vec<String>,
}

pub fn measure_entry_bytes(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if is_reparse_or_symlink(&meta) {
        return 0;
    }
    if meta.is_dir() {
        let mut sum = 0u64;
        if let Ok(rd) = fs::read_dir(path) {
            for child in rd.flatten() {
                sum = sum.saturating_add(measure_entry_bytes(&child.path()));
            }
        }
        sum
    } else {
        meta.len()
    }
}

fn is_home_dir(p: &Path) -> bool {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    home.is_some_and(|h| {
        h.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy())
    })
}

fn remove_entry_safe(path: &Path) -> Result<(u64, u64)> {
    let meta = fs::symlink_metadata(path)?;
    if is_reparse_or_symlink(&meta) {
        // On Windows, NTFS directory junctions / dir symlinks may return EPERM/EISDIR on remove_file
        if fs::remove_file(path).is_err() {
            fs::remove_dir(path)?;
        }
        return Ok((0, 1));
    }
    if meta.is_dir() {
        let mut freed = 0u64;
        let mut removed = 0u64;
        for child in fs::read_dir(path)? {
            let child = child?;
            let (f, r) = remove_entry_safe(&child.path())?;
            freed = freed.saturating_add(f);
            removed = removed.saturating_add(r);
        }
        fs::remove_dir(path)?;
        Ok((freed, removed + 1))
    } else {
        let sz = meta.len();
        fs::remove_file(path)?;
        Ok((sz, 1))
    }
}

pub fn plan_game_files_removal(
    game_dir: &Path,
    preexisting_entries: &[String],
) -> Result<RemovalPlan> {
    if !game_dir.is_absolute() || game_dir.parent().is_none() || is_home_dir(game_dir) {
        bail!("Refusing to remove game files from unsafe path '{}'", game_dir.display());
    }
    let meta = fs::symlink_metadata(game_dir)?;
    if is_reparse_or_symlink(&meta) || !meta.is_dir() {
        bail!("Game folder is a symlink or not a directory");
    }
    if !game_dir.join(".lampas").exists() {
        bail!("Game folder does not contain a .lampas installation");
    }

    let preexisting: HashSet<String> = preexisting_entries
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let managed: HashSet<&str> = LAUNCHER_MANAGED_TOP_LEVEL.iter().copied().collect();

    let mut entries_to_remove = Vec::new();
    let mut preexisting_kept = 0usize;
    let mut leftover_entry_names = Vec::new();
    let mut lampas_entry: Option<PathBuf> = None;

    for entry in fs::read_dir(game_dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        let lower = name.to_ascii_lowercase();
        if preexisting.contains(&lower) {
            preexisting_kept += 1;
            leftover_entry_names.push(name);
            continue;
        }
        if !preexisting_entries.is_empty() && !managed.contains(lower.as_str()) {
            preexisting_kept += 1;
            leftover_entry_names.push(name);
            continue;
        }
        if lower == ".lampas" {
            lampas_entry = Some(entry.path());
        } else {
            entries_to_remove.push(entry.path());
        }
    }

    // Delete .lampas last
    if let Some(lp) = lampas_entry {
        entries_to_remove.push(lp);
    }
    leftover_entry_names.sort();

    Ok(RemovalPlan {
        game_dir: game_dir.to_path_buf(),
        entries_to_remove,
        preexisting_kept,
        leftover_entry_names,
    })
}

pub fn remove_game_files(
    game_dir: &Path,
    preexisting_entries: &[String],
) -> Result<GameFilesRemovalResultDto> {
    let plan = plan_game_files_removal(game_dir, preexisting_entries)?;
    let mut freed_bytes = 0u64;
    let mut removed_entries = 0u64;
    let mut failed_entries = Vec::new();

    for path in &plan.entries_to_remove {
        match remove_entry_safe(path) {
            Ok((f, r)) => {
                freed_bytes = freed_bytes.saturating_add(f);
                removed_entries = removed_entries.saturating_add(r);
            }
            Err(_) => {
                failed_entries.push(
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("entry")
                        .to_string(),
                );
            }
        }
    }

    let mut folder_removed = false;
    if failed_entries.is_empty() && plan.preexisting_kept == 0 {
        if fs::remove_dir(game_dir).is_ok() {
            folder_removed = true;
        }
    }

    Ok(GameFilesRemovalResultDto {
        cancelled: false,
        game_dir: game_dir.to_string_lossy().to_string(),
        freed_bytes,
        removed_entries,
        failed_entries,
        leftover_entries: plan.preexisting_kept as u64,
        folder_removed,
        settings_reset: false,
        settings_reset_skipped: None,
        sign_out_warning: None,
        no_sync_turned_off: None,
    })
}
