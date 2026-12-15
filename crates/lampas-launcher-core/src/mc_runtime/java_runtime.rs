use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use regex::Regex;
use serde_json::Value;
use tokio::process::Command;

use crate::types::{SyncProgress, SyncStatus};

use super::internal::{
    HashAlgorithm, JSON_LIMIT_BYTES, Result, RuntimeError, assert_subordinate_root,
    canonicalize_relative_path, check_physical_ancestry, download_verified, fetch_json_with_retry,
    hash_file, is_reparse_or_symlink, normalize_path_key, resolve_and_contain_path,
    run_bounded_pool, validate_digest_string,
};
use super::minecraft_bootstrap::VerificationMode;

const MAX_JAVA_MANIFEST_ENTRIES: usize = 100_000;
const MAX_JAVA_MANIFEST_PATH_BYTES: usize = 4096;
const MAX_JAVA_RUNTIME_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_JAVA_RUNTIME_OPERATION_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MOJANG_JAVA_ALL_URL: &str = "https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JavaEntryType {
    File,
    Directory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaRawDownload {
    pub url: String,
    pub sha1: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedJavaRuntimeManifestEntry {
    pub relative_path: String,
    pub entry_type: JavaEntryType,
    pub executable: bool,
    pub raw_download: Option<JavaRawDownload>,
}

pub fn validate_java_runtime_manifest(
    manifest: &Value,
) -> Result<Vec<ValidatedJavaRuntimeManifestEntry>> {
    let obj = manifest.as_object().ok_or_else(|| {
        RuntimeError::InvalidInput("Java runtime manifest must be an object.".to_string())
    })?;
    let files = obj
        .get("files")
        .and_then(|v| v.as_object())
        .ok_or_else(|| {
            RuntimeError::InvalidInput(
                "Java runtime manifest is missing a files object.".to_string(),
            )
        })?;

    if files.is_empty() || files.len() > MAX_JAVA_MANIFEST_ENTRIES {
        return Err(RuntimeError::InvalidInput(format!(
            "Java runtime manifest has an invalid file count ({}).",
            files.len()
        )));
    }

    let mut entries = Vec::with_capacity(files.len());
    let mut by_path: HashMap<String, usize> = HashMap::new();
    let mut link_keys: HashSet<String> = HashSet::new();
    let mut expected_runtime_bytes: u64 = 0;

    for (raw_path, raw_info) in files {
        if raw_path.len() > MAX_JAVA_MANIFEST_PATH_BYTES {
            return Err(RuntimeError::InvalidInput(format!(
                "Java runtime manifest path exceeds {MAX_JAVA_MANIFEST_PATH_BYTES} bytes."
            )));
        }
        let relative_path = canonicalize_relative_path(raw_path)?;
        let key = normalize_path_key(&relative_path)?;
        if by_path.contains_key(&key) || link_keys.contains(&key) {
            return Err(RuntimeError::InvalidInput(format!(
                "Java runtime manifest contains duplicate path '{relative_path}'."
            )));
        }
        let info = raw_info.as_object().ok_or_else(|| {
            RuntimeError::InvalidInput(format!(
                "Java runtime manifest entry '{relative_path}' is malformed."
            ))
        })?;
        let entry_type_str = info.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if entry_type_str == "link" {
            link_keys.insert(key);
            continue;
        }
        if entry_type_str == "directory" {
            let idx = entries.len();
            entries.push(ValidatedJavaRuntimeManifestEntry {
                relative_path,
                entry_type: JavaEntryType::Directory,
                executable: false,
                raw_download: None,
            });
            by_path.insert(key, idx);
            continue;
        }
        if entry_type_str != "file" {
            return Err(RuntimeError::InvalidInput(format!(
                "Java runtime manifest entry '{relative_path}' has an invalid type."
            )));
        }

        let raw = info
            .get("downloads")
            .and_then(|d| d.get("raw"))
            .and_then(|r| r.as_object())
            .ok_or_else(|| {
                RuntimeError::InvalidInput(format!(
                    "Java runtime file '{relative_path}' is missing its raw download metadata."
                ))
            })?;
        let raw_url = raw
            .get("url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                RuntimeError::InvalidInput(format!(
                    "Java runtime file '{relative_path}' is missing its download URL."
                ))
            })?;
        let parsed_url = url::Url::parse(raw_url).map_err(|e| {
            RuntimeError::InvalidInput(format!(
                "Java runtime file '{relative_path}' has an invalid download URL: {e}"
            ))
        })?;
        if parsed_url.scheme() != "http" && parsed_url.scheme() != "https" {
            return Err(RuntimeError::InvalidInput(format!(
                "Java runtime file '{relative_path}' URL must use HTTP or HTTPS."
            )));
        }
        let sha1 = validate_digest_string(
            raw.get("sha1").and_then(|v| v.as_str()).unwrap_or(""),
            HashAlgorithm::Sha1,
        )?;
        let size = raw.get("size").and_then(|v| v.as_u64()).ok_or_else(|| {
            RuntimeError::InvalidInput(format!(
                "Java runtime file '{relative_path}' has an invalid expected size."
            ))
        })?;
        if size > MAX_JAVA_RUNTIME_FILE_BYTES {
            return Err(RuntimeError::TransferLimit {
                label: "Java runtime file".to_string(),
                limit: MAX_JAVA_RUNTIME_FILE_BYTES,
                actual: size,
            });
        }
        expected_runtime_bytes = expected_runtime_bytes.saturating_add(size);
        if expected_runtime_bytes > MAX_JAVA_RUNTIME_OPERATION_BYTES {
            return Err(RuntimeError::TransferLimit {
                label: "Java runtime operation".to_string(),
                limit: MAX_JAVA_RUNTIME_OPERATION_BYTES,
                actual: expected_runtime_bytes,
            });
        }

        let idx = entries.len();
        entries.push(ValidatedJavaRuntimeManifestEntry {
            relative_path,
            entry_type: JavaEntryType::File,
            executable: info.get("executable").and_then(|v| v.as_bool()) == Some(true),
            raw_download: Some(JavaRawDownload {
                url: raw_url.to_string(),
                sha1,
                size,
            }),
        });
        by_path.insert(key, idx);
    }

    for entry in &entries {
        let segments: Vec<&str> = entry.relative_path.split('/').collect();
        let mut ancestor = String::new();
        for seg in segments.iter().take(segments.len().saturating_sub(1)) {
            if !ancestor.is_empty() {
                ancestor.push('/');
            }
            ancestor.push_str(seg);
            if let Ok(k) = normalize_path_key(&ancestor)
                && let Some(&parent_idx) = by_path.get(&k)
                && entries[parent_idx].entry_type == JavaEntryType::File
            {
                return Err(RuntimeError::InvalidInput(format!(
                    "Java runtime manifest file '{}' collides with descendant '{}'.",
                    entries[parent_idx].relative_path, entry.relative_path
                )));
            }
        }
    }

    Ok(entries)
}

