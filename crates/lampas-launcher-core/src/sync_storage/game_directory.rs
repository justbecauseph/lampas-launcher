use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::platform_win;
use crate::types::{
    DirectoryMovePhase, DirectoryMoveProgress, DirectoryMoveResult, DirectoryValidationResult,
};

use super::file_transfer::{is_reparse_or_symlink, run_bounded_pool, write_atomic_file};
use super::sync_engine::now_utc_iso;

pub const STAGING_MARKER_FILENAME: &str = ".lampas_staging_marker.json";
pub const MOVE_RECEIPT_FILENAME: &str = ".lampas_move_receipt.json";
pub const MOVE_JOURNAL_FILENAME: &str = "directory-move.json";
pub const RECOVERY_HOLD_FILENAME: &str = "recovery-hold.json";

const COPY_CONCURRENCY: usize = 6;
const VERIFY_CONCURRENCY: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JournalPhase {
    Preparing,
    Renaming,
    Copying,
    Verifying,
    Finalizing,
    Cleaning,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryMoveJournal {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    pub operation_id: String,
    pub source: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staging: Option<String>,
    pub phase: JournalPhase,
    #[serde(default)]
    pub staging_verified: bool,
    pub started_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagingMarker {
    pub version: u32,
    pub operation_id: String,
    pub source: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveReceipt {
    pub version: u32,
    pub operation_id: String,
    pub source: String,
    pub target: String,
    pub file_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryHold {
    pub reason: String,
    pub quarantined_journal: String,
    pub recorded_at: String,
}

#[derive(Debug, Clone)]
struct ScannedFile {
    rel_path: String,
    size: u64,
    mtime_ms: f64,
}

#[derive(Debug, Clone)]
struct DirInventory {
    files: Vec<ScannedFile>,
    empty_dirs: Vec<String>,
    total_bytes: u64,
}

fn normalize_path_key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let trimmed = s.trim_end_matches('/');
    if cfg!(windows) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

fn mtime_ms(meta: &fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

fn is_cross_device_error(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::CrossesDevices {
        return true;
    }
    match err.raw_os_error() {
        Some(17) => true,      // EXDEV (Windows ERROR_NOT_SAME_DEVICE is 17 too!)
        Some(18 | 95) => true, // EXDEV/ENOTSUP/EOPNOTSUPP
        _ => false,
    }
}

fn scan_directory(root: &Path) -> Result<DirInventory> {
    let mut files = Vec::new();
    let mut empty_dirs = Vec::new();
    let mut total_bytes = 0u64;

    fn walk(
        base: &Path,
        dir: &Path,
        files: &mut Vec<ScannedFile>,
        empty_dirs: &mut Vec<String>,
        total_bytes: &mut u64,
    ) -> Result<()> {
        let mut entry_count = 0usize;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            entry_count += 1;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name == STAGING_MARKER_FILENAME || name == MOVE_RECEIPT_FILENAME {
                continue;
            }
            let meta = fs::symlink_metadata(&path)?;
            if is_reparse_or_symlink(&meta) {
                bail!("Move blocked: symlink or junction at '{}'", path.display());
            }
            let rel = path
                .strip_prefix(base)?
                .to_string_lossy()
                .replace('\\', "/");
            if meta.is_dir() {
                walk(base, &path, files, empty_dirs, total_bytes)?;
            } else if meta.is_file() {
                let sz = meta.len();
                *total_bytes = total_bytes.saturating_add(sz);
                files.push(ScannedFile {
                    rel_path: rel,
                    size: sz,
                    mtime_ms: mtime_ms(&meta),
                });
            } else {
                bail!(
                    "Move blocked: unsupported special file at '{}'",
                    path.display()
                );
            }
        }
        if entry_count == 0 && dir != base {
            let rel = dir.strip_prefix(base)?.to_string_lossy().replace('\\', "/");
            empty_dirs.push(rel);
        }
        Ok(())
    }

    walk(root, root, &mut files, &mut empty_dirs, &mut total_bytes)?;
    files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    empty_dirs.sort();
    Ok(DirInventory {
        files,
        empty_dirs,
        total_bytes,
    })
}

fn stream_copy_and_hash(src: &Path, dst: &Path) -> Result<(u64, String)> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let src_meta = fs::symlink_metadata(src)?;
    if is_reparse_or_symlink(&src_meta) || !src_meta.is_file() {
        bail!("Refusing non-regular file '{}'", src.display());
    }

    let mut in_f = File::open(src)?;
    let mut out_f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)?;

    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = in_f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        out_f.write_all(&buf[..n])?;
        total = total.saturating_add(n as u64);
    }
    out_f.sync_all()?;
    if let Ok(mtime) = src_meta.modified() {
        let _ = out_f.set_modified(mtime);
    }
    drop(out_f);
    Ok((total, bytes_to_lower_hex(&hasher.finalize())))
}

fn bytes_to_lower_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

fn compute_file_sha256(path: &Path) -> Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(bytes_to_lower_hex(&hasher.finalize()))
}

