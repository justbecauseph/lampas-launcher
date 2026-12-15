use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zip::ZipArchive;

use super::fabric_meta::{
    FabricMetaResolver, FabricMetaResolverOptions, maven_to_path, parse_maven_coordinate,
};
use super::internal::{
    HashAlgorithm, JSON_LIMIT_BYTES, Result, RuntimeError, assert_subordinate_root,
    check_physical_ancestry, copy_atomic, current_iso8601_utc, download_verified, hash_bytes,
    hash_file, is_reparse_or_symlink, resolve_and_contain_path, run_bounded_pool,
    validate_digest_string, write_atomic_file,
};
use super::version_meta::{
    AssetIndexMeta, MavenCoordinate, load_version_meta_26_2, validate_runtime_definition,
};
use crate::types::{MinecraftRuntimeDefinition, SyncProgress, SyncStatus};

const ASSET_VERIFY_CONCURRENCY: usize = 8;
pub const MAX_NATIVE_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_NATIVE_ARCHIVE_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_NATIVE_ENTRY_COUNT: usize = 4096;
pub const MAX_NATIVE_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_NATIVE_EXPANDED_BYTES: u64 = 128 * 1024 * 1024;
const MAX_ASSET_OBJECT_COUNT: usize = 100_000;
const MAX_ASSET_OBJECT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_ASSET_OPERATION_BYTES: u64 = 32 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationMode {
    Fast,
    Full,
}

#[derive(Debug, Clone, Default)]
pub struct PrepareGameEnvironmentOptions {
    pub fabric_meta_options: Option<FabricMetaResolverOptions>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedGameEnvironment {
    pub classpath: Vec<PathBuf>,
    pub main_class: String,
    pub asset_index: String,
}

#[derive(Debug, Default)]
pub struct NativeExtractionBudget {
    pub archive_bytes: u64,
    pub entry_count: usize,
    pub declared_expanded_bytes: u64,
    pub expanded_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeReceipt {
    version: String,
    platform: String,
    arch: String,
    #[serde(default)]
    extracted_at: Option<String>,
    #[serde(default)]
    archives: Option<Vec<String>>,
    files: Vec<String>,
    file_hashes: BTreeMap<String, String>,
}

fn normalize_os(platform: &str) -> &str {
    match platform {
        "win32" | "windows" => "windows",
        "darwin" | "macos" | "osx" => "osx",
        other => other,
    }
}

fn normalize_arch(arch: &str) -> &str {
    match arch {
        "x86_64" | "x64" => "x64",
        "x86" | "ia32" => "ia32",
        "aarch64" | "arm64" => "arm64",
        "arm" | "arm32" => "arm",
        other => other,
    }
}

fn node_platform_name() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    }
}

fn node_arch_name() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "x86" => "ia32",
        "aarch64" => "arm64",
        "arm" => "arm",
        other => other,
    }
}

pub fn is_library_allowed(lib: &MavenCoordinate, platform: &str, arch: &str) -> bool {
    let current_os = normalize_os(platform);
    let current_arch = normalize_arch(arch);

    let Ok(coord) = parse_maven_coordinate(&lib.name) else {
        return false;
    };

    static NATIVE_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let native_re = NATIVE_RE.get_or_init(|| {
        Regex::new(r"(?:^|-)natives-(windows|linux|macos|osx)(?:-(.+))?$").unwrap()
    });
    let target_part = coord.classifier.as_deref().unwrap_or(&coord.artifact);
    if let Some(caps) = native_re.captures(target_part) {
        let native_os = if &caps[1] == "macos" { "osx" } else { &caps[1] };
        let raw_arch = caps.get(2).map(|m| m.as_str()).unwrap_or("x64");
        let native_arch = match raw_arch {
            "x64" => "x64",
            "x86" => "ia32",
            "arm64" => "arm64",
            "arm32" => "arm",
            "riscv64" => "riscv64",
            _ => return false,
        };
        if native_os != current_os || native_arch != current_arch {
            return false;
        }
    }

    let Some(rules) = lib.rules.as_ref() else {
        return true;
    };
    if rules.is_empty() {
        return true;
    }

    let metadata_arch = match current_arch {
        "ia32" => "x86",
        "arm" => "arm32",
        other => other,
    };
    let matches_os =
        |name: &str| name == current_os || name == format!("{current_os}-{metadata_arch}");

    let mut allowed = false;
    for rule in rules {
        match rule.action.as_str() {
            "allow" => {
                if rule.os.as_ref().is_none_or(|os| matches_os(&os.name)) {
                    allowed = true;
                }
            }
            "disallow" if rule.os.as_ref().is_some_and(|os| matches_os(&os.name)) => {
                allowed = false;
            }
            _ => {}
        }
    }
    allowed
}

pub fn is_library_allowed_host(lib: &MavenCoordinate) -> bool {
    is_library_allowed(lib, std::env::consts::OS, std::env::consts::ARCH)
}

fn native_output_name(entry_name: &str) -> Option<(String, String)> {
    let normalized = entry_name.replace('\\', "/");
    let name = normalized.rsplit('/').next()?.trim();
    if name.is_empty() {
        return None;
    }
    let lower = name.to_ascii_lowercase();
    if !(lower.ends_with(".dll")
        || lower.ends_with(".so")
        || lower.ends_with(".dylib")
        || lower.ends_with(".jnilib"))
    {
        return None;
    }
    Some((name.to_string(), lower))
}

