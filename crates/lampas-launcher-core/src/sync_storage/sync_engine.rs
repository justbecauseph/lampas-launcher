use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config_patch::{
    AppliedConfigPatchState, ConfigPatch, ReconcileOptions, reconcile_config_patches,
};
use crate::types::{
    CustomClientMod, InstallationState, InstalledFileEntry, InstalledRuntimeInfo, LoaderSpec,
    ModCatalogEntry, ModKind, ModSide, ModSource, ReleaseDescriptor, SyncProgress, SyncResult,
    SyncStatus,
};

use super::file_transfer::{
    HashAlgorithm, TRANSFER_LIMITS, download_verified, is_reparse_or_symlink,
    place_seed_file_if_absent, run_bounded_pool, write_atomic_file,
};
use super::sync_safety::{SyncBlockReason, SyncSafety};

pub const MAX_SUPPORTED_PROTOCOL: u32 = 3;
const DOWNLOAD_CONCURRENCY: usize = 6;
const HASH_CHECK_CONCURRENCY: usize = 8;

const PROTECTED_PLAYER_DATA_DIRS: &[&str] = &["saves", "screenshots", "logs", "crash-reports"];
const PROTECTED_PLAYER_DATA_FILES: &[&str] = &[
    "options.txt",
    "servers.dat",
    "usercache.json",
    "hotbar.nbt",
    "realms_persistence.json",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestFileHashes {
    pub sha256: String,
    #[serde(default)]
    pub sha1: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestDownloadInfo {
    pub url: String,
    #[serde(default)]
    pub provider: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestFileEntry {
    pub path: String,
    pub hashes: ManifestFileHashes,
    pub size: u64,
    pub download: ManifestDownloadInfo,
    pub policy: String,
    #[serde(default)]
    pub side: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestModEntry {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub side: Option<ModSide>,
    #[serde(default)]
    pub categories: Option<Vec<String>>,
    #[serde(default)]
    pub kind: Option<ModKind>,
    #[serde(default)]
    pub optional: Option<bool>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientManifest {
    #[serde(default)]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub protocol: Option<u32>,
    pub pack: String,
    pub version: String,
    #[serde(default)]
    pub minecraft: Option<String>,
    #[serde(default)]
    pub loader: Option<LoaderSpec>,
    pub files: Vec<ManifestFileEntry>,
    #[serde(default)]
    pub mods: Vec<ManifestModEntry>,
    #[serde(default)]
    pub config_patches: Vec<ConfigPatch>,
}

#[derive(Debug, Clone)]
pub struct CatalogSearchItem {
    pub entry: ModCatalogEntry,
    pub search_key: String,
}

pub fn is_optional_manifest_mod(m: &ManifestModEntry) -> bool {
    m.side == Some(ModSide::Client) && m.optional.unwrap_or(true)
}

pub fn build_mod_catalog(
    manifest: &ClientManifest,
    disabled_mod_ids: &HashSet<String>,
    custom_mods: &[CustomClientMod],
) -> Vec<CatalogSearchItem> {
    let mut items = Vec::with_capacity(manifest.mods.len() + custom_mods.len());
    for m in &manifest.mods {
        let can_disable = is_optional_manifest_mod(m);
        let enabled = !(can_disable && disabled_mod_ids.contains(&m.id));
        let entry = ModCatalogEntry {
            id: m.id.clone(),
            name: m.name.clone(),
            filename: m.filename.clone(),
            description: m.description.clone(),
            side: m.side.unwrap_or(ModSide::Both),
            categories: m.categories.clone(),
            source: ModSource::Official,
            kind: m.kind.or(Some(ModKind::Mod)),
            enabled,
            can_disable,
            size: m.size,
            icon_url: m.icon_url.clone(),
            source_url: m.source_url.clone(),
        };
        let search_key = format!(
            "{} {} {} {}",
            entry.id,
            entry.name.as_deref().unwrap_or(""),
            entry.filename.as_deref().unwrap_or(""),
            entry.description.as_deref().unwrap_or("")
        )
        .to_ascii_lowercase();
        items.push(CatalogSearchItem { entry, search_key });
    }
    for cm in custom_mods {
        let entry = ModCatalogEntry {
            id: format!("custom:{}", cm.filename),
            name: Some(cm.filename.clone()),
            filename: Some(cm.filename.clone()),
            description: None,
            side: ModSide::Client,
            categories: None,
            source: ModSource::Custom,
            kind: Some(ModKind::Mod),
            enabled: cm.enabled,
            can_disable: true,
            size: Some(cm.size),
            icon_url: None,
            source_url: None,
        };
        let search_key = cm.filename.to_ascii_lowercase();
        items.push(CatalogSearchItem { entry, search_key });
    }
    items
}

pub fn search_mod_catalog<'a>(
    items: &'a [CatalogSearchItem],
    query: &str,
) -> Vec<&'a ModCatalogEntry> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return items.iter().map(|i| &i.entry).collect();
    }
    items
        .iter()
        .filter(|i| i.search_key.contains(&q))
        .map(|i| &i.entry)
        .collect()
}

pub fn canonicalize_rel_path(rel: &str) -> Result<String> {
    if rel.is_empty() || rel.chars().any(|c| c.is_control()) {
        bail!("Invalid path '{rel}'");
    }
    let normalized = rel.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains("//") || normalized.contains(':') {
        bail!("Unsafe path '{rel}'");
    }
    let parts: Vec<&str> = normalized.split('/').collect();
    for p in &parts {
        if p.is_empty()
            || *p == "."
            || *p == ".."
            || matches!(*p, "__proto__" | "constructor" | "prototype")
        {
            bail!("Unsafe path segment '{p}' in '{rel}'");
        }
    }
    Ok(parts.join("/"))
}

pub fn is_protected_player_data(canonical: &str) -> bool {
    let lower = canonical.to_ascii_lowercase();
    if PROTECTED_PLAYER_DATA_FILES.contains(&lower.as_str()) {
        return true;
    }
    let first = lower.split('/').next().unwrap_or("");
    PROTECTED_PLAYER_DATA_DIRS.contains(&first)
}

pub fn is_preserved_seed_file(canonical: &str, policy: &str) -> bool {
    policy == "PRESERVE" && matches!(canonical, "options.txt" | "servers.dat")
}

fn compute_sha256_file(path: &Path) -> Result<(u64, String, f64)> {
    let meta = std::fs::symlink_metadata(path)?;
    if is_reparse_or_symlink(&meta) || !meta.is_file() {
        bail!("Refusing non-regular file '{}'", path.display());
    }
    let bytes = std::fs::read(path)?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let hex = format!("{:x}", hasher.finalize());
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0);
    Ok((meta.len(), hex, mtime_ms))
}

fn file_mtime_ms(meta: &std::fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

pub(crate) fn now_utc_iso() -> String {
    let dur = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let total_secs = dur.as_secs();
    let millis = dur.subsec_millis();

    let days = (total_secs / 86_400) as i64;
    let secs_of_day = total_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let min = (secs_of_day % 3_600) / 60;
    let sec = secs_of_day % 60;

    // Howard Hinnant's civil_from_days algorithm (days since 1970-01-01)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}.{millis:03}Z")
}

fn path_key(rel: &str) -> String {
    #[cfg(windows)]
    {
        rel.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        rel.to_string()
    }
}

pub fn get_installed_runtime(game_dir: &Path) -> Option<InstalledRuntimeInfo> {
    let release_path = game_dir.join(".lampas").join("release.json");
    let raw = std::fs::read_to_string(release_path).ok()?;
    let rel: ReleaseDescriptor = serde_json::from_str(&raw).ok()?;
    Some(InstalledRuntimeInfo {
        version: Some(rel.version),
        minecraft: rel.minecraft,
        loader: rel.loader,
        launch: rel.launch,
    })
}

pub type SyncProgressCallback = Arc<dyn Fn(SyncProgress) + Send + Sync>;

pub struct SyncOptions<'a> {
    pub game_dir: &'a Path,
    pub release: &'a ReleaseDescriptor,
    pub manifest: &'a ClientManifest,
    pub base_url: &'a str,
    pub full_repair: bool,
    pub disabled_mod_ids: &'a HashSet<String>,
    pub custom_mod_filenames: &'a HashSet<String>,
    pub custom_shader_packs: Vec<String>,
    pub custom_resource_packs: Vec<String>,
    pub defer_clear_integrity_hold: bool,
    pub progress_cb: Option<SyncProgressCallback>,
}

pub struct LauncherSync;

impl LauncherSync {
    pub async fn sync_pack(client: &reqwest::Client, opts: SyncOptions<'_>) -> Result<SyncResult> {
        if opts.release.protocol > MAX_SUPPORTED_PROTOCOL {
            bail!(
                "Unsupported release protocol {} (max {})",
                opts.release.protocol,
                MAX_SUPPORTED_PROTOCOL
            );
        }
        if let Some(m_proto) = opts.manifest.protocol
            && (m_proto == 0 || m_proto > MAX_SUPPORTED_PROTOCOL)
        {
            bail!(
                "Unsupported manifest protocol {} (max {})",
                m_proto,
                MAX_SUPPORTED_PROTOCOL
            );
        }
        if let Some(m_mc) = &opts.manifest.minecraft
            && m_mc != &opts.release.minecraft
        {
            bail!(
                "Release/manifest minecraft mismatch: {} vs {}",
                opts.release.minecraft,
                m_mc
            );
        }
        if let Some(m_loader) = &opts.manifest.loader
            && (m_loader.loader_type != opts.release.loader.loader_type
                || m_loader.version != opts.release.loader.version)
        {
            bail!("Release/manifest loader mismatch");
        }

        if !opts.full_repair && SyncSafety::has_integrity_block(opts.game_dir) {
            bail!("Sync blocked by INTEGRITY hold; run Repair game files");
        }
        if opts.full_repair {
            SyncSafety::record_block(
                opts.game_dir,
                SyncBlockReason::Integrity,
                "Full repair in progress",
                now_utc_iso(),
            )?;
        }

        let lampas_dir = opts.game_dir.join(".lampas");
        std::fs::create_dir_all(&lampas_dir)?;

        let state_path = lampas_dir.join("installation.json");
        let prev_state: InstallationState = std::fs::read_to_string(&state_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| InstallationState {
                pack: opts.release.pack.clone(),
                version: opts.release.version.clone(),
                installed_at: now_utc_iso(),
                sync_generation: opts.release.sync_generation.clone(),
                release_version: Some(opts.release.version.clone()),
                managed_resource_packs: None,
                applied_config_patches: Some(BTreeMap::new()),
                files: BTreeMap::new(),
                extra: BTreeMap::new(),
            });

        if let Some(ref cb) = opts.progress_cb {
            cb(SyncProgress {
                status: if opts.full_repair {
                    SyncStatus::Repairing
                } else {
                    SyncStatus::Checking
                },
                message: "Checking installed files...".to_string(),
                current_file: None,
                files_completed: 0,
                total_files: opts.manifest.files.len() as u64,
                percent: 0.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            });
        }

        // Validate disabled mod IDs against optional client mods in manifest
        let mut validated_disabled_ids: HashSet<String> = HashSet::new();
        let mut disabled_filenames: HashSet<String> = HashSet::new();
        for m in &opts.manifest.mods {
            if is_optional_manifest_mod(m) && opts.disabled_mod_ids.contains(&m.id) {
                validated_disabled_ids.insert(m.id.clone());
                if let Some(filename) = &m.filename {
                    disabled_filenames.insert(path_key(filename));
                }
            }
        }

        // Canonicalize & validate all manifest file paths, filtering disabled optional client mods
        let mut manifest_entries: Vec<(String, ManifestFileEntry)> =
            Vec::with_capacity(opts.manifest.files.len());
        let mut manifest_paths: HashSet<String> = HashSet::new();
        for f in &opts.manifest.files {
            let canonical = canonicalize_rel_path(&f.path)?;
            if let Some(basename) = Path::new(&canonical).file_name().and_then(|n| n.to_str())
                && disabled_filenames.contains(&path_key(basename))
            {
                continue;
            }
            if is_protected_player_data(&canonical)
                && !is_preserved_seed_file(&canonical, &f.policy)
            {
                bail!("Manifest targets protected player data path '{canonical}'");
            }
            manifest_paths.insert(path_key(&canonical));
            manifest_entries.push((canonical, f.clone()));
        }

        // Phase 1: Classify which files need downloading
        #[derive(Clone)]
        struct CheckItem {
            canonical: String,
            entry: ManifestFileEntry,
            dest_path: PathBuf,
            prev_entry: Option<InstalledFileEntry>,
            full_repair: bool,
        }

        let check_items: Vec<CheckItem> = manifest_entries
            .iter()
            .map(|(canonical, entry)| CheckItem {
                canonical: canonical.clone(),
                entry: entry.clone(),
                dest_path: opts.game_dir.join(canonical),
                prev_entry: prev_state.files.get(canonical).cloned(),
                full_repair: opts.full_repair,
            })
            .collect();

        let total_check_files = check_items.len() as u64;
        let check_done_files = Arc::new(AtomicU64::new(0));
        let check_cb = opts.progress_cb.clone();
        let is_repair = opts.full_repair;

        let check_results = run_bounded_pool(check_items, HASH_CHECK_CONCURRENCY, move |item| {
            let check_done = Arc::clone(&check_done_files);
            let check_cb = check_cb.clone();
            async move {
                let res = tokio::task::spawn_blocking(move || -> Result<_> {
                    let policy = item.entry.policy.as_str();
                    let meta = match std::fs::symlink_metadata(&item.dest_path) {
                        Ok(m) => {
                            if is_reparse_or_symlink(&m) {
                                if policy == "PRESERVE" {
                                    // PRESERVE never replaces any existing entry including symlink
                                    return Ok((item, false, None));
                                }
                                bail!("Symlink/reparse point at managed path '{}'", item.canonical);
                            }
                            if !m.is_file() {
                                bail!("Non-file entry at '{}'", item.canonical);
                            }
                            Some(m)
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                        Err(e) => return Err(e.into()),
                    };

                    if policy == "PRESERVE" {
                        Ok((item, meta.is_none(), None))
                    } else if let Some(m) = meta {
                        let mtime = file_mtime_ms(&m);
                        if !item.full_repair
                            && let Some(prev) = &item.prev_entry
                            && prev.policy == "MANAGED"
                            && prev.size == item.entry.size
                            && m.len() == item.entry.size
                            && prev.sha256.eq_ignore_ascii_case(&item.entry.hashes.sha256)
                            && prev.mtime_ms.is_some_and(|pm| (pm - mtime).abs() < 1.0)
                        {
                            let sha = prev.sha256.clone();
                            Ok((item, false, Some((m.len(), sha, mtime))))
                        } else {
                            let (sz, sha, mt) = compute_sha256_file(&item.dest_path)?;
                            if sz == item.entry.size
                                && sha.eq_ignore_ascii_case(&item.entry.hashes.sha256)
                            {
                                Ok((item, false, Some((sz, sha, mt))))
                            } else {
                                Ok((item, true, None))
                            }
                        }
                    } else {
                        Ok((item, true, None))
                    }
                })
                .await
                .context("phase 1 file check task join")??;

                let done = check_done.fetch_add(1, Ordering::Relaxed) + 1;
                if (done == total_check_files || done.is_multiple_of(8))
                    && let Some(ref cb) = check_cb
                {
                    let pct =
                        ((done as f64 / total_check_files.max(1) as f64) * 10.0).clamp(0.0, 10.0);
                    cb(SyncProgress {
                        status: if is_repair {
                            SyncStatus::Repairing
                        } else {
                            SyncStatus::Checking
                        },
                        message: if is_repair {
                            "Checking every game file".to_string()
                        } else {
                            "Checking installed files".to_string()
                        },
                        current_file: None,
                        files_completed: done,
                        total_files: total_check_files,
                        percent: pct,
                        bytes_downloaded: 0,
                        total_bytes: 0,
                    });
                }

                anyhow::Ok(res)
            }
        })
        .await?;

        let mut to_download: Vec<(String, ManifestFileEntry)> = Vec::new();
        let mut next_files: BTreeMap<String, InstalledFileEntry> = BTreeMap::new();

        for (item, needs_download, verified_info) in check_results {
            if !needs_download {
                if !is_preserved_seed_file(&item.canonical, &item.entry.policy)
                    && let Some((sz, sha, mt)) = verified_info
                {
                    next_files.insert(
                        item.canonical,
                        InstalledFileEntry {
                            sha256: sha,
                            size: sz,
                            policy: item.entry.policy,
                            mtime_ms: Some(mt),
                            verified_at: None,
                        },
                    );
                }
            } else {
                to_download.push((item.canonical, item.entry));
            }
        }

        // Phase 2: Download missing/mismatched files into .lampas/cache/sha256/<2hex>/<sha256>
        let total_dl_bytes: u64 = to_download.iter().map(|(_, e)| e.size).sum();
        let total_dl_files = to_download.len() as u64;
        let dl_done_files = Arc::new(AtomicU64::new(0));
        let dl_done_bytes = Arc::new(AtomicU64::new(0));
        let cache_root = lampas_dir.join("cache").join("sha256");

        #[derive(Clone)]
        struct DlItem {
            canonical: String,
            entry: ManifestFileEntry,
            url: String,
            cache_path: PathBuf,
        }

        let base = opts.base_url.trim_end_matches('/');
        let dl_items: Vec<DlItem> = to_download
            .iter()
            .map(|(canonical, entry)| {
                let sha = entry.hashes.sha256.to_ascii_lowercase();
                let prefix = &sha[..2.min(sha.len())];
                let cache_path = cache_root.join(prefix).join(&sha);
                let url = if entry.download.url.starts_with("http://")
                    || entry.download.url.starts_with("https://")
                {
                    entry.download.url.clone()
                } else {
                    let rel_url = entry.download.url.trim_start_matches('/');
                    format!("{base}/{rel_url}")
                };
                DlItem {
                    canonical: canonical.clone(),
                    entry: entry.clone(),
                    url,
                    cache_path,
                }
            })
            .collect();

        if !dl_items.is_empty()
            && let Some(ref cb) = opts.progress_cb
        {
            cb(SyncProgress {
                status: SyncStatus::Downloading,
                message: "Downloading pack files".to_string(),
                current_file: None,
                files_completed: 0,
                total_files: total_dl_files,
                percent: 10.0,
                bytes_downloaded: 0,
                total_bytes: total_dl_bytes,
            });
        }

        let client_ref = client.clone();
        let dl_files_counter = Arc::clone(&dl_done_files);
        let dl_bytes_counter = Arc::clone(&dl_done_bytes);
        let dl_cb = opts.progress_cb.clone();

        run_bounded_pool(dl_items.clone(), DOWNLOAD_CONCURRENCY, move |item| {
            let client = client_ref.clone();
            let dl_files = Arc::clone(&dl_files_counter);
            let dl_bytes = Arc::clone(&dl_bytes_counter);
            let dl_cb = dl_cb.clone();
            async move {
                // Reuse valid cached blob if present
                let cached_ok = item
                    .cache_path
                    .exists()
                    .then(|| compute_sha256_file(&item.cache_path).ok())
                    .flatten()
                    .is_some_and(|(sz, sha, _)| {
                        sz == item.entry.size && sha.eq_ignore_ascii_case(&item.entry.hashes.sha256)
                    });

                if !cached_ok {
                    download_verified(
                        &client,
                        &item.url,
                        &item.cache_path,
                        HashAlgorithm::Sha256,
                        &item.entry.hashes.sha256,
                        Some(item.entry.size),
                        TRANSFER_LIMITS.artifact_bytes,
                        5,
                    )
                    .await?;
                }
                let f_done = dl_files.fetch_add(1, Ordering::Relaxed) + 1;
                let b_done =
                    dl_bytes.fetch_add(item.entry.size, Ordering::Relaxed) + item.entry.size;
                if let Some(ref cb) = dl_cb {
                    let frac = if total_dl_bytes > 0 {
                        (b_done as f64 / total_dl_bytes as f64).clamp(0.0, 1.0)
                    } else {
                        (f_done as f64 / total_dl_files.max(1) as f64).clamp(0.0, 1.0)
                    };
                    cb(SyncProgress {
                        status: SyncStatus::Downloading,
                        message: "Downloading pack files".to_string(),
                        current_file: Some(item.canonical.clone()),
                        files_completed: f_done,
                        total_files: total_dl_files,
                        percent: 10.0 + frac * 75.0,
                        bytes_downloaded: b_done,
                        total_bytes: total_dl_bytes,
                    });
                }
                Ok::<_, anyhow::Error>(item)
            }
        })
        .await?;

        if let Some(ref cb) = opts.progress_cb {
            cb(SyncProgress {
                status: SyncStatus::Staging,
                message: "Installing pack files".to_string(),
                current_file: None,
                files_completed: 0,
                total_files: total_dl_files,
                percent: 85.0,
                bytes_downloaded: total_dl_bytes,
                total_bytes: total_dl_bytes,
            });
        }

        // Phase 3: Place downloaded files ONLY after all downloads succeed
        for (idx, item) in dl_items.iter().enumerate() {
            let dest = opts.game_dir.join(&item.canonical);
            let bytes = std::fs::read(&item.cache_path)
                .with_context(|| format!("reading cached blob for {}", item.canonical))?;
            if item.entry.policy == "PRESERVE" {
                place_seed_file_if_absent(&dest, &bytes)?;
                if !is_preserved_seed_file(&item.canonical, &item.entry.policy) {
                    let (sz, sha, mt) = compute_sha256_file(&dest)?;
                    next_files.insert(
                        item.canonical.clone(),
                        InstalledFileEntry {
                            sha256: sha,
                            size: sz,
                            policy: item.entry.policy.clone(),
                            mtime_ms: Some(mt),
                            verified_at: None,
                        },
                    );
                }
            } else {
                write_atomic_file(&dest, &bytes)?;
                let (sz, sha, mt) = compute_sha256_file(&dest)?;
                next_files.insert(
                    item.canonical.clone(),
                    InstalledFileEntry {
                        sha256: sha,
                        size: sz,
                        policy: item.entry.policy.clone(),
                        mtime_ms: Some(mt),
                        verified_at: None,
                    },
                );
            }
            let done = (idx + 1) as u64;
            if (done == total_dl_files || done.is_multiple_of(8))
                && let Some(ref cb) = opts.progress_cb
            {
                let frac = (done as f64 / total_dl_files.max(1) as f64).clamp(0.0, 1.0);
                cb(SyncProgress {
                    status: SyncStatus::Staging,
                    message: "Installing pack files".to_string(),
                    current_file: Some(item.canonical.clone()),
                    files_completed: done,
                    total_files: total_dl_files,
                    percent: 85.0 + frac * 13.0,
                    bytes_downloaded: total_dl_bytes,
                    total_bytes: total_dl_bytes,
                });
            }
        }

        // Phase 4: Remove obsolete MANAGED files & unmanifested jars in mods/
        let custom_mod_keys: HashSet<String> = opts
            .custom_mod_filenames
            .iter()
            .map(|n| path_key(n))
            .collect();
        let mut custom_pack_keys: HashSet<String> = HashSet::new();
        for name in &opts.custom_shader_packs {
            if let Ok(c) = canonicalize_rel_path(&format!("shaderpacks/{name}")) {
                custom_pack_keys.insert(path_key(&c));
            }
        }
        for name in &opts.custom_resource_packs {
            if let Ok(c) = canonicalize_rel_path(&format!("resourcepacks/{name}")) {
                custom_pack_keys.insert(path_key(&c));
            }
        }

        for (old_rel, old_entry) in &prev_state.files {
            let old_key = path_key(old_rel);
            let old_basename = Path::new(old_rel)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            let old_base_jar = old_basename
                .strip_suffix(".disabled")
                .unwrap_or(old_basename);
            let is_custom_mod = custom_mod_keys.contains(&path_key(old_basename))
                || custom_mod_keys.contains(&path_key(old_base_jar));
            if old_entry.policy != "MANAGED"
                || manifest_paths.contains(&old_key)
                || is_protected_player_data(old_rel)
                || is_custom_mod
                || custom_pack_keys.contains(&old_key)
            {
                continue;
            }
            let full = opts.game_dir.join(old_rel);
            if let Ok(meta) = std::fs::symlink_metadata(&full) {
                if is_reparse_or_symlink(&meta) {
                    bail!("Refusing to delete symlink at obsolete managed path '{old_rel}'");
                }
                if meta.is_file() {
                    std::fs::remove_file(&full)?;
                }
            }
        }

        let mods_dir = opts.game_dir.join("mods");
        if mods_dir.exists() {
            for entry in std::fs::read_dir(&mods_dir)? {
                let entry = entry?;
                let file_name = entry.file_name().to_string_lossy().to_string();
                let is_jar = file_name.ends_with(".jar") || file_name.ends_with(".jar.disabled");
                if !is_jar {
                    continue;
                }
                let base_jar = file_name.strip_suffix(".disabled").unwrap_or(&file_name);
                let rel_jar = format!("mods/{base_jar}");
                if manifest_paths.contains(&path_key(&rel_jar))
                    || custom_mod_keys.contains(&path_key(base_jar))
                    || custom_mod_keys.contains(&path_key(&file_name))
                {
                    continue;
                }
                let meta = std::fs::symlink_metadata(entry.path())?;
                if is_reparse_or_symlink(&meta) {
                    bail!("Refusing to delete symlink in mods/: '{file_name}'");
                }
                if meta.is_file() {
                    std::fs::remove_file(entry.path())?;
                }
            }
        }

        // Phase 4b: Reconcile required resource packs into options.txt (fail hard on integrity/IO failure)
        let current_req_packs: &[crate::types::RequiredResourcePack] = opts
            .release
            .launch
            .as_ref()
            .and_then(|l| l.required_resource_packs.as_deref())
            .unwrap_or(&[]);
        let prev_managed: &[String] = prev_state.managed_resource_packs.as_deref().unwrap_or(&[]);
        let updated_managed_packs = crate::mc_runtime::reconcile_required_resource_packs(
            opts.game_dir,
            current_req_packs,
            prev_managed,
        )
        .await?;

        // Phase 5: Config patch reconciliation
        let prev_applied: BTreeMap<String, AppliedConfigPatchState> = prev_state
            .applied_config_patches
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|(k, v)| {
                (
                    k,
                    AppliedConfigPatchState {
                        revision: v.revision,
                        applied_at: v.applied_at,
                    },
                )
            })
            .collect();
        let rec_res = reconcile_config_patches(ReconcileOptions {
            game_dir: opts.game_dir,
            patches: &opts.manifest.config_patches,
            prev_applied: &prev_applied,
            disabled_mod_ids: &validated_disabled_ids,
        })?;

        let applied_patches: BTreeMap<String, crate::types::AppliedConfigPatchState> = rec_res
            .applied_state
            .into_iter()
            .map(|(k, v)| {
                (
                    k,
                    crate::types::AppliedConfigPatchState {
                        revision: v.revision,
                        applied_at: v.applied_at,
                    },
                )
            })
            .collect();

        // Phase 6: Write .lampas/release.json and .lampas/installation.json
        let next_state = InstallationState {
            pack: opts.release.pack.clone(),
            version: opts.release.version.clone(),
            installed_at: now_utc_iso(),
            sync_generation: opts.release.sync_generation.clone(),
            release_version: Some(opts.release.version.clone()),
            managed_resource_packs: Some(updated_managed_packs),
            applied_config_patches: Some(applied_patches),
            files: next_files,
            extra: BTreeMap::new(),
        };

        write_atomic_file(
            &lampas_dir.join("release.json"),
            &serde_json::to_vec_pretty(opts.release)?,
        )?;
        write_atomic_file(&state_path, &serde_json::to_vec_pretty(&next_state)?)?;

        if opts.full_repair && !opts.defer_clear_integrity_hold {
            SyncSafety::clear_block(opts.game_dir)?;
        }

        if let Some(cb) = opts.progress_cb {
            cb(SyncProgress {
                status: SyncStatus::Complete,
                message: "Sync complete".to_string(),
                current_file: None,
                files_completed: total_dl_files,
                total_files: total_dl_files,
                percent: 100.0,
                bytes_downloaded: total_dl_bytes,
                total_bytes: total_dl_bytes,
            });
        }

        Ok(SyncResult {
            success: true,
            version: opts.release.version.clone(),
            pack_name: opts.release.pack.clone(),
            message: None,
            release: Some(opts.release.clone()),
            runtime: get_installed_runtime(opts.game_dir),
        })
    }
}