fn rename_with_lock_retry(from: &Path, to: &Path) -> Result<()> {
    let delays = [50u64, 100, 200];
    let mut last_err = None;
    for attempt in 0..=delays.len() {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => {
                let retryable = e.kind() == std::io::ErrorKind::PermissionDenied
                    || matches!(e.raw_os_error(), Some(5 | 32 | 33));
                last_err = Some(e);
                if !retryable || attempt == delays.len() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(delays[attempt]));
            }
        }
    }
    Err(last_err.unwrap().into())
}

fn check_source_drift(source: &Path, baseline: &DirInventory) -> Result<()> {
    let current = scan_directory(source)?;
    if current.files.len() != baseline.files.len()
        || current.total_bytes != baseline.total_bytes
        || current.empty_dirs != baseline.empty_dirs
    {
        bail!("Source directory changed during move (file/dir count or total bytes drifted)");
    }
    for (a, b) in baseline.files.iter().zip(current.files.iter()) {
        if a.rel_path != b.rel_path || a.size != b.size || (a.mtime_ms - b.mtime_ms).abs() >= 1.0 {
            bail!("Source file '{}' changed during move", a.rel_path);
        }
    }
    Ok(())
}

pub struct GameDirectoryManager;

impl GameDirectoryManager {
    pub fn journal_path(user_data_dir: &Path) -> PathBuf {
        user_data_dir.join(MOVE_JOURNAL_FILENAME)
    }

    pub fn recovery_hold_path(user_data_dir: &Path) -> PathBuf {
        user_data_dir.join(RECOVERY_HOLD_FILENAME)
    }

    pub fn validate_target(
        target: &Path,
        current_source: Option<&Path>,
        is_store_build: bool,
    ) -> DirectoryValidationResult {
        let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
        let localappdata = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let pkg_cache = if is_store_build {
            platform_win::get_store_package_cache_dir()
        } else {
            None
        };
        Self::validate_target_with_roots(
            target,
            current_source,
            is_store_build,
            appdata.as_deref(),
            localappdata.as_deref(),
            pkg_cache.as_deref(),
        )
    }

    fn validate_target_with_roots(
        target: &Path,
        current_source: Option<&Path>,
        is_store_build: bool,
        appdata: Option<&Path>,
        localappdata: Option<&Path>,
        pkg_cache: Option<&Path>,
    ) -> DirectoryValidationResult {
        if target.as_os_str().is_empty() || !target.is_absolute() {
            return DirectoryValidationResult {
                valid: false,
                reason: Some("Target path must be an absolute path".to_string()),
            };
        }
        if target.parent().is_none() {
            return DirectoryValidationResult {
                valid: false,
                reason: Some("Cannot use a drive root as the game folder".to_string()),
            };
        }
        let t_key = normalize_path_key(target);
        if let Some(current_source) = current_source {
            let s_key = normalize_path_key(current_source);
            if t_key == s_key {
                return DirectoryValidationResult {
                    valid: false,
                    reason: Some("Target folder is already the active game folder".to_string()),
                };
            }
            if t_key.starts_with(&format!("{s_key}/")) || s_key.starts_with(&format!("{t_key}/")) {
                return DirectoryValidationResult {
                    valid: false,
                    reason: Some("Target and source folders cannot overlap".to_string()),
                };
            }
        }

        if is_store_build {
            let in_pkg = pkg_cache.and_then(|c| c.parent()).is_some_and(|pkg_root| {
                let p_key = normalize_path_key(pkg_root);
                t_key == p_key || t_key.starts_with(&format!("{p_key}/"))
            });
            if !in_pkg {
                for root in [appdata, localappdata].into_iter().flatten() {
                    let r_key = normalize_path_key(root);
                    if t_key == r_key {
                        return DirectoryValidationResult {
                            valid: false,
                            reason: Some(
                                "Microsoft Store builds cannot use AppData as the game folder"
                                    .to_string(),
                            ),
                        };
                    }
                    if t_key.starts_with(&format!("{r_key}/")) {
                        if current_source.is_some() {
                            return DirectoryValidationResult {
                                valid: false,
                                reason: Some(
                                    "Microsoft Store builds cannot move the game folder into AppData"
                                        .to_string(),
                                ),
                            };
                        }
                        let redirected = platform_win::get_store_redirected_path_with(
                            target,
                            pkg_cache,
                            appdata,
                            localappdata,
                        );
                        if !target.exists() || redirected.is_some_and(|r| r.exists()) {
                            return DirectoryValidationResult {
                                valid: false,
                                reason: Some(
                                    "This folder is inside AppData. Windows keeps new folders there private to the Store launcher, so Minecraft can't use them. Choose a folder outside AppData, for example on another drive."
                                        .to_string(),
                                ),
                            };
                        }
                    }
                }
            }
        }

        if let Ok(meta) = fs::symlink_metadata(target) {
            if is_reparse_or_symlink(&meta) {
                return DirectoryValidationResult {
                    valid: false,
                    reason: Some("Target path cannot be a symlink or junction".to_string()),
                };
            }
            if !meta.is_dir() {
                return DirectoryValidationResult {
                    valid: false,
                    reason: Some("Target path exists and is not a directory".to_string()),
                };
            }
            if current_source.is_some() {
                match fs::read_dir(target) {
                    Ok(mut rd) => {
                        if rd.next().is_some() {
                            return DirectoryValidationResult {
                                valid: false,
                                reason: Some("Target directory must be empty".to_string()),
                            };
                        }
                    }
                    Err(_) => {
                        return DirectoryValidationResult {
                            valid: false,
                            reason: Some("Could not read target directory".to_string()),
                        };
                    }
                }
            }
        }

        DirectoryValidationResult {
            valid: true,
            reason: None,
        }
    }