fn check_zip_entry_safety(entry_name: &str, unix_mode: Option<u32>) -> Result<()> {
    if entry_name.contains('\0') {
        return Err(RuntimeError::PathContainment(format!(
            "Native archive entry contains NUL byte: '{entry_name}'"
        )));
    }
    if let Some(mode) = unix_mode {
        // S_IFLNK = 0o120000
        if (mode & 0o170000) == 0o120000 {
            return Err(RuntimeError::PathContainment(format!(
                "Native archive entry '{entry_name}' is a symbolic link."
            )));
        }
    }
    let normalized = entry_name.replace('\\', "/");
    if normalized.starts_with('/')
        || (normalized.len() >= 2
            && normalized.as_bytes()[0].is_ascii_alphabetic()
            && normalized.as_bytes()[1] == b':')
    {
        return Err(RuntimeError::PathContainment(format!(
            "Native archive entry '{entry_name}' uses an absolute path."
        )));
    }
    for seg in normalized.split('/') {
        if seg == ".." {
            return Err(RuntimeError::PathContainment(format!(
                "Native archive entry '{entry_name}' contains path traversal '..'."
            )));
        }
    }
    Ok(())
}

pub fn extract_native_archive_bounded(
    archive_path: &Path,
    budget: &mut NativeExtractionBudget,
) -> Result<BTreeMap<String, (String, Vec<u8>)>> {
    let meta = fs::symlink_metadata(archive_path)?;
    if is_reparse_or_symlink(&meta) || !meta.is_file() {
        return Err(RuntimeError::PathContainment(format!(
            "Native archive '{}' is not a regular file.",
            archive_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
        )));
    }
    if meta.len() > MAX_NATIVE_ARCHIVE_BYTES {
        return Err(RuntimeError::TransferLimit {
            label: format!(
                "Native archive '{}'",
                archive_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
            ),
            limit: MAX_NATIVE_ARCHIVE_BYTES,
            actual: meta.len(),
        });
    }
    budget.archive_bytes = budget.archive_bytes.saturating_add(meta.len());
    if budget.archive_bytes > MAX_NATIVE_ARCHIVE_TOTAL_BYTES {
        return Err(RuntimeError::TransferLimit {
            label: "Native archive operation".to_string(),
            limit: MAX_NATIVE_ARCHIVE_TOTAL_BYTES,
            actual: budget.archive_bytes,
        });
    }

    let file = fs::File::open(archive_path)?;
    let mut archive = ZipArchive::new(file).map_err(|e| {
        RuntimeError::Other(format!(
            "Failed to open native archive '{}': {e}",
            archive_path.display()
        ))
    })?;

    if archive.is_empty() {
        return Err(RuntimeError::Other(format!(
            "Failed to decompress native archive '{}': no valid ZIP entries.",
            archive_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
        )));
    }

    let mut outputs: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();

    for i in 0..archive.len() {
        budget.entry_count += 1;
        if budget.entry_count > MAX_NATIVE_ENTRY_COUNT {
            return Err(RuntimeError::Other(format!(
                "Native archive exceeds the {MAX_NATIVE_ENTRY_COUNT} entry limit."
            )));
        }

        let entry = archive.by_index(i).map_err(|e| {
            RuntimeError::Other(format!("Failed to read native archive entry: {e}"))
        })?;
        let entry_name = entry
            .name()
            .map_err(|e| {
                RuntimeError::Other(format!("Failed to read native archive entry name: {e}"))
            })?
            .into_owned();
        check_zip_entry_safety(&entry_name, entry.unix_mode())?;

        if entry.is_dir() {
            continue;
        }

        let declared_size = entry.size();
        if declared_size > MAX_NATIVE_ENTRY_BYTES {
            return Err(RuntimeError::TransferLimit {
                label: format!("Native archive entry '{entry_name}'"),
                limit: MAX_NATIVE_ENTRY_BYTES,
                actual: declared_size,
            });
        }
        budget.declared_expanded_bytes =
            budget.declared_expanded_bytes.saturating_add(declared_size);
        if budget.declared_expanded_bytes > MAX_NATIVE_EXPANDED_BYTES {
            return Err(RuntimeError::TransferLimit {
                label: "Native archive expansion".to_string(),
                limit: MAX_NATIVE_EXPANDED_BYTES,
                actual: budget.declared_expanded_bytes,
            });
        }

        let native = native_output_name(&entry_name);
        if let Some((ref name, ref key)) = native
            && outputs.contains_key(key)
        {
            return Err(RuntimeError::Other(format!(
                "Native archive contains duplicate output basename '{name}'."
            )));
        }

        // Read bounded bytes even if entry is non-native (e.g. zip-bomb detection)
        let mut limited = entry.take(MAX_NATIVE_ENTRY_BYTES + 1);
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        let mut entry_bytes: u64 = 0;
        loop {
            let n = limited.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            entry_bytes += n as u64;
            budget.expanded_bytes = budget.expanded_bytes.saturating_add(n as u64);
            if entry_bytes > MAX_NATIVE_ENTRY_BYTES
                || budget.expanded_bytes > MAX_NATIVE_EXPANDED_BYTES
            {
                return Err(RuntimeError::TransferLimit {
                    label: format!("Native archive expansion at '{entry_name}'"),
                    limit: MAX_NATIVE_EXPANDED_BYTES,
                    actual: budget.expanded_bytes,
                });
            }
            if native.is_some() {
                buf.extend_from_slice(&chunk[..n]);
            }
        }

        if let Some((name, key)) = native {
            outputs.insert(key, (name, buf));
        }
    }

    Ok(outputs)
}