pub fn parse_java_major_version(output: &str) -> Option<u32> {
    static VER_RE: OnceLock<Regex> = OnceLock::new();
    static BUILD_RE: OnceLock<Regex> = OnceLock::new();
    static OPENJDK_RE: OnceLock<Regex> = OnceLock::new();

    let ver_re = VER_RE.get_or_init(|| Regex::new(r#"(?i)version "(?:1\.)?(\d+)"#).unwrap());
    let build_re = BUILD_RE.get_or_init(|| Regex::new(r"(?i)build (\d+)").unwrap());
    let openjdk_re = OPENJDK_RE.get_or_init(|| Regex::new(r"(?i)openjdk (\d+)").unwrap());

    ver_re
        .captures(output)
        .or_else(|| build_re.captures(output))
        .or_else(|| openjdk_re.captures(output))
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<u32>().ok())
}

fn probe_cache() -> &'static Mutex<HashMap<String, Option<u32>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<u32>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub struct JavaRuntimeManager;

impl JavaRuntimeManager {
    pub fn clear_probe_cache() {
        if let Ok(mut guard) = probe_cache().lock() {
            guard.clear();
        }
    }

    pub async fn check_java_version(java_path: &str) -> Option<u32> {
        let trimmed = java_path.trim();
        if trimmed.is_empty() || trimmed.chars().any(|c| c == '\0' || c.is_control()) {
            return None;
        }

        if let Ok(guard) = probe_cache().lock()
            && let Some(&cached) = guard.get(trimmed)
        {
            return cached;
        }

        let is_bare = matches!(trimmed, "java" | "javaw" | "java.exe" | "javaw.exe");
        if !is_bare && !Path::new(trimmed).exists() {
            if let Ok(mut guard) = probe_cache().lock() {
                guard.insert(trimmed.to_string(), None);
            }
            return None;
        }

        let mut probe_exec = trimmed.to_string();
        if cfg!(windows) {
            let lower = trimmed.to_ascii_lowercase();
            if lower.ends_with("javaw.exe") {
                if let Some(parent) = Path::new(trimmed).parent() {
                    let sibling = parent.join("java.exe");
                    if sibling.exists() {
                        probe_exec = sibling.to_string_lossy().into_owned();
                    }
                }
            } else if lower == "javaw" {
                probe_exec = "java".to_string();
            }
        }

        let mut cmd = Command::new(&probe_exec);
        cmd.arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let ver = match tokio::time::timeout(Duration::from_secs(4), cmd.output()).await {
            Ok(Ok(out)) => {
                let mut combined = String::new();
                combined.push_str(&String::from_utf8_lossy(&out.stdout));
                combined.push('\n');
                combined.push_str(&String::from_utf8_lossy(&out.stderr));
                parse_java_major_version(&combined)
            }
            _ => None,
        };

        if let Ok(mut guard) = probe_cache().lock() {
            guard.insert(trimmed.to_string(), ver);
        }
        ver
    }

    pub async fn ensure_java_25(
        game_dir: &Path,
        configured_java_path: Option<&str>,
        verification_mode: VerificationMode,
        on_log: &(dyn Fn(&str) + Send + Sync),
    ) -> Result<PathBuf> {
        Self::ensure_java_25_with_progress(
            game_dir,
            configured_java_path,
            verification_mode,
            on_log,
            None,
        )
        .await
    }

    pub async fn ensure_java_25_with_progress(
        game_dir: &Path,
        configured_java_path: Option<&str>,
        verification_mode: VerificationMode,
        on_log: &(dyn Fn(&str) + Send + Sync),
        on_progress: Option<&Arc<dyn Fn(SyncProgress) + Send + Sync>>,
    ) -> Result<PathBuf> {
        if let Some(cb) = on_progress {
            cb(SyncProgress {
                status: SyncStatus::Staging,
                message: "Checking Java 25 runtime…".to_string(),
                current_file: None,
                files_completed: 0,
                total_files: 0,
                percent: 3.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            });
        }
        if let Some(cfg_path) = configured_java_path.filter(|s| !s.trim().is_empty())
            && let Some(ver) = Self::check_java_version(cfg_path).await
            && ver >= 25
        {
            on_log(&format!("[Java] Using configured Java {ver}: {cfg_path}"));
            return Ok(PathBuf::from(cfg_path));
        }

        let exe_name = if cfg!(windows) { "javaw.exe" } else { "java" };
        let local_runtime_java = game_dir
            .join("runtime")
            .join("java-runtime-epsilon")
            .join("bin")
            .join(exe_name);

        if local_runtime_java.exists() {
            if verification_mode == VerificationMode::Fast {
                let path_str = local_runtime_java.to_string_lossy().into_owned();
                if let Some(ver) = Self::check_java_version(&path_str).await
                    && ver >= 25
                {
                    on_log(&format!(
                        "[Java] Found local Java {ver}: {}",
                        local_runtime_java.display()
                    ));
                    return Ok(local_runtime_java);
                }
            } else {
                on_log(&format!(
                    "[Java] Preparing full verification of managed Java: {}",
                    local_runtime_java.display()
                ));
            }
        }

        let skip_system =
            verification_mode == VerificationMode::Full && local_runtime_java.exists();

        if !skip_system {
            let mut search_paths: Vec<PathBuf> = Vec::new();
            if let Ok(java_home) = std::env::var("JAVA_HOME")
                && !java_home.trim().is_empty()
            {
                search_paths.push(PathBuf::from(java_home).join("bin").join(exe_name));
            }
            if cfg!(windows) {
                if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
                    search_paths.push(
                        PathBuf::from(local_app)
                            .join("Programs")
                            .join("Eclipse Adoptium")
                            .join("jdk-25")
                            .join("bin")
                            .join("javaw.exe"),
                    );
                }
                search_paths.push(PathBuf::from(
                    r"C:\Program Files\Microsoft\jdk-25\bin\javaw.exe",
                ));
                search_paths.push(PathBuf::from(
                    r"C:\Program Files\Eclipse Adoptium\jdk-25\bin\javaw.exe",
                ));
                search_paths.push(PathBuf::from(r"C:\Program Files\Java\jdk-25\bin\javaw.exe"));
            } else {
                search_paths.push(PathBuf::from("/usr/lib/jvm/java-25-openjdk/bin/java"));
                search_paths.push(PathBuf::from("/usr/lib/jvm/java-25/bin/java"));
                search_paths.push(PathBuf::from("/opt/jdk-25/bin/java"));
            }

            for p in search_paths {
                let p_str = p.to_string_lossy().into_owned();
                if let Some(ver) = Self::check_java_version(&p_str).await
                    && ver >= 25
                {
                    on_log(&format!("[Java] Located system Java {ver}: {p_str}"));
                    return Ok(p);
                }
            }

            if let Some(ver) = Self::check_java_version("java").await
                && ver >= 25
            {
                on_log(&format!("[Java] Using PATH Java {ver}"));
                return Ok(PathBuf::from("java"));
            }
        }

        on_log(
            "[Java] Java 25 not detected. Provisioning official OpenJDK 25 (java-runtime-epsilon)...",
        );
        let runtime_parent = game_dir.join("runtime");
        let runtime_dest = runtime_parent.join("java-runtime-epsilon");
        assert_subordinate_root(game_dir, &runtime_parent)?;
        assert_subordinate_root(game_dir, &runtime_dest)?;

        let platform_key = match std::env::consts::OS {
            "windows" => "windows-x64",
            "macos" => "mac-os",
            _ => "linux",
        };

        let all_runtimes = fetch_json_with_retry(MOJANG_JAVA_ALL_URL).await?;
        let epsilon_entries = all_runtimes
            .get(platform_key)
            .and_then(|p| p.get("java-runtime-epsilon"))
            .and_then(|v| v.as_array())
            .filter(|a| !a.is_empty())
            .ok_or_else(|| {
                RuntimeError::Other(format!(
                    "Java 25 (java-runtime-epsilon) not available for platform {platform_key}"
                ))
            })?;

        let manifest_ref = epsilon_entries[0]
            .get("manifest")
            .and_then(|v| v.as_object())
            .ok_or_else(|| {
                RuntimeError::Other(
                    "Java runtime metadata is missing its manifest reference.".to_string(),
                )
            })?;
        let manifest_url = manifest_ref
            .get("url")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                RuntimeError::Other("Java runtime manifest reference is missing a URL.".to_string())
            })?;
        let parsed_manifest_url = url::Url::parse(manifest_url).map_err(|_| {
            RuntimeError::Other("Java runtime manifest reference has an invalid URL.".to_string())
        })?;
        if parsed_manifest_url.scheme() != "https" {
            return Err(RuntimeError::Other(
                "Java runtime manifest reference must use HTTPS.".to_string(),
            ));
        }
        let manifest_sha1 = validate_digest_string(
            manifest_ref
                .get("sha1")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            HashAlgorithm::Sha1,
        )?;
        let manifest_size = manifest_ref
            .get("size")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| {
                RuntimeError::Other(
                    "Java runtime manifest reference has an invalid expected size.".to_string(),
                )
            })?;
        if manifest_size > JSON_LIMIT_BYTES as u64 {
            return Err(RuntimeError::TransferLimit {
                label: "Java runtime manifest".to_string(),
                limit: JSON_LIMIT_BYTES as u64,
                actual: manifest_size,
            });
        }

        fs::create_dir_all(&runtime_parent)?;
        if let Some(parent) = runtime_parent.parent() {
            check_physical_ancestry(parent, &runtime_parent, true)?;
        }
        let staging_manifest = runtime_parent.join(".manifest.staging.json");
        download_verified(
            manifest_url,
            &staging_manifest,
            HashAlgorithm::Sha1,
            &manifest_sha1,
            Some(manifest_size),
            JSON_LIMIT_BYTES as u64,
        )
        .await?;
        let manifest_bytes = fs::read(&staging_manifest)?;
        let _ = fs::remove_file(&staging_manifest);
        let manifest_json: Value = serde_json::from_slice(&manifest_bytes)
            .map_err(|e| RuntimeError::Other(format!("Invalid Java runtime manifest JSON: {e}")))?;

        let entries = validate_java_runtime_manifest(&manifest_json)?;
        for entry in &entries {
            let target = resolve_and_contain_path(&runtime_dest, &entry.relative_path)?;
            check_physical_ancestry(&runtime_dest, &target, true)?;
        }
        fs::create_dir_all(&runtime_dest)?;
        check_physical_ancestry(&runtime_dest, &runtime_dest, true)?;

        let dest_arc = std::sync::Arc::new(runtime_dest.clone());
        let entries_clone = entries.clone();
        let total_files = entries_clone
            .iter()
            .filter(|e| e.raw_download.is_some())
            .count() as u64;
        let total_bytes: u64 = entries_clone
            .iter()
            .filter_map(|e| e.raw_download.as_ref().map(|d| d.size))
            .sum();
        let done_files = Arc::new(AtomicU64::new(0));
        let done_bytes = Arc::new(AtomicU64::new(0));
        let downloaded_any = Arc::new(AtomicU64::new(0));
        let progress_cb = on_progress.cloned();
        let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let worker_log_tx = log_tx.clone();
        drop(log_tx);

        let pool_fut = run_bounded_pool(entries_clone, 6, move |entry, _| {
            let dest_root = std::sync::Arc::clone(&dest_arc);
            let done_files = Arc::clone(&done_files);
            let done_bytes = Arc::clone(&done_bytes);
            let downloaded_any = Arc::clone(&downloaded_any);
            let progress_cb = progress_cb.clone();
            let log_tx = worker_log_tx.clone();
            async move {
                let target = resolve_and_contain_path(&dest_root, &entry.relative_path)?;
                check_physical_ancestry(&dest_root, &target, true)?;
                if entry.entry_type == JavaEntryType::Directory {
                    fs::create_dir_all(&target)?;
                    check_physical_ancestry(&dest_root, &target, true)?;
                } else if let Some(raw) = entry.raw_download {
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    check_physical_ancestry(&dest_root, &target, true)?;
                    let mut is_valid = false;
                    if target.exists()
                        && let Ok(meta) = fs::symlink_metadata(&target)
                        && !is_reparse_or_symlink(&meta)
                        && meta.is_file()
                        && meta.len() == raw.size
                        && let Ok(h) = hash_file(&target, HashAlgorithm::Sha1).await
                    {
                        is_valid = h == raw.sha1;
                    }
                    if !is_valid {
                        downloaded_any.fetch_add(1, Ordering::Relaxed);
                        download_verified(
                            &raw.url,
                            &target,
                            HashAlgorithm::Sha1,
                            &raw.sha1,
                            Some(raw.size),
                            MAX_JAVA_RUNTIME_FILE_BYTES,
                        )
                        .await?;
                    }
                    check_physical_ancestry(&dest_root, &target, true)?;
                    #[cfg(unix)]
                    if entry.executable {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = fs::set_permissions(&target, fs::Permissions::from_mode(0o755));
                    }

                    let f_done = done_files.fetch_add(1, Ordering::Relaxed) + 1;
                    let b_done = done_bytes.fetch_add(raw.size, Ordering::Relaxed) + raw.size;
                    if (f_done == total_files || f_done.is_multiple_of(8))
                        && let Some(ref cb) = progress_cb
                    {
                        let frac = if total_bytes > 0 {
                            (b_done as f64 / total_bytes as f64).clamp(0.0, 1.0)
                        } else {
                            (f_done as f64 / total_files.max(1) as f64).clamp(0.0, 1.0)
                        };
                        cb(SyncProgress {
                            status: SyncStatus::Downloading,
                            message: "Downloading Java 25 runtime".to_string(),
                            current_file: None,
                            files_completed: f_done,
                            total_files,
                            percent: 3.0 + frac * 12.0,
                            bytes_downloaded: b_done,
                            total_bytes,
                        });
                    }
                    if (f_done == total_files || f_done.is_multiple_of(50))
                        && downloaded_any.load(Ordering::Relaxed) > 0
                    {
                        let pct = ((f_done as f64 / total_files.max(1) as f64) * 100.0).round();
                        let _ = log_tx.send(format!(
                            "[Java] Runtime files: {f_done}/{total_files} ({pct:.0}%)..."
                        ));
                    }
                }
                Ok(())
            }
        });
        let log_fut = async {
            while let Some(msg) = log_rx.recv().await {
                on_log(&msg);
            }
        };
        let (pool_res, ()) = tokio::join!(pool_fut, log_fut);
        pool_res?;

        let candidates: &[&str] = if cfg!(windows) {
            &["bin/java.exe", "bin/javaw.exe"]
        } else {
            &["bin/java"]
        };
        let exec_entry = candidates
            .iter()
            .find_map(|c| {
                entries
                    .iter()
                    .find(|e| e.relative_path.eq_ignore_ascii_case(c))
            })
            .and_then(|e| {
                e.raw_download
                    .as_ref()
                    .map(|d| (e.relative_path.as_str(), d))
            })
            .ok_or_else(|| {
                RuntimeError::Other(
                    "Java runtime manifest does not contain a hashed managed executable."
                        .to_string(),
                )
            })?;

        let exec_path = resolve_and_contain_path(&runtime_dest, exec_entry.0)?;
        check_physical_ancestry(&runtime_dest, &exec_path, true)?;
        let exec_meta = fs::symlink_metadata(&exec_path)?;
        if is_reparse_or_symlink(&exec_meta)
            || !exec_meta.is_file()
            || exec_meta.len() != exec_entry.1.size
        {
            return Err(RuntimeError::Other(format!(
                "Provisioned Java executable '{}' failed regular-file verification.",
                exec_path.display()
            )));
        }
        let actual_sha1 = hash_file(&exec_path, HashAlgorithm::Sha1).await?;
        if actual_sha1 != exec_entry.1.sha1 {
            return Err(RuntimeError::Other(format!(
                "Provisioned Java executable '{}' failed SHA-1 verification.",
                exec_path.display()
            )));
        }

        Self::clear_probe_cache();
        let local_str = local_runtime_java.to_string_lossy().into_owned();
        let provisioned_ver = Self::check_java_version(&local_str).await;
        if provisioned_ver.is_none_or(|v| v < 25) {
            return Err(RuntimeError::Other(format!(
                "Provisioned Java at '{}' failed verification (detected: {:?}).",
                local_runtime_java.display(),
                provisioned_ver
            )));
        }

        on_log(&format!(
            "[Java] OpenJDK 25 successfully installed and verified ({}) in: {}",
            provisioned_ver.unwrap(),
            runtime_dest.display()
        ));
        Ok(local_runtime_java)
    }
}