    pub async fn move_game_directory(
        user_data_dir: &Path,
        source: &Path,
        target: &Path,
        force_cross_drive_for_test: bool,
        progress_cb: Option<&(dyn Fn(DirectoryMoveProgress) + Send + Sync)>,
    ) -> Result<DirectoryMoveResult> {
        Self::move_game_directory_with_hook(
            user_data_dir,
            source,
            target,
            force_cross_drive_for_test,
            progress_cb,
            || Ok(()),
        )
        .await
    }

    pub async fn move_game_directory_with_hook<F>(
        user_data_dir: &Path,
        source: &Path,
        target: &Path,
        force_cross_drive_for_test: bool,
        progress_cb: Option<&(dyn Fn(DirectoryMoveProgress) + Send + Sync)>,
        on_before_cleanup: F,
    ) -> Result<DirectoryMoveResult>
    where
        F: FnOnce() -> Result<()>,
    {
        if Self::recovery_hold_path(user_data_dir).exists() {
            bail!("Directory move blocked by recovery-hold.json");
        }
        let is_store = platform_win::get_store_package_cache_dir().is_some();
        let val = Self::validate_target(target, Some(source), is_store);
        if !val.valid {
            bail!(
                "Invalid move target: {}",
                val.reason.unwrap_or_else(|| "unknown".to_string())
            );
        }

        if !source.exists() {
            fs::create_dir_all(target)?;
            on_before_cleanup()?;
            if let Some(cb) = progress_cb {
                cb(DirectoryMoveProgress {
                    phase: DirectoryMovePhase::Complete,
                    files_completed: 0,
                    total_files: 0,
                    bytes_completed: 0,
                    total_bytes: 0,
                    current_file: None,
                    percent: 100.0,
                });
            }
            return Ok(DirectoryMoveResult {
                success: true,
                game_dir: target.to_string_lossy().to_string(),
                previous_game_dir: source.to_string_lossy().to_string(),
                error: None,
            });
        }

        let op_id = format!(
            "move-{}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
            rand::rng().random::<u32>()
        );

        let journal_path = Self::journal_path(user_data_dir);
        let mut journal = DirectoryMoveJournal {
            version: Some(2),
            operation_id: op_id.clone(),
            source: source.to_string_lossy().to_string(),
            target: target.to_string_lossy().to_string(),
            staging: None,
            phase: JournalPhase::Preparing,
            staging_verified: false,
            started_at: now_utc_iso(),
        };
        write_atomic_file(&journal_path, &serde_json::to_vec_pretty(&journal)?)?;

        if let Some(cb) = progress_cb {
            cb(DirectoryMoveProgress {
                phase: DirectoryMovePhase::Preparing,
                files_completed: 0,
                total_files: 0,
                bytes_completed: 0,
                total_bytes: 0,
                current_file: None,
                percent: 0.0,
            });
        }

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }

        // Phase: Renaming (fast same-FS path)
        journal.phase = JournalPhase::Renaming;
        write_atomic_file(&journal_path, &serde_json::to_vec_pretty(&journal)?)?;

        if !force_cross_drive_for_test {
            // Remove empty target dir if it exists
            if target.exists() {
                let _ = fs::remove_dir(target);
            }
            match rename_with_lock_retry(source, target) {
                Ok(()) => {
                    on_before_cleanup()?;
                    let _ = fs::remove_file(&journal_path);
                    return Ok(DirectoryMoveResult {
                        success: true,
                        game_dir: target.to_string_lossy().to_string(),
                        previous_game_dir: source.to_string_lossy().to_string(),
                        error: None,
                    });
                }
                Err(e) => {
                    let is_exdev = e
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(is_cross_device_error);
                    if !is_exdev {
                        let _ = fs::remove_file(&journal_path);
                        return Err(e);
                    }
                }
            }
        }

        // Cross-drive staged copy
        let source_scan = source.to_path_buf();
        let baseline = tokio::task::spawn_blocking(move || scan_directory(&source_scan))
            .await
            .context("source scan join")??;
        let total_files = baseline.files.len() as u64;
        let total_bytes = baseline.total_bytes;