fn read_native_receipt(receipt_path: &Path, minecraft_version: &str) -> Option<NativeReceipt> {
    let meta = fs::symlink_metadata(receipt_path).ok()?;
    if is_reparse_or_symlink(&meta) || !meta.is_file() || meta.len() > JSON_LIMIT_BYTES as u64 {
        return None;
    }
    let raw = fs::read_to_string(receipt_path).ok()?;
    let receipt: NativeReceipt = serde_json::from_str(&raw).ok()?;
    if receipt.version != minecraft_version
        || receipt.platform != node_platform_name()
        || receipt.arch != node_arch_name()
    {
        return None;
    }
    let mut seen = HashSet::new();
    for file in &receipt.files {
        let (name, key) = native_output_name(file)?;
        if name != *file || !seen.insert(key) {
            return None;
        }
        let hash = receipt.file_hashes.get(file)?;
        validate_digest_string(hash, HashAlgorithm::Sha256).ok()?;
    }
    Some(receipt)
}

fn native_receipt_files_present(natives_dir: &Path, receipt: &NativeReceipt) -> bool {
    for filename in &receipt.files {
        let Ok(target) = resolve_and_contain_path(natives_dir, filename) else {
            return false;
        };
        if check_physical_ancestry(natives_dir, &target, true).is_err() {
            return false;
        }
        let Ok(meta) = fs::symlink_metadata(&target) else {
            return false;
        };
        if is_reparse_or_symlink(&meta) || !meta.is_file() {
            return false;
        }
    }
    true
}

async fn verify_native_receipt(natives_dir: &Path, receipt: &NativeReceipt) -> bool {
    for filename in &receipt.files {
        let Ok(target) = resolve_and_contain_path(natives_dir, filename) else {
            return false;
        };
        if check_physical_ancestry(natives_dir, &target, true).is_err() {
            return false;
        }
        let Ok(meta) = fs::symlink_metadata(&target) else {
            return false;
        };
        if is_reparse_or_symlink(&meta) || !meta.is_file() {
            return false;
        }
        let Ok(actual) = hash_file(&target, HashAlgorithm::Sha256).await else {
            return false;
        };
        if receipt.file_hashes.get(filename).map(String::as_str) != Some(actual.as_str()) {
            return false;
        }
    }
    true
}

