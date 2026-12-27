use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use anyhow::{Result, bail};

use crate::types::{FolderStorageEntry, GameDirStorageReport};

use super::file_transfer::is_reparse_or_symlink;

pub const TOP_STORAGE_FOLDERS: usize = 5;
const MAX_WALK_DEPTH: usize = 64;

fn measure_tree_bytes(path: &Path, remaining_depth: usize) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if is_reparse_or_symlink(&meta) {
        return 0;
    }
    if meta.is_dir() {
        if remaining_depth == 0 {
            return 0;
        }
        let mut sum = 0u64;
        if let Ok(rd) = fs::read_dir(path) {
            for child in rd.flatten() {
                sum = sum.saturating_add(measure_tree_bytes(&child.path(), remaining_depth - 1));
            }
        }
        sum
    } else {
        meta.len()
    }
}

pub fn scan_game_dir_storage(game_dir: &Path) -> Result<GameDirStorageReport> {
    let game_dir_str = game_dir.to_string_lossy().to_string();
    let meta = match fs::symlink_metadata(game_dir) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Ok(GameDirStorageReport {
                game_dir: game_dir_str,
                exists: false,
                total_bytes: 0,
                top_folders: Vec::new(),
                other_bytes: 0,
                other_folder_count: 0,
                root_files_bytes: 0,
            });
        }
        Err(err) => return Err(err.into()),
    };

    if is_reparse_or_symlink(&meta) || !meta.is_dir() {
        bail!("Game folder is a symlink or not a directory");
    }

    let mut folders: Vec<FolderStorageEntry> = Vec::new();
    let mut root_files_bytes = 0u64;
    let mut total_bytes = 0u64;

    for entry in fs::read_dir(game_dir)? {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let Ok(child_meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_reparse_or_symlink(&child_meta) {
            continue;
        }
        if child_meta.is_dir() {
            let bytes = measure_tree_bytes(&path, MAX_WALK_DEPTH);
            total_bytes = total_bytes.saturating_add(bytes);
            if bytes > 0 {
                let name = entry.file_name().to_string_lossy().to_string();
                folders.push(FolderStorageEntry { name, bytes });
            }
        } else if child_meta.is_file() {
            let len = child_meta.len();
            root_files_bytes = root_files_bytes.saturating_add(len);
            total_bytes = total_bytes.saturating_add(len);
        }
    }

    folders.sort_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.name.cmp(&b.name))
    });

    let other_folder_count = folders.len().saturating_sub(TOP_STORAGE_FOLDERS);
    let top_folders: Vec<FolderStorageEntry> =
        folders.into_iter().take(TOP_STORAGE_FOLDERS).collect();
    let top_sum: u64 = top_folders
        .iter()
        .fold(0u64, |acc, e| acc.saturating_add(e.bytes));
    let other_bytes = total_bytes.saturating_sub(top_sum);

    Ok(GameDirStorageReport {
        game_dir: game_dir_str,
        exists: true,
        total_bytes,
        top_folders,
        other_bytes,
        other_folder_count,
        root_files_bytes,
    })
}

pub fn resolve_safe_game_subfolder(game_dir: &Path, folder_name: &str) -> Result<PathBuf> {
    if folder_name.is_empty()
        || folder_name == "."
        || folder_name == ".."
        || folder_name.contains(['/', '\\', ':', '\0'])
        || folder_name.chars().any(|c| c.is_control())
    {
        bail!("Invalid subfolder name");
    }

    let mut comps = Path::new(folder_name).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => {}
        _ => bail!("Invalid subfolder name"),
    }

    let root_meta = fs::symlink_metadata(game_dir)?;
    if is_reparse_or_symlink(&root_meta) || !root_meta.is_dir() {
        bail!("Game folder is a symlink or not a directory");
    }

    let target = game_dir.join(folder_name);
    let target_meta = fs::symlink_metadata(&target)?;
    if is_reparse_or_symlink(&target_meta) || !target_meta.is_dir() {
        bail!("Target folder is missing or is a symlink");
    }

    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_bytes(path: &Path, len: usize) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, vec![b'a'; len]).unwrap();
    }

    #[test]
    fn missing_dir_returns_exists_false_and_zero_totals() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("does-not-exist");
        let report = scan_game_dir_storage(&missing).unwrap();
        assert!(!report.exists);
        assert_eq!(report.total_bytes, 0);
        assert!(report.top_folders.is_empty());
        assert_eq!(report.other_bytes, 0);
        assert_eq!(report.other_folder_count, 0);
        assert_eq!(report.root_files_bytes, 0);
    }

    #[test]
    fn scans_top_five_sorted_and_aggregates_remaining_and_root_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        write_bytes(&root.join("replay_recordings").join("clip1.mcpr"), 5000);
        write_bytes(&root.join(".voxy").join("lod").join("region.db"), 3200);
        write_bytes(&root.join("chunksmith").join("cache.bin"), 2100);
        write_bytes(&root.join("runtime").join("java").join("bin.dat"), 1500);
        write_bytes(&root.join("mods").join("pack.jar"), 900);
        write_bytes(&root.join("assets").join("a.bin"), 400);
        write_bytes(&root.join("logs").join("latest.log"), 150);
        fs::create_dir_all(root.join("empty_folder")).unwrap();
        write_bytes(&root.join("options.txt"), 50);

        let report = scan_game_dir_storage(root).unwrap();
        assert!(report.exists);
        assert_eq!(
            report.total_bytes,
            5000 + 3200 + 2100 + 1500 + 900 + 400 + 150 + 50
        );
        assert_eq!(report.root_files_bytes, 50);
        assert_eq!(report.top_folders.len(), 5);
        assert_eq!(
            report.top_folders,
            vec![
                FolderStorageEntry {
                    name: "replay_recordings".into(),
                    bytes: 5000
                },
                FolderStorageEntry {
                    name: ".voxy".into(),
                    bytes: 3200
                },
                FolderStorageEntry {
                    name: "chunksmith".into(),
                    bytes: 2100
                },
                FolderStorageEntry {
                    name: "runtime".into(),
                    bytes: 1500
                },
                FolderStorageEntry {
                    name: "mods".into(),
                    bytes: 900
                },
            ]
        );
        assert_eq!(report.other_folder_count, 2);
        assert_eq!(report.other_bytes, 400 + 150 + 50);
    }

    #[test]
    fn empty_dir_reports_exists_true_and_empty_top_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let report = scan_game_dir_storage(tmp.path()).unwrap();
        assert!(report.exists);
        assert_eq!(report.total_bytes, 0);
        assert!(report.top_folders.is_empty());
        assert_eq!(report.other_bytes, 0);
        assert_eq!(report.other_folder_count, 0);
    }

    #[test]
    fn resolve_safe_game_subfolder_allows_valid_and_blocks_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join(".voxy")).unwrap();
        fs::create_dir_all(root.join("replay_recordings")).unwrap();
        write_bytes(&root.join("options.txt"), 10);

        assert_eq!(
            resolve_safe_game_subfolder(root, ".voxy").unwrap(),
            root.join(".voxy")
        );
        assert_eq!(
            resolve_safe_game_subfolder(root, "replay_recordings").unwrap(),
            root.join("replay_recordings")
        );

        for bad in [
            "",
            ".",
            "..",
            "../other",
            "..\\other",
            "a/b",
            "a\\b",
            "C:foo",
            "bad\0name",
            "bad\nname",
            "missing_dir",
            "options.txt",
        ] {
            assert!(
                resolve_safe_game_subfolder(root, bad).is_err(),
                "expected error for subfolder '{bad}'"
            );
        }
    }
}