        if let Some(cb) = progress_cb {
            cb(DirectoryMoveProgress {
                phase: DirectoryMovePhase::Preparing,
                files_completed: 0,
                total_files,
                bytes_completed: 0,
                total_bytes,
                current_file: None,
                percent: 0.0,
            });
        }

        let target_parent = target
            .parent()
            .ok_or_else(|| anyhow::anyhow!("target has no parent"))?;
        let staging = target_parent.join(format!(".lampas-moving-{op_id}"));
        let staging_init = staging.clone();
        let marker = StagingMarker {
            version: 2,
            operation_id: op_id.clone(),
            source: journal.source.clone(),
            target: journal.target.clone(),
        };
        let empty_dirs = baseline.empty_dirs.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            fs::create_dir_all(&staging_init)?;
            write_atomic_file(
                &staging_init.join(STAGING_MARKER_FILENAME),
                &serde_json::to_vec_pretty(&marker)?,
            )?;
            for ed in &empty_dirs {
                fs::create_dir_all(staging_init.join(ed))?;
            }
            Ok(())
        })
        .await
        .context("staging init join")??;

        journal.staging = Some(staging.to_string_lossy().to_string());
        journal.phase = JournalPhase::Copying;
        write_atomic_file(&journal_path, &serde_json::to_vec_pretty(&journal)?)?;

        if let Some(cb) = progress_cb {
            cb(DirectoryMoveProgress {
                phase: DirectoryMovePhase::Moving,
                files_completed: 0,
                total_files,
                bytes_completed: 0,
                total_bytes,
                current_file: baseline.files.first().map(|f| f.rel_path.clone()),
                percent: 0.0,
            });
        }

        let copy_items: Vec<(PathBuf, PathBuf, String)> = baseline
            .files
            .iter()
            .map(|f| {
                (
                    source.join(&f.rel_path),
                    staging.join(&f.rel_path),
                    f.rel_path.clone(),
                )
            })
            .collect();

        let copy_state = Arc::new(Mutex::new((0u64, 0u64, Instant::now())));
        let (copy_tx, mut copy_rx) =
            tokio::sync::mpsc::unbounded_channel::<DirectoryMoveProgress>();
        let (copied_res, _) = tokio::join!(
            run_bounded_pool(copy_items, COPY_CONCURRENCY, move |(src_p, dst_p, rel)| {
                let copy_state = Arc::clone(&copy_state);
                let copy_tx = copy_tx.clone();
                async move {
                    let (sz, sha) =
                        tokio::task::spawn_blocking(move || stream_copy_and_hash(&src_p, &dst_p))
                            .await
                            .context("copy task join")??;
                    if let Ok(mut st) = copy_state.lock() {
                        st.0 += 1;
                        st.1 += sz;
                        let files_done = st.0;
                        let bytes_done = st.1;
                        if files_done == total_files || st.2.elapsed() >= Duration::from_millis(40)
                        {
                            st.2 = Instant::now();
                            let ratio = if total_bytes > 0 {
                                (bytes_done as f64) / (total_bytes as f64)
                            } else if total_files > 0 {
                                (files_done as f64) / (total_files as f64)
                            } else {
                                1.0
                            };
                            let _ = copy_tx.send(DirectoryMoveProgress {
                                phase: DirectoryMovePhase::Moving,
                                files_completed: files_done,
                                total_files,
                                bytes_completed: bytes_done,
                                total_bytes,
                                current_file: Some(rel.clone()),
                                percent: (ratio * 80.0).clamp(0.0, 80.0),
                            });
                        }
                    }
                    Ok::<_, anyhow::Error>((rel, sz, sha))
                }
            }),
            async {
                while let Some(p) = copy_rx.recv().await {
                    if let Some(cb) = progress_cb {
                        cb(p);
                    }
                }
            }
        );
        let copied = copied_res?;

        if let Some(cb) = progress_cb {
            cb(DirectoryMoveProgress {
                phase: DirectoryMovePhase::Verifying,
                files_completed: 0,
                total_files,
                bytes_completed: total_bytes,
                total_bytes,
                current_file: None,
                percent: 80.0,
            });
        }

        // Phase: Verifying (4-stream readback)
        journal.phase = JournalPhase::Verifying;
        write_atomic_file(&journal_path, &serde_json::to_vec_pretty(&journal)?)?;

        let expected_hashes: HashMap<String, String> =
            copied.into_iter().map(|(rel, _, sha)| (rel, sha)).collect();
        let staging_for_scan = staging.clone();
        let staging_scan = tokio::task::spawn_blocking(move || scan_directory(&staging_for_scan))
            .await
            .context("staging scan join")??;
        if staging_scan.files.len() != baseline.files.len()
            || staging_scan.empty_dirs.len() != baseline.empty_dirs.len()
        {
            bail!("Staging verification failed: file or empty-directory count mismatch");
        }

        let verify_items: Vec<(PathBuf, String, String)> = staging_scan
            .files
            .iter()
            .map(|f| {
                let exp = expected_hashes
                    .get(&f.rel_path)
                    .cloned()
                    .unwrap_or_default();
                (staging.join(&f.rel_path), f.rel_path.clone(), exp)
            })
            .collect();

        let verify_state = Arc::new(Mutex::new((0u64, Instant::now())));
        let (verify_tx, mut verify_rx) =
            tokio::sync::mpsc::unbounded_channel::<DirectoryMoveProgress>();
        let (verify_res, _) = tokio::join!(
            run_bounded_pool(verify_items, VERIFY_CONCURRENCY, move |(p, rel, exp)| {
                let verify_state = Arc::clone(&verify_state);
                let verify_tx = verify_tx.clone();
                async move {
                    let rel_for_cb = rel.clone();
                    let actual = tokio::task::spawn_blocking(move || compute_file_sha256(&p))
                        .await
                        .context("verify task join")??;
                    if actual != exp {
                        bail!("Staging readback hash mismatch for '{rel}'");
                    }
                    if let Ok(mut st) = verify_state.lock() {
                        st.0 += 1;
                        let files_done = st.0;
                        if files_done == total_files || st.1.elapsed() >= Duration::from_millis(40)
                        {
                            st.1 = Instant::now();
                            let ratio = if total_files > 0 {
                                (files_done as f64) / (total_files as f64)
                            } else {
                                1.0
                            };
                            let _ = verify_tx.send(DirectoryMoveProgress {
                                phase: DirectoryMovePhase::Verifying,
                                files_completed: files_done,
                                total_files,
                                bytes_completed: total_bytes,
                                total_bytes,
                                current_file: Some(rel_for_cb),
                                percent: (80.0 + ratio * 18.0).clamp(80.0, 98.0),
                            });
                        }
                    }
                    Ok::<_, anyhow::Error>(())
                }
            }),
            async {
                while let Some(p) = verify_rx.recv().await {
                    if let Some(cb) = progress_cb {
                        cb(p);
                    }
                }
            }
        );
        verify_res?;

        // Pre-promotion source drift check
        check_source_drift(source, &baseline)?;

        // Write move receipt & transition to Finalizing
        let receipt = MoveReceipt {
            version: 2,
            operation_id: op_id.clone(),
            source: journal.source.clone(),
            target: journal.target.clone(),
            file_count: baseline.files.len(),
            total_bytes: baseline.total_bytes,
        };
        write_atomic_file(
            &staging.join(MOVE_RECEIPT_FILENAME),
            &serde_json::to_vec_pretty(&receipt)?,
        )?;

        journal.phase = JournalPhase::Finalizing;
        journal.staging_verified = true;
        write_atomic_file(&journal_path, &serde_json::to_vec_pretty(&journal)?)?;

        if target.exists() {
            fs::remove_dir(target)?;
        }
        if let Err(promote_err) = rename_with_lock_retry(&staging, target) {
            if !target.exists() {
                journal.phase = JournalPhase::Verifying;
                journal.staging_verified = false;
                let _ = write_atomic_file(&journal_path, &serde_json::to_vec_pretty(&journal)?);
            }
            return Err(promote_err);
        }

        // Phase: Cleaning
        journal.phase = JournalPhase::Cleaning;
        write_atomic_file(&journal_path, &serde_json::to_vec_pretty(&journal)?)?;

        on_before_cleanup()?;

        if let Some(cb) = progress_cb {
            cb(DirectoryMoveProgress {
                phase: DirectoryMovePhase::Cleaning,
                files_completed: total_files,
                total_files,
                bytes_completed: total_bytes,
                total_bytes,
                current_file: None,
                percent: 99.0,
            });
        }

        let _ = fs::remove_file(target.join(STAGING_MARKER_FILENAME));
        let _ = fs::remove_file(target.join(MOVE_RECEIPT_FILENAME));
        let source_to_remove = source.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || remove_real_dir(&source_to_remove)).await;
        let _ = fs::remove_file(&journal_path);

        if let Some(cb) = progress_cb {
            cb(DirectoryMoveProgress {
                phase: DirectoryMovePhase::Complete,
                files_completed: total_files,
                total_files,
                bytes_completed: total_bytes,
                total_bytes,
                current_file: None,
                percent: 100.0,
            });
        }

        Ok(DirectoryMoveResult {
            success: true,
            game_dir: target.to_string_lossy().to_string(),
            previous_game_dir: source.to_string_lossy().to_string(),
            error: None,
        })
    }

    fn quarantine_journal(user_data_dir: &Path, reason: &str) -> Result<()> {
        let journal_path = Self::journal_path(user_data_dir);
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let quarantined = user_data_dir.join(format!("{MOVE_JOURNAL_FILENAME}.quarantine.{ts}"));
        let hold = RecoveryHold {
            reason: reason.to_string(),
            quarantined_journal: quarantined.to_string_lossy().to_string(),
            recorded_at: now_utc_iso(),
        };
        // Write recovery-hold.json BEFORE renaming journal
        write_atomic_file(
            &Self::recovery_hold_path(user_data_dir),
            &serde_json::to_vec_pretty(&hold)?,
        )?;
        if journal_path.exists() {
            fs::rename(&journal_path, &quarantined)?;
        }
        Ok(())
    }

    pub fn recover_interrupted_move(user_data_dir: &Path) -> Result<Option<String>> {
        if Self::recovery_hold_path(user_data_dir).exists() {
            bail!("Startup recovery blocked by existing recovery-hold.json");
        }
        let journal_path = Self::journal_path(user_data_dir);
        if !journal_path.exists() {
            return Ok(None);
        }

        let raw = fs::read_to_string(&journal_path)?;
        let journal: DirectoryMoveJournal = match serde_json::from_str(&raw) {
            Ok(j) => j,
            Err(e) => {
                Self::quarantine_journal(user_data_dir, &format!("Invalid journal JSON: {e}"))?;
                bail!("Corrupt move journal quarantined: {e}");
            }
        };

        if !matches!(journal.version, None | Some(1) | Some(2))
            || journal.operation_id.trim().is_empty()
            || journal.source.trim().is_empty()
            || journal.target.trim().is_empty()
        {
            Self::quarantine_journal(user_data_dir, "Invalid move journal schema/fields")?;
            bail!("Invalid move journal quarantined");
        }

        let source = PathBuf::from(&journal.source);
        let target = PathBuf::from(&journal.target);
        if normalize_path_key(&source) == normalize_path_key(&target) {
            Self::quarantine_journal(user_data_dir, "Source and target are identical")?;
            bail!("Invalid move journal quarantined: overlapping paths");
        }
        if let Err(reason) = validate_journal_endpoint(&source, "source")
            .and_then(|()| validate_journal_endpoint(&target, "target"))
        {
            Self::quarantine_journal(user_data_dir, &format!("Unsafe move journal: {reason}"))?;
            bail!("Unsafe move journal quarantined: {reason}");
        }
        let s_key = normalize_path_key(&source);
        let t_key = normalize_path_key(&target);
        if s_key.starts_with(&format!("{t_key}/")) || t_key.starts_with(&format!("{s_key}/")) {
            Self::quarantine_journal(user_data_dir, "Source and target overlap")?;
            bail!("Invalid move journal quarantined: overlapping paths");
        }
        let staging_path: Option<PathBuf> = match &journal.staging {
            Some(st) => {
                let p = PathBuf::from(st);
                if let Err(reason) = validate_journal_staging(&p, &target) {
                    Self::quarantine_journal(
                        user_data_dir,
                        &format!("Unsafe move journal staging: {reason}"),
                    )?;
                    bail!("Unsafe move journal quarantined: {reason}");
                }
                // Only trust (delete or promote) staging that carries our marker.
                if staging_marker_matches(&p, &journal) {
                    Some(p)
                } else {
                    None
                }
            }
            None => None,
        };

        match journal.phase {
            JournalPhase::Preparing
            | JournalPhase::Renaming
            | JournalPhase::Copying
            | JournalPhase::Verifying => {
                if let Some(st_path) = &staging_path {
                    let _ = remove_real_dir(st_path);
                }
                let _ = fs::remove_file(&journal_path);
                Ok(Some(journal.source))
            }
            JournalPhase::Finalizing => {
                if !journal.staging_verified {
                    if let Some(st_path) = &staging_path {
                        let _ = remove_real_dir(st_path);
                    }
                    let _ = fs::remove_file(&journal_path);
                    return Ok(Some(journal.source));
                }
                if !target.exists()
                    && let Some(st_path) = &staging_path
                    && st_path.exists()
                {
                    rename_with_lock_retry(st_path, &target)?;
                }
                if target.exists() {
                    if source.exists() {
                        verify_target_completeness(&source, &target)?;
                        remove_real_dir(&source)?;
                    }
                    let _ = fs::remove_file(target.join(STAGING_MARKER_FILENAME));
                    let _ = fs::remove_file(target.join(MOVE_RECEIPT_FILENAME));
                    let _ = fs::remove_file(&journal_path);
                    return Ok(Some(journal.target));
                }
                Self::quarantine_journal(
                    user_data_dir,
                    "Finalizing phase missing both target and staging",
                )?;
                bail!("Finalizing recovery failed; journal quarantined");
            }
            JournalPhase::Cleaning => {
                if target.exists() && target.join(".lampas").exists() {
                    if source.exists() {
                        if !source.join(".lampas").exists() {
                            Self::quarantine_journal(
                                user_data_dir,
                                "Cleaning phase source directory is missing .lampas",
                            )?;
                            bail!("Cleaning recovery failed; journal quarantined");
                        }
                        let _ = remove_real_dir(&source);
                    }
                    let _ = fs::remove_file(&journal_path);
                    return Ok(Some(journal.target));
                }
                Self::quarantine_journal(user_data_dir, "Cleaning phase missing valid target")?;
                bail!("Cleaning recovery failed; journal quarantined");
            }
        }
    }
}