async fn remove_owned_stale_natives(
    natives_dir: &Path,
    previous_receipt: Option<&NativeReceipt>,
    current_files: &HashSet<String>,
) {
    let Some(prev) = previous_receipt else {
        return;
    };
    let current_keys: HashSet<String> = current_files
        .iter()
        .filter_map(|f| native_output_name(f).map(|(_, k)| k))
        .collect();
    for filename in &prev.files {
        if let Some((_, key)) = native_output_name(filename)
            && current_keys.contains(&key)
        {
            continue;
        }
        let Some(expected_hash) = prev.file_hashes.get(filename) else {
            continue;
        };
        let Ok(target) = resolve_and_contain_path(natives_dir, filename) else {
            continue;
        };
        if check_physical_ancestry(natives_dir, &target, true).is_err() {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(&target)
            && !is_reparse_or_symlink(&meta)
            && meta.is_file()
            && let Ok(actual) = hash_file(&target, HashAlgorithm::Sha256).await
            && &actual == expected_hash
        {
            let _ = fs::remove_file(&target);
        }
    }
}

pub struct MinecraftBootstrap;

impl MinecraftBootstrap {
    async fn ensure_file(
        url: &str,
        dest_path: &Path,
        expected_hash: Option<&str>,
        expected_size: Option<u64>,
        verification_mode: VerificationMode,
        algorithm: HashAlgorithm,
        base_dir: &Path,
    ) -> Result<bool> {
        if let Some(parent) = base_dir.parent() {
            check_physical_ancestry(parent, base_dir, true)?;
        }
        check_physical_ancestry(base_dir, dest_path, true)?;

        let expected_hash = expected_hash.ok_or_else(|| {
            RuntimeError::Other(format!(
                "Managed artifact '{}' is missing an expected {} digest.",
                dest_path.file_name().and_then(|n| n.to_str()).unwrap_or(""),
                algorithm.as_str()
            ))
        })?;
        let normalized_hash = validate_digest_string(expected_hash, algorithm)?;

        if let Some(parent) = dest_path.parent() {
            fs::create_dir_all(parent)?;
        }
        check_physical_ancestry(base_dir, dest_path, true)?;

        if dest_path.exists()
            && let Ok(meta) = fs::symlink_metadata(dest_path)
            && !is_reparse_or_symlink(&meta)
            && meta.is_file()
        {
            let size_matches = expected_size.is_none_or(|s| meta.len() == s);
            if size_matches {
                if verification_mode == VerificationMode::Fast && expected_size.is_some() {
                    return Ok(false);
                }
                if let Ok(actual) = hash_file(dest_path, algorithm).await
                    && actual == normalized_hash
                {
                    return Ok(false);
                }
            }
        }

        download_verified(
            url,
            dest_path,
            algorithm,
            &normalized_hash,
            expected_size,
            super::internal::ARTIFACT_LIMIT_BYTES,
        )
        .await?;
        Ok(true)
    }

    pub async fn prepare_game_environment(
        game_dir: &Path,
        runtime_input: &MinecraftRuntimeDefinition,
        verification_mode: VerificationMode,
        options: Option<PrepareGameEnvironmentOptions>,
        on_log: &(dyn Fn(&str) + Send + Sync),
    ) -> Result<PreparedGameEnvironment> {
        Self::prepare_game_environment_with_progress(
            game_dir,
            runtime_input,
            verification_mode,
            options,
            on_log,
            None,
        )
        .await
    }

    pub async fn prepare_game_environment_with_progress(
        game_dir: &Path,
        runtime_input: &MinecraftRuntimeDefinition,
        verification_mode: VerificationMode,
        options: Option<PrepareGameEnvironmentOptions>,
        on_log: &(dyn Fn(&str) + Send + Sync),
        on_progress: Option<&Arc<dyn Fn(SyncProgress) + Send + Sync>>,
    ) -> Result<PreparedGameEnvironment> {
        let runtime = validate_runtime_definition(runtime_input, "runtime definition")?;
        if runtime.minecraft != "26.2" {
            return Err(RuntimeError::InvalidInput(format!(
                "Unsupported Minecraft version '{}'. Lampas Launcher currently only supports Minecraft 26.2.",
                runtime.minecraft
            )));
        }

        let libraries_dir = game_dir.join("libraries");
        let assets_dir = game_dir.join("assets");
        let natives_dir = game_dir.join("natives");
        let versions_dir = game_dir.join("versions").join(&runtime.minecraft);
        let cache_dir = game_dir.join(".lampas").join("cache");

        assert_subordinate_root(game_dir, &libraries_dir)?;
        assert_subordinate_root(game_dir, &assets_dir)?;
        assert_subordinate_root(game_dir, &natives_dir)?;
        assert_subordinate_root(game_dir, &versions_dir)?;
        assert_subordinate_root(game_dir, &cache_dir)?;

        fs::create_dir_all(&libraries_dir)?;
        fs::create_dir_all(&assets_dir)?;
        fs::create_dir_all(&natives_dir)?;
        fs::create_dir_all(&versions_dir)?;

        on_log(&format!(
            "[Bootstrap] Resolving Minecraft {} environment (Fabric Loader {})...",
            runtime.minecraft, runtime.loader.version
        ));

        let version_meta = load_version_meta_26_2()?;

        // 1. Minecraft 26.2 client JAR
        if let Some(cb) = on_progress {
            cb(SyncProgress {
                status: SyncStatus::Staging,
                message: format!("Installing Minecraft {} client…", runtime.minecraft),
                current_file: None,
                files_completed: 0,
                total_files: 0,
                percent: 16.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            });
        }
        let client_jar = &version_meta.main_jar.downloads.artifact;
        let client_jar_path = versions_dir.join(format!("{}-client.jar", runtime.minecraft));
        on_log(&format!(
            "[Bootstrap] Verifying Minecraft {} client JAR...",
            runtime.minecraft
        ));
        Self::ensure_file(
            &client_jar.url,
            &client_jar_path,
            Some(&client_jar.sha1),
            Some(client_jar.size),
            verification_mode,
            HashAlgorithm::Sha1,
            &versions_dir,
        )
        .await?;
        if let Some(cb) = on_progress {
            cb(SyncProgress {
                status: SyncStatus::Staging,
                message: format!("Installing Fabric Loader {}…", runtime.loader.version),
                current_file: None,
                files_completed: 0,
                total_files: 0,
                percent: 22.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            });
        }

        let mut classpath = vec![client_jar_path];

        // 2. Fabric Meta
        on_log(&format!(
            "[Bootstrap] Resolving Fabric Loader {} runtime metadata...",
            runtime.loader.version
        ));
        let fabric_meta = FabricMetaResolver::resolve_fabric_runtime(
            &runtime,
            Some(&cache_dir),
            options.and_then(|o| o.fabric_meta_options),
        )
        .await?;

        on_log(&format!(
            "[Bootstrap] Verifying {} Fabric Loader and support libraries...",
            fabric_meta.libraries.len()
        ));

        let lib_dir_arc = std::sync::Arc::new(libraries_dir.clone());
        let total_fabric = fabric_meta.libraries.len() as u64;
        let done_fabric = Arc::new(AtomicU64::new(0));
        let fabric_cb = on_progress.cloned();
        let fabric_loader_ver = runtime.loader.version.clone();
        let fabric_paths = run_bounded_pool(fabric_meta.libraries, 6, move |lib, _| {
            let lib_dir = std::sync::Arc::clone(&lib_dir_arc);
            let done_fabric = Arc::clone(&done_fabric);
            let fabric_cb = fabric_cb.clone();
            let fabric_loader_ver = fabric_loader_ver.clone();
            async move {
                let coord = parse_maven_coordinate(&lib.name)?;
                let rel_path = maven_to_path(&coord)?;
                let dest_path = resolve_and_contain_path(&lib_dir, &rel_path)?;
                let repo_url = lib.url.as_deref().unwrap_or("https://maven.fabricmc.net/");
                let download_url = format!("{}/{}", repo_url.trim_end_matches('/'), rel_path);
                let (algo, hash) = if let Some(ref s256) = lib.sha256 {
                    (HashAlgorithm::Sha256, Some(s256.as_str()))
                } else {
                    (HashAlgorithm::Sha1, lib.sha1.as_deref())
                };
                Self::ensure_file(
                    &download_url,
                    &dest_path,
                    hash,
                    None,
                    verification_mode,
                    algo,
                    &lib_dir,
                )
                .await?;
                let done = done_fabric.fetch_add(1, Ordering::Relaxed) + 1;
                if let Some(ref cb) = fabric_cb {
                    let frac = (done as f64 / total_fabric.max(1) as f64).clamp(0.0, 1.0);
                    cb(SyncProgress {
                        status: SyncStatus::Staging,
                        message: format!("Installing Fabric Loader {fabric_loader_ver}"),
                        current_file: None,
                        files_completed: done,
                        total_files: total_fabric,
                        percent: 22.0 + frac * 10.0,
                        bytes_downloaded: 0,
                        total_bytes: 0,
                    });
                }
                Ok(dest_path)
            }
        })
        .await?;
        classpath.extend(fabric_paths);

        // 3. Mojang & LWJGL libraries
        let allowed_libs: Vec<MavenCoordinate> = version_meta
            .libraries
            .iter()
            .filter(|lib| is_library_allowed_host(lib))
            .cloned()
            .collect();
        on_log(&format!(
            "[Bootstrap] Verifying {} core game libraries (Mojang & LWJGL)...",
            allowed_libs.len()
        ));

        let lib_dir_arc2 = std::sync::Arc::new(libraries_dir.clone());
        let total_libs = allowed_libs.len() as u64;
        let done_libs = Arc::new(AtomicU64::new(0));
        let libs_cb = on_progress.cloned();
        let (lib_log_tx, mut lib_log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let worker_lib_log_tx = lib_log_tx.clone();
        drop(lib_log_tx);
        let libs_pool_fut = run_bounded_pool(allowed_libs, 6, move |lib, _| {
            let lib_dir = std::sync::Arc::clone(&lib_dir_arc2);
            let done_libs = Arc::clone(&done_libs);
            let libs_cb = libs_cb.clone();
            let lib_log_tx = worker_lib_log_tx.clone();
            async move {
                let coord = parse_maven_coordinate(&lib.name)?;
                let rel_path = maven_to_path(&coord)?;
                let dest_path = resolve_and_contain_path(&lib_dir, &rel_path)?;

                let artifact = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref());
                let download_url = artifact.map(|a| a.url.clone()).unwrap_or_else(|| {
                    let repo = lib
                        .url
                        .as_deref()
                        .unwrap_or("https://libraries.minecraft.net/");
                    format!("{}/{}", repo.trim_end_matches('/'), rel_path)
                });
                let expected_sha1 = artifact.map(|a| a.sha1.clone()).or(lib.sha1.clone());
                let expected_size = artifact.map(|a| a.size);

                let changed = Self::ensure_file(
                    &download_url,
                    &dest_path,
                    expected_sha1.as_deref(),
                    expected_size,
                    verification_mode,
                    HashAlgorithm::Sha1,
                    &lib_dir,
                )
                .await?;

                let done = done_libs.fetch_add(1, Ordering::Relaxed) + 1;
                if (done == total_libs || done.is_multiple_of(4))
                    && let Some(ref cb) = libs_cb
                {
                    let frac = (done as f64 / total_libs.max(1) as f64).clamp(0.0, 1.0);
                    cb(SyncProgress {
                        status: SyncStatus::Staging,
                        message: "Installing game libraries".to_string(),
                        current_file: None,
                        files_completed: done,
                        total_files: total_libs,
                        percent: 32.0 + frac * 18.0,
                        bytes_downloaded: 0,
                        total_bytes: 0,
                    });
                }
                if changed && (done == total_libs || done.is_multiple_of(25)) {
                    let _ =
                        lib_log_tx.send(format!("[Bootstrap] Libraries: {done}/{total_libs}..."));
                }

                let is_native = coord
                    .classifier
                    .as_deref()
                    .is_some_and(|c| c.contains("natives"))
                    || coord.artifact.contains("natives")
                    || lib.name.contains("natives");

                let native = if is_native {
                    Some((dest_path.clone(), changed))
                } else {
                    None
                };
                Ok((dest_path, native))
            }
        });
        let lib_log_fut = async {
            while let Some(msg) = lib_log_rx.recv().await {
                on_log(&msg);
            }
        };
        let (libs_res, ()) = tokio::join!(libs_pool_fut, lib_log_fut);
        let library_results = libs_res?;

        let mut native_archives = Vec::new();
        for (path, native) in library_results {
            if let Some(n) = native {
                native_archives.push(n);
            }
            classpath.push(path);
        }

        if let Some(cb) = on_progress {
            cb(SyncProgress {
                status: SyncStatus::Staging,
                message: "Extracting native libraries…".to_string(),
                current_file: None,
                files_completed: 0,
                total_files: 0,
                percent: 51.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            });
        }
        Self::ensure_natives(
            game_dir,
            &runtime.minecraft,
            &native_archives,
            verification_mode,
            on_log,
        )
        .await?;

        Self::ensure_assets(
            &assets_dir,
            &version_meta.asset_index,
            verification_mode,
            on_log,
            on_progress,
        )
        .await?;

        Ok(PreparedGameEnvironment {
            classpath,
            main_class: fabric_meta.main_class,
            asset_index: version_meta.asset_index.id.clone(),
        })
    }

    pub async fn ensure_natives(
        game_dir: &Path,
        minecraft_version: &str,
        native_archives: &[(PathBuf, bool)],
        verification_mode: VerificationMode,
        on_log: &(dyn Fn(&str) + Send + Sync),
    ) -> Result<()> {
        let natives_dir = game_dir.join("natives");
        let marker_dir = game_dir.join(".lampas");
        assert_subordinate_root(game_dir, &natives_dir)?;
        assert_subordinate_root(game_dir, &marker_dir)?;

        let plat = node_platform_name();
        let arch = node_arch_name();
        let native_marker =
            marker_dir.join(format!("natives-{minecraft_version}-{plat}-{arch}.json"));
        let legacy_marker = marker_dir.join(format!("natives-{minecraft_version}-{plat}.complete"));

        check_physical_ancestry(game_dir, &marker_dir, true)?;
        check_physical_ancestry(&marker_dir, &native_marker, true)?;
        check_physical_ancestry(&marker_dir, &legacy_marker, true)?;

        let previous_receipt = read_native_receipt(&native_marker, minecraft_version);

        let mut archive_names: Vec<String> = native_archives
            .iter()
            .filter_map(|(p, _)| p.file_name().and_then(|n| n.to_str()).map(str::to_string))
            .collect();
        archive_names.sort();

        let prev_archive_names = previous_receipt.as_ref().and_then(|r| {
            r.archives.as_ref().map(|a| {
                let mut s = a.clone();
                s.sort();
                s
            })
        });

        let mut needs_extraction = false;
        if verification_mode == VerificationMode::Full
            || native_archives.iter().any(|(_, changed)| *changed)
            || (!native_archives.is_empty() && prev_archive_names.as_ref() != Some(&archive_names))
            || (!native_marker.exists() && !legacy_marker.exists())
        {
            needs_extraction = true;
        } else {
            let empty = fs::read_dir(&natives_dir)
                .map(|mut d| d.next().is_none())
                .unwrap_or(true);
            if empty {
                needs_extraction = true;
            }
            if previous_receipt
                .as_ref()
                .is_none_or(|r| !native_receipt_files_present(&natives_dir, r))
            {
                needs_extraction = true;
            }
        }

        if verification_mode == VerificationMode::Full && native_archives.is_empty() {
            if let Some(ref receipt) = previous_receipt {
                if !verify_native_receipt(&natives_dir, receipt).await {
                    return Err(RuntimeError::Other(
                        "Managed native receipt verification failed; run repair to reprovision native libraries.".to_string(),
                    ));
                }
            } else {
                let has_files = fs::read_dir(&natives_dir)
                    .map(|mut d| d.next().is_some())
                    .unwrap_or(false);
                if has_files {
                    return Err(RuntimeError::Other(
                        "Managed native outputs have no trusted receipt; run repair with native archives available.".to_string(),
                    ));
                }
            }
            return Ok(());
        }

        if needs_extraction && native_archives.is_empty() {
            let has_markers = native_marker.exists() || legacy_marker.exists();
            let has_files = fs::read_dir(&natives_dir)
                .map(|mut d| d.next().is_some())
                .unwrap_or(false);
            if has_markers || has_files {
                return Err(RuntimeError::Other(
                    "Managed native outputs require native archives for repair.".to_string(),
                ));
            }
            return Ok(());
        }

        if needs_extraction && !native_archives.is_empty() {
            on_log(&format!(
                "[Bootstrap] Extracting native libraries ({plat}-{arch})..."
            ));
            let mut sorted_archives: Vec<PathBuf> =
                native_archives.iter().map(|(p, _)| p.clone()).collect();
            sorted_archives.sort();

            let mut budget = NativeExtractionBudget::default();
            let mut extracted: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();

            for archive in &sorted_archives {
                let meta = fs::symlink_metadata(archive)?;
                if is_reparse_or_symlink(&meta) || !meta.is_file() {
                    return Err(RuntimeError::PathContainment(format!(
                        "Native archive '{}' is not an exclusively owned file.",
                        archive.file_name().and_then(|n| n.to_str()).unwrap_or("")
                    )));
                }
                let archive_outputs = extract_native_archive_bounded(archive, &mut budget)?;
                for (key, val) in archive_outputs {
                    if extracted.contains_key(&key) {
                        return Err(RuntimeError::Other(format!(
                            "Native archives contain duplicate output basename '{key}'."
                        )));
                    }
                    extracted.insert(key, val);
                }
            }

            if extracted.is_empty() {
                return Err(RuntimeError::Other(format!(
                    "Native archives did not yield any native libraries (.dll/.so/.dylib) for {plat}-{arch}"
                )));
            }

            fs::create_dir_all(&natives_dir)?;
            let mut extracted_files = Vec::new();
            let mut file_hashes = BTreeMap::new();

            for (_, (filename, bytes)) in extracted {
                let dst = resolve_and_contain_path(&natives_dir, &filename)?;
                check_physical_ancestry(&natives_dir, &dst, true)?;
                let hash = hash_bytes(&bytes, HashAlgorithm::Sha256);
                write_atomic_file(&dst, bytes).await?;
                file_hashes.insert(filename.clone(), hash);
                extracted_files.push(filename);
            }

            let current_set: HashSet<String> = extracted_files.iter().cloned().collect();
            remove_owned_stale_natives(&natives_dir, previous_receipt.as_ref(), &current_set).await;

            check_physical_ancestry(game_dir, &marker_dir, true)?;
            fs::create_dir_all(&marker_dir)?;

            let receipt = NativeReceipt {
                version: minecraft_version.to_string(),
                platform: plat.to_string(),
                arch: arch.to_string(),
                extracted_at: Some(current_iso8601_utc()),
                archives: Some(archive_names),
                files: extracted_files,
                file_hashes,
            };
            let receipt_bytes = serde_json::to_vec_pretty(&receipt).map_err(|e| {
                RuntimeError::Other(format!("Failed to serialize native receipt: {e}"))
            })?;
            check_physical_ancestry(&marker_dir, &native_marker, true)?;
            check_physical_ancestry(&marker_dir, &legacy_marker, true)?;
            write_atomic_file(&native_marker, receipt_bytes).await?;
            write_atomic_file(&legacy_marker, current_iso8601_utc().into_bytes()).await?;
        }

        let _ = copy_atomic;
        Ok(())
    }

    async fn ensure_assets(
        assets_dir: &Path,
        asset_index_meta: &AssetIndexMeta,
        verification_mode: VerificationMode,
        on_log: &(dyn Fn(&str) + Send + Sync),
        on_progress: Option<&Arc<dyn Fn(SyncProgress) + Send + Sync>>,
    ) -> Result<()> {
        if let Some(cb) = on_progress {
            cb(SyncProgress {
                status: SyncStatus::Verifying,
                message: "Checking Minecraft assets…".to_string(),
                current_file: None,
                files_completed: 0,
                total_files: 0,
                percent: 52.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            });
        }
        let id = &asset_index_meta.id;
        if id.is_empty()
            || id.contains("..")
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            || !id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        {
            return Err(RuntimeError::PathContainment(format!(
                "Invalid asset index identifier '{id}'."
            )));
        }
        let asset_index_hash = validate_digest_string(&asset_index_meta.sha1, HashAlgorithm::Sha1)?;
        if asset_index_meta.size > JSON_LIMIT_BYTES as u64 {
            return Err(RuntimeError::TransferLimit {
                label: "asset index".to_string(),
                limit: JSON_LIMIT_BYTES as u64,
                actual: asset_index_meta.size,
            });
        }

        let index_dir = assets_dir.join("indexes");
        let objects_dir = assets_dir.join("objects");
        let index_path = index_dir.join(format!("{id}.json"));

        check_physical_ancestry(assets_dir, &index_dir, true)?;
        check_physical_ancestry(assets_dir, &index_path, true)?;
        fs::create_dir_all(&index_dir)?;
        check_physical_ancestry(assets_dir, &index_path, true)?;

        let mut need_download = !index_path.exists();
        if !need_download && verification_mode == VerificationMode::Full {
            let valid = match fs::symlink_metadata(&index_path) {
                Ok(meta)
                    if !is_reparse_or_symlink(&meta) && meta.len() == asset_index_meta.size =>
                {
                    hash_file(&index_path, HashAlgorithm::Sha1)
                        .await
                        .is_ok_and(|h| h == asset_index_hash)
                }
                _ => false,
            };
            if !valid {
                need_download = true;
            }
        }

        if need_download {
            on_log(&format!(
                "[Bootstrap] Downloading Minecraft asset index ({id})..."
            ));
            Self::ensure_file(
                &asset_index_meta.url,
                &index_path,
                Some(&asset_index_hash),
                Some(asset_index_meta.size),
                VerificationMode::Full,
                HashAlgorithm::Sha1,
                assets_dir,
            )
            .await?;
        }

        let index_bytes = fs::read(&index_path)?;
        if index_bytes.len() > JSON_LIMIT_BYTES {
            return Err(RuntimeError::TransferLimit {
                label: "asset index".to_string(),
                limit: JSON_LIMIT_BYTES as u64,
                actual: index_bytes.len() as u64,
            });
        }
        let index_json: Value = serde_json::from_slice(&index_bytes)
            .map_err(|e| RuntimeError::Other(format!("Invalid asset index JSON: {e}")))?;
        let objects = index_json
            .get("objects")
            .and_then(|v| v.as_object())
            .ok_or_else(|| {
                RuntimeError::Other("Invalid asset index shape: objects missing".to_string())
            })?;

        if objects.len() > MAX_ASSET_OBJECT_COUNT {
            return Err(RuntimeError::TransferLimit {
                label: "asset index object count".to_string(),
                limit: MAX_ASSET_OBJECT_COUNT as u64,
                actual: objects.len() as u64,
            });
        }

        let mut unique_by_hash: HashMap<String, u64> = HashMap::new();
        for (key, item) in objects {
            let hash_str = item.get("hash").and_then(|v| v.as_str()).ok_or_else(|| {
                RuntimeError::Other(format!("Asset index entry '{key}' missing hash"))
            })?;
            let valid_hash = validate_digest_string(hash_str, HashAlgorithm::Sha1)?;
            let size = item.get("size").and_then(|v| v.as_u64()).ok_or_else(|| {
                RuntimeError::Other(format!("Asset index entry '{key}' invalid size"))
            })?;
            if let Some(&prev_size) = unique_by_hash.get(&valid_hash) {
                if prev_size != size {
                    return Err(RuntimeError::Other(format!(
                        "Inconsistent asset metadata for hash '{valid_hash}'"
                    )));
                }
            } else {
                unique_by_hash.insert(valid_hash, size);
            }
        }

        let mut total_expected_bytes: u64 = 0;
        for &sz in unique_by_hash.values() {
            if sz > MAX_ASSET_OBJECT_BYTES {
                return Err(RuntimeError::TransferLimit {
                    label: "asset object".to_string(),
                    limit: MAX_ASSET_OBJECT_BYTES,
                    actual: sz,
                });
            }
            total_expected_bytes = total_expected_bytes.saturating_add(sz);
            if total_expected_bytes > MAX_ASSET_OPERATION_BYTES {
                return Err(RuntimeError::TransferLimit {
                    label: "asset operation".to_string(),
                    limit: MAX_ASSET_OPERATION_BYTES,
                    actual: total_expected_bytes,
                });
            }
        }

        let asset_marker = assets_dir.join(format!(".verified-{id}-{asset_index_hash}"));
        check_physical_ancestry(assets_dir, &asset_marker, true)?;
        if verification_mode == VerificationMode::Fast && asset_marker.exists() {
            on_log(&format!(
                "[Bootstrap] {} official asset objects ready (cached verification).",
                unique_by_hash.len()
            ));
            return Ok(());
        }

        fs::create_dir_all(&objects_dir)?;
        check_physical_ancestry(assets_dir, &objects_dir, true)?;

        let mut checked_prefixes = HashSet::new();
        let mut candidates = Vec::with_capacity(unique_by_hash.len());
        for (hash, size) in &unique_by_hash {
            let prefix = &hash[..2];
            let dest_file = resolve_and_contain_path(&objects_dir, &format!("{prefix}/{hash}"))?;
            if let Some(prefix_dir) = dest_file.parent()
                && checked_prefixes.insert(prefix_dir.to_path_buf())
            {
                check_physical_ancestry(assets_dir, prefix_dir, true)?;
            }
            candidates.push((hash.clone(), *size, dest_file));
        }

        let verified = run_bounded_pool(
            candidates.clone(),
            ASSET_VERIFY_CONCURRENCY,
            move |(hash, size, dest_file), _| async move {
                let meta = match fs::symlink_metadata(&dest_file) {
                    Ok(m) => m,
                    Err(_) => return Ok(false),
                };
                if is_reparse_or_symlink(&meta) {
                    return Err(RuntimeError::PathContainment(format!(
                        "Prohibited symbolic link along path: '{}'",
                        dest_file.display()
                    )));
                }
                if !meta.is_file() || meta.len() != size {
                    return Ok(false);
                }
                if verification_mode == VerificationMode::Fast {
                    return Ok(true);
                }
                Ok(hash_file(&dest_file, HashAlgorithm::Sha1)
                    .await
                    .is_ok_and(|h| h == hash))
            },
        )
        .await?;

        let missing: Vec<(String, u64, PathBuf)> = candidates
            .into_iter()
            .zip(verified)
            .filter_map(|(item, ok)| if ok { None } else { Some(item) })
            .collect();

        if !missing.is_empty() {
            let total = missing.len();
            let total_files = total as u64;
            let total_bytes: u64 = missing.iter().map(|(_, sz, _)| *sz).sum();
            on_log(&format!(
                "[Bootstrap] Downloading {total} Minecraft assets from official CDN..."
            ));
            if let Some(cb) = on_progress {
                cb(SyncProgress {
                    status: SyncStatus::Downloading,
                    message: "Downloading Minecraft assets".to_string(),
                    current_file: None,
                    files_completed: 0,
                    total_files,
                    percent: 54.0,
                    bytes_downloaded: 0,
                    total_bytes,
                });
            }
            let assets_arc = std::sync::Arc::new(assets_dir.to_path_buf());
            let done_files = Arc::new(AtomicU64::new(0));
            let done_bytes = Arc::new(AtomicU64::new(0));
            let progress_cb = on_progress.cloned();
            let (asset_log_tx, mut asset_log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
            let worker_asset_log_tx = asset_log_tx.clone();
            drop(asset_log_tx);
            let asset_pool_fut =
                run_bounded_pool(missing, 16, move |(hash, size, dest_file), _| {
                    let assets_dir = std::sync::Arc::clone(&assets_arc);
                    let done_files = Arc::clone(&done_files);
                    let done_bytes = Arc::clone(&done_bytes);
                    let progress_cb = progress_cb.clone();
                    let asset_log_tx = worker_asset_log_tx.clone();
                    async move {
                        let prefix = &hash[..2];
                        let url =
                            format!("https://resources.download.minecraft.net/{prefix}/{hash}");
                        check_physical_ancestry(&assets_dir, &dest_file, true)?;
                        if let Some(dir) = dest_file.parent() {
                            fs::create_dir_all(dir)?;
                        }
                        check_physical_ancestry(&assets_dir, &dest_file, true)?;
                        download_verified(
                            &url,
                            &dest_file,
                            HashAlgorithm::Sha1,
                            &hash,
                            Some(size),
                            MAX_ASSET_OBJECT_BYTES,
                        )
                        .await?;
                        let f_done = done_files.fetch_add(1, Ordering::Relaxed) + 1;
                        let b_done = done_bytes.fetch_add(size, Ordering::Relaxed) + size;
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
                                message: "Downloading Minecraft assets".to_string(),
                                current_file: None,
                                files_completed: f_done,
                                total_files,
                                percent: 54.0 + frac * 44.0,
                                bytes_downloaded: b_done,
                                total_bytes,
                            });
                        }
                        if f_done == total_files || f_done.is_multiple_of(200) {
                            let pct = ((f_done as f64 / total_files.max(1) as f64) * 100.0).round();
                            let _ = asset_log_tx.send(format!(
                                "[Bootstrap] Assets: {f_done}/{total_files} ({pct:.0}%)..."
                            ));
                        }
                        Ok(())
                    }
                });
            let asset_log_fut = async {
                while let Some(msg) = asset_log_rx.recv().await {
                    on_log(&msg);
                }
            };
            let (asset_res, ()) = tokio::join!(asset_pool_fut, asset_log_fut);
            asset_res?;
        }

        check_physical_ancestry(assets_dir, &asset_marker, true)?;
        write_atomic_file(&asset_marker, current_iso8601_utc().into_bytes()).await?;
        on_log(&format!(
            "[Bootstrap] All {} official asset objects verified.",
            unique_by_hash.len()
        ));
        Ok(())
    }
}
