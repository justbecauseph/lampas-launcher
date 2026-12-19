use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::file_transfer::{is_reparse_or_symlink, write_atomic_file};

const SYNC_SAFETY_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum SyncBlockReason {
    Denial,
    Schema,
    Integrity,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SyncSafetyRecord {
    pub schema_version: u32,
    pub reason: SyncBlockReason,
    pub message: String,
    pub recorded_at: String,
}

static MEMORY_BLOCKS: LazyLock<Mutex<HashMap<String, SyncSafetyRecord>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub struct SyncSafety;

impl SyncSafety {
    pub fn file_path(game_dir: &Path) -> PathBuf {
        game_dir.join(".lampas").join("sync-safety.json")
    }

    fn key(game_dir: &Path) -> String {
        let s = game_dir.to_string_lossy().to_string();
        if cfg!(windows) {
            s.to_ascii_lowercase()
        } else {
            s
        }
    }

    pub fn record_block(
        game_dir: &Path,
        reason: SyncBlockReason,
        message: impl Into<String>,
        recorded_at: impl Into<String>,
    ) -> Result<()> {
        let record = SyncSafetyRecord {
            schema_version: SYNC_SAFETY_SCHEMA_VERSION,
            reason,
            message: message.into(),
            recorded_at: recorded_at.into(),
        };
        let key = Self::key(game_dir);
        if let Ok(mut guard) = MEMORY_BLOCKS.lock() {
            guard.insert(key, record.clone());
        }
        let path = Self::file_path(game_dir);
        let bytes = serde_json::to_vec_pretty(&record)?;
        write_atomic_file(&path, &bytes)?;
        Ok(())
    }

    pub fn get_block(game_dir: &Path) -> Option<SyncSafetyRecord> {
        const MAX_SAFETY_FILE_BYTES: u64 = 64 * 1024;
        let key = Self::key(game_dir);
        let cached = || MEMORY_BLOCKS.lock().ok().and_then(|g| g.get(&key).cloned());
        let path = Self::file_path(game_dir);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) => {
                if is_reparse_or_symlink(&meta)
                    || !meta.is_file()
                    || meta.len() > MAX_SAFETY_FILE_BYTES
                {
                    // Untrustworthy on-disk state: fall back to what this process recorded.
                    return cached();
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // The file is gone (cleared elsewhere): do not keep a stale block alive.
                if let Ok(mut guard) = MEMORY_BLOCKS.lock() {
                    guard.remove(&key);
                }
                return None;
            }
            Err(_) => return cached(),
        }
        let Some(rec) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<SyncSafetyRecord>(&raw).ok())
        else {
            return cached();
        };
        if rec.schema_version != SYNC_SAFETY_SCHEMA_VERSION {
            return None;
        }
        if let Ok(mut guard) = MEMORY_BLOCKS.lock() {
            guard.insert(key, rec.clone());
        }
        Some(rec)
    }

    pub fn has_integrity_block(game_dir: &Path) -> bool {
        Self::get_block(game_dir).is_some_and(|r| r.reason == SyncBlockReason::Integrity)
    }

    pub fn clear_block(game_dir: &Path) -> Result<()> {
        let key = Self::key(game_dir);
        if let Ok(mut guard) = MEMORY_BLOCKS.lock() {
            guard.remove(&key);
        }
        let path = Self::file_path(game_dir);
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}