/// Removes a directory tree only when `path` itself is a real directory (never a symlink,
/// junction or file).
fn remove_real_dir(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if is_reparse_or_symlink(&meta) || !meta.is_dir() {
        return Err(std::io::Error::other(format!(
            "refusing to remove non-directory or link '{}'",
            path.display()
        )));
    }
    fs::remove_dir_all(path)
}

fn trim_sep_key(p: &Path) -> String {
    normalize_path_key(p)
}

fn home_dir_key() -> Option<String> {
    let raw = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .filter(|v| !v.is_empty())?;
    let p = PathBuf::from(raw);
    let canon = fs::canonicalize(&p).unwrap_or(p);
    let key = trim_sep_key(&canon);
    Some(key.strip_prefix("//?/").map(str::to_string).unwrap_or(key))
}

fn journal_path_key(p: &Path) -> String {
    let canon = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let key = trim_sep_key(&canon);
    key.strip_prefix("//?/").map(str::to_string).unwrap_or(key)
}

fn validate_journal_endpoint(p: &Path, label: &str) -> std::result::Result<(), String> {
    if !p.is_absolute() {
        return Err(format!("{label} path is not absolute"));
    }
    if p.parent().is_none() {
        return Err(format!("{label} path is a filesystem root"));
    }
    if p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!("{label} path contains '..'"));
    }
    if let Some(home) = home_dir_key() {
        let key = journal_path_key(p);
        if key == home || home.starts_with(&format!("{key}/")) {
            return Err(format!("{label} path is or contains the home directory"));
        }
    }
    match fs::symlink_metadata(p) {
        Ok(meta) => {
            if is_reparse_or_symlink(&meta) {
                return Err(format!("{label} path is a symlink or junction"));
            }
            if !meta.is_dir() {
                return Err(format!("{label} path is not a directory"));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{label} path unreadable: {e}")),
    }
    Ok(())
}

fn validate_journal_staging(staging: &Path, target: &Path) -> std::result::Result<(), String> {
    if !staging.is_absolute() || staging.parent().is_none() {
        return Err("staging path is not an absolute non-root path".to_string());
    }
    if staging
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("staging path contains '..'".to_string());
    }
    let name_ok = staging
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with(".lampas-moving-") && n.len() > ".lampas-moving-".len());
    if !name_ok {
        return Err("staging directory name is not a .lampas-moving-* directory".to_string());
    }
    if let (Some(sp), Some(tp)) = (staging.parent(), target.parent())
        && normalize_path_key(sp) != normalize_path_key(tp)
    {
        return Err("staging is not a sibling of the target".to_string());
    }
    match fs::symlink_metadata(staging) {
        Ok(meta) => {
            if is_reparse_or_symlink(&meta) || !meta.is_dir() {
                return Err("staging path is a symlink, junction or not a directory".to_string());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("staging path unreadable: {e}")),
    }
    Ok(())
}

fn staging_marker_matches(staging: &Path, journal: &DirectoryMoveJournal) -> bool {
    let marker_path = staging.join(STAGING_MARKER_FILENAME);
    let Ok(meta) = fs::symlink_metadata(&marker_path) else {
        return false;
    };
    if is_reparse_or_symlink(&meta) || !meta.is_file() || meta.len() > 64 * 1024 {
        return false;
    }
    let Ok(raw) = fs::read_to_string(&marker_path) else {
        return false;
    };
    let Ok(marker) = serde_json::from_str::<StagingMarker>(&raw) else {
        return false;
    };
    marker.operation_id == journal.operation_id
        && marker.source == journal.source
        && marker.target == journal.target
}

fn verify_target_completeness(source: &Path, target: &Path) -> Result<()> {
    let src_inv = scan_directory(source)?;
    let tgt_inv = scan_directory(target)?;
    let tgt_map: BTreeMap<String, u64> = tgt_inv
        .files
        .iter()
        .map(|f| (f.rel_path.clone(), f.size))
        .collect();
    for f in &src_inv.files {
        let Some(&t_sz) = tgt_map.get(&f.rel_path) else {
            bail!(
                "Target missing '{}' during recovery verification",
                f.rel_path
            );
        };
        if t_sz != f.size {
            bail!("Target size mismatch for '{}' during recovery", f.rel_path);
        }
        let s_sha = compute_file_sha256(&source.join(&f.rel_path))?;
        let t_sha = compute_file_sha256(&target.join(&f.rel_path))?;
        if s_sha != t_sha {
            bail!(
                "Target SHA-256 mismatch for '{}' during recovery",
                f.rel_path
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_target_initial_setup_and_move_rules() {
        let root = tempfile::tempdir().unwrap();
        let appdata = root.path().join("Roaming");
        let localappdata = root.path().join("Local");
        let pkg_root = localappdata.join("Packages").join("59450PUP.Lampas");
        let pkg_cache = pkg_root.join("LocalCache");
        fs::create_dir_all(&appdata).unwrap();
        fs::create_dir_all(&pkg_cache).unwrap();

        // Fresh install accepts a non-existent default path, including Store LocalCache\.minecraft-lampas
        let store_default = pkg_cache.join(".minecraft-lampas");
        let res = GameDirectoryManager::validate_target_with_roots(
            &store_default,
            None,
            true,
            Some(&appdata),
            Some(&localappdata),
            Some(&pkg_cache),
        );
        assert!(res.valid, "unexpected reason: {:?}", res.reason);

        // Fresh install accepts a non-empty existing directory
        let existing_non_empty = root.path().join("existing-mc");
        fs::create_dir_all(&existing_non_empty).unwrap();
        fs::write(existing_non_empty.join("notes.txt"), b"keep").unwrap();
        let res = GameDirectoryManager::validate_target_with_roots(
            &existing_non_empty,
            None,
            false,
            Some(&appdata),
            Some(&localappdata),
            None,
        );
        assert!(res.valid, "unexpected reason: {:?}", res.reason);

        // Fresh install rejects empty, relative, drive/filesystem root, and regular files
        let empty = GameDirectoryManager::validate_target(Path::new(""), None, false);
        assert!(!empty.valid);
        let rel = GameDirectoryManager::validate_target(Path::new("relative/dir"), None, false);
        assert!(!rel.valid);
        #[cfg(windows)]
        let fs_root = Path::new(r"C:\");
        #[cfg(not(windows))]
        let fs_root = Path::new("/");
        let root_res = GameDirectoryManager::validate_target(fs_root, None, false);
        assert!(!root_res.valid);

        let file_target = root.path().join("not-a-dir.txt");
        fs::write(&file_target, b"file").unwrap();
        let file_res = GameDirectoryManager::validate_target(&file_target, None, false);
        assert!(!file_res.valid);

        // Store build fresh install rules
        let new_appdata_dir = appdata.join(".minecraft-lampas");
        let res = GameDirectoryManager::validate_target_with_roots(
            &new_appdata_dir,
            None,
            true,
            Some(&appdata),
            Some(&localappdata),
            Some(&pkg_cache),
        );
        assert!(!res.valid);

        let res_root_appdata = GameDirectoryManager::validate_target_with_roots(
            &appdata,
            None,
            true,
            Some(&appdata),
            Some(&localappdata),
            Some(&pkg_cache),
        );
        assert!(!res_root_appdata.valid);

        // Existing non-redirected folder under AppData can be adopted on initial setup
        fs::create_dir_all(&new_appdata_dir).unwrap();
        let res_adopt = GameDirectoryManager::validate_target_with_roots(
            &new_appdata_dir,
            None,
            true,
            Some(&appdata),
            Some(&localappdata),
            Some(&pkg_cache),
        );
        assert!(res_adopt.valid, "unexpected reason: {:?}", res_adopt.reason);

        // If a Store-redirected copy already exists in LocalCache\Roaming\..., reject adoption
        let redirected = pkg_cache.join("Roaming").join(".minecraft-lampas");
        fs::create_dir_all(&redirected).unwrap();
        let res_redirected = GameDirectoryManager::validate_target_with_roots(
            &new_appdata_dir,
            None,
            true,
            Some(&appdata),
            Some(&localappdata),
            Some(&pkg_cache),
        );
        assert!(!res_redirected.valid);

        // Sibling package prefix must not bypass AppData check (Packages\PFN-other)
        let sibling_pkg = localappdata
            .join("Packages")
            .join("59450PUP.Lampas-other")
            .join("LocalCache")
            .join(".minecraft-lampas");
        let res_sibling = GameDirectoryManager::validate_target_with_roots(
            &sibling_pkg,
            None,
            true,
            Some(&appdata),
            Some(&localappdata),
            Some(&pkg_cache),
        );
        assert!(!res_sibling.valid);

        // Move rules (current_source = Some)
        let source = root.path().join("active-game");
        fs::create_dir_all(&source).unwrap();

        let same = GameDirectoryManager::validate_target(&source, Some(&source), false);
        assert!(!same.valid);
        assert_eq!(
            same.reason.as_deref(),
            Some("Target folder is already the active game folder")
        );

        let child = source.join("sub");
        let overlap_child = GameDirectoryManager::validate_target(&child, Some(&source), false);
        assert!(!overlap_child.valid);
        let overlap_parent =
            GameDirectoryManager::validate_target(root.path(), Some(&source), false);
        assert!(!overlap_parent.valid);

        let non_empty_move =
            GameDirectoryManager::validate_target(&existing_non_empty, Some(&source), false);
        assert!(!non_empty_move.valid);
        assert_eq!(
            non_empty_move.reason.as_deref(),
            Some("Target directory must be empty")
        );

        let move_appdata = GameDirectoryManager::validate_target_with_roots(
            &new_appdata_dir,
            Some(&source),
            true,
            Some(&appdata),
            Some(&localappdata),
            Some(&pkg_cache),
        );
        assert!(!move_appdata.valid);
        assert_eq!(
            move_appdata.reason.as_deref(),
            Some("Microsoft Store builds cannot move the game folder into AppData")
        );
    }
}
