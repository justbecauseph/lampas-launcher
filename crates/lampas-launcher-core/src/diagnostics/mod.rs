pub mod metadata;
pub mod scrubber;

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow, bail};
use regex::Regex;
use serde::Deserialize;
use url::Url;
use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipWriter};

use crate::mc_runtime::internal::{is_reparse_or_symlink, write_atomic_file_sync};
use crate::platform_win;
use crate::policy_config::{
    TransportKind, TransportPolicyOptions, normalize_portal_url, validate_transport_url,
};
use crate::types::{
    DiagnosticExportResult, DiagnosticUploadResult, LAUNCHER_VERSION, LauncherConfig,
};

pub use metadata::{
    DIAGNOSTIC_SCHEMA_VERSION, DiagnosticMetadata, DiagnosticPackMetadata,
    DiagnosticSettingsMetadata, build_diagnostic_metadata, detect_os_gpu_fallback,
    detect_total_ram_mb, parse_gpu_from_log_text, parse_proc_meminfo_total_mb, probe_java_metadata,
    read_pack_metadata,
};
pub use scrubber::{
    DiagnosticFileKind, MAX_DIAGNOSTIC_LINE_BYTES, ScrubContext, scrub_diagnostic_line,
    scrub_diagnostic_text,
};

pub const MAX_LAUNCHER_LOG_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_LATEST_LOG_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_CRASH_FILE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_CRASH_FILES: usize = 3;
pub const MAX_DIAGNOSTIC_ZIP_BYTES: usize = 8 * 1024 * 1024;
pub const DIAGNOSTIC_UPLOAD_TIMEOUT_SECS: u64 = 60;
const MAX_UPLOAD_RESPONSE_BYTES: usize = 64 * 1024;

static HS_ERR_NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^hs_err_pid\d+\.log$").expect("valid hs_err regex"));

static DIAGNOSTIC_UPLOAD_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(DIAGNOSTIC_UPLOAD_TIMEOUT_SECS))
        .user_agent(format!("Lampas-Launcher/{LAUNCHER_VERSION}"))
        .build()
        .expect("diagnostic upload HTTP client")
});

#[derive(Debug, Clone)]
pub struct DiagnosticBundleLimits {
    pub max_launcher_log_bytes: usize,
    pub max_latest_log_bytes: usize,
    pub max_crash_file_bytes: usize,
    pub max_crash_files: usize,
    pub max_zip_bytes: usize,
}

impl Default for DiagnosticBundleLimits {
    fn default() -> Self {
        Self {
            max_launcher_log_bytes: MAX_LAUNCHER_LOG_BYTES,
            max_latest_log_bytes: MAX_LATEST_LOG_BYTES,
            max_crash_file_bytes: MAX_CRASH_FILE_BYTES,
            max_crash_files: MAX_CRASH_FILES,
            max_zip_bytes: MAX_DIAGNOSTIC_ZIP_BYTES,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AssembledDiagnosticBundle {
    pub zip_bytes: Vec<u8>,
    pub file_count: usize,
    pub metadata: DiagnosticMetadata,
}

#[derive(Debug, Clone)]
struct CrashCandidate {
    path: PathBuf,
    filename: String,
    from_root: bool,
    kind: DiagnosticFileKind,
    modified: SystemTime,
}

fn is_safe_regular_dir(dir: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return false;
    };
    !is_reparse_or_symlink(&meta) && meta.is_dir()
}

fn read_bounded_tail(path: &Path, max_bytes: usize) -> Option<String> {
    if max_bytes == 0 {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if is_reparse_or_symlink(&meta) || !meta.is_file() {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let file_len = meta.len();
    let truncated = file_len > max_bytes as u64;
    if truncated {
        let start = file_len.saturating_sub(max_bytes as u64);
        file.seek(SeekFrom::Start(start)).ok()?;
    }
    let mut buf = Vec::with_capacity((file_len as usize).min(max_bytes));
    file.take(max_bytes as u64).read_to_end(&mut buf).ok()?;
    let raw = String::from_utf8_lossy(&buf);
    if truncated {
        // Drop potentially partial leading line after seeking into the middle of the file.
        if let Some(idx) = raw.find('\n') {
            return Some(format!(
                "[...truncated earlier log bytes...]\n{}",
                &raw[idx + 1..]
            ));
        }
        return Some(format!("[...truncated earlier log bytes...]\n{raw}"));
    }
    Some(raw.into_owned())
}

fn read_bounded_head(path: &Path, max_bytes: usize) -> Option<String> {
    if max_bytes == 0 {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if is_reparse_or_symlink(&meta) || !meta.is_file() {
        return None;
    }
    let file = File::open(path).ok()?;
    let file_len = meta.len();
    let truncated = file_len > max_bytes as u64;
    let mut buf = Vec::with_capacity((file_len as usize).min(max_bytes));
    file.take(max_bytes as u64).read_to_end(&mut buf).ok()?;
    let raw = String::from_utf8_lossy(&buf);
    if truncated {
        if let Some(idx) = raw.rfind('\n') {
            return Some(format!(
                "{}\n[...truncated remaining bytes...]\n",
                &raw[..idx]
            ));
        }
        return Some(format!("{raw}\n[...truncated remaining bytes...]\n"));
    }
    Some(raw.into_owned())
}

fn classify_crash_filename(name: &str) -> Option<DiagnosticFileKind> {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("crash-") && lower.ends_with(".txt") {
        Some(DiagnosticFileKind::CrashReport)
    } else if HS_ERR_NAME_RE.is_match(name) {
        Some(DiagnosticFileKind::HsErrLog)
    } else {
        None
    }
}

fn discover_crash_files(resolved_game_dir: &Path, max_files: usize) -> Vec<CrashCandidate> {
    if max_files == 0 {
        return Vec::new();
    }
    let dirs = [
        (resolved_game_dir.join("crash-reports"), false),
        (resolved_game_dir.to_path_buf(), true),
    ];

    let mut candidates = Vec::new();
    for (dir, from_root) in dirs {
        if !is_safe_regular_dir(&dir) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name_os = entry.file_name();
            let Some(name) = name_os.to_str() else {
                continue;
            };
            let Some(kind) = classify_crash_filename(name) else {
                continue;
            };
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_reparse_or_symlink(&meta) || !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            candidates.push(CrashCandidate {
                path,
                filename: name.to_string(),
                from_root,
                kind,
                modified,
            });
        }
    }

    candidates.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.filename.cmp(&a.filename))
    });
    candidates.truncate(max_files);
    candidates
}

fn build_zip_bytes(entries: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    let cursor = Cursor::new(Vec::new());
    let mut writer = ZipWriter::new(cursor);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    for (name, data) in entries {
        writer
            .start_file(*name, options)
            .with_context(|| format!("Failed to start zip entry '{name}'"))?;
        writer
            .write_all(data)
            .with_context(|| format!("Failed to write zip entry '{name}'"))?;
    }

    let cursor = writer
        .finish()
        .context("Failed to finalize diagnostic zip archive")?;
    Ok(cursor.into_inner())
}

fn truncate_text_tail_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    if max_bytes == 0 {
        return String::new();
    }
    let mut start = text.len().saturating_sub(max_bytes);
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    let slice = &text[start..];
    if let Some(nl) = slice.find('\n') {
        format!(
            "[...truncated to fit bundle limit...]\n{}",
            &slice[nl + 1..]
        )
    } else {
        format!("[...truncated to fit bundle limit...]\n{slice}")
    }
}

fn truncate_text_head_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    if max_bytes == 0 {
        return String::new();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let slice = &text[..end];
    if let Some(nl) = slice.rfind('\n') {
        format!("{}\n[...truncated to fit bundle limit...]\n", &slice[..nl])
    } else {
        format!("{slice}\n[...truncated to fit bundle limit...]\n")
    }
}

/// Assembles a scrubbed, compressed diagnostic `.zip` bundle in memory.
pub async fn assemble_diagnostic_bundle(
    user_data_dir: &Path,
    cfg: &LauncherConfig,
) -> Result<AssembledDiagnosticBundle> {
    assemble_diagnostic_bundle_with_options(
        user_data_dir,
        cfg,
        ScrubContext::from_env(),
        DiagnosticBundleLimits::default(),
    )
    .await
}

pub async fn assemble_diagnostic_bundle_with_options(
    user_data_dir: &Path,
    cfg: &LauncherConfig,
    scrub_ctx: ScrubContext,
    limits: DiagnosticBundleLimits,
) -> Result<AssembledDiagnosticBundle> {
    let resolved_game_dir = platform_win::resolve_store_game_dir(Path::new(&cfg.game_dir));
    let (java_version, java_source) =
        probe_java_metadata(&resolved_game_dir, cfg.java_path.as_deref()).await;

    let user_data_dir = user_data_dir.to_path_buf();
    let cfg = cfg.clone();

    tokio::task::spawn_blocking(move || {
        assemble_diagnostic_bundle_sync(
            &user_data_dir,
            &resolved_game_dir,
            &cfg,
            java_version,
            java_source,
            &scrub_ctx,
            &limits,
        )
    })
    .await
    .map_err(|e| anyhow!("Diagnostic bundle worker failed: {e}"))?
}

fn assemble_diagnostic_bundle_sync(
    user_data_dir: &Path,
    resolved_game_dir: &Path,
    cfg: &LauncherConfig,
    java_version: Option<u32>,
    java_source: String,
    scrub_ctx: &ScrubContext,
    limits: &DiagnosticBundleLimits,
) -> Result<AssembledDiagnosticBundle> {
    // 1. Read & scrub launcher.log
    let launcher_logs_dir = user_data_dir.join("logs");
    let launcher_log = if is_safe_regular_dir(&launcher_logs_dir) {
        read_bounded_tail(
            &launcher_logs_dir.join("launcher.log"),
            limits.max_launcher_log_bytes,
        )
        .map(|raw| scrub_diagnostic_text(&raw, DiagnosticFileKind::LauncherLog, scrub_ctx))
    } else {
        None
    };

    // 2. Read & scrub Minecraft latest.log
    let mc_logs_dir = resolved_game_dir.join("logs");
    let latest_log = if is_safe_regular_dir(&mc_logs_dir) {
        read_bounded_tail(&mc_logs_dir.join("latest.log"), limits.max_latest_log_bytes)
            .map(|raw| scrub_diagnostic_text(&raw, DiagnosticFileKind::LatestLog, scrub_ctx))
    } else {
        None
    };

    // 3. Discover, read & scrub newest up to N crash files
    let crash_candidates = discover_crash_files(resolved_game_dir, limits.max_crash_files);
    let mut used_crash_names: HashSet<String> = HashSet::new();
    let mut crash_entries: Vec<(String, DiagnosticFileKind, String)> = Vec::new();
    for cand in crash_candidates {
        let Some(raw) = read_bounded_head(&cand.path, limits.max_crash_file_bytes) else {
            continue;
        };
        let scrubbed = scrub_diagnostic_text(&raw, cand.kind, scrub_ctx);
        let mut entry_name = format!("crashes/{}", cand.filename);
        if !used_crash_names.insert(entry_name.to_ascii_lowercase()) {
            let prefix = if cand.from_root { "root-" } else { "dup-" };
            entry_name = format!("crashes/{prefix}{}", cand.filename);
            used_crash_names.insert(entry_name.to_ascii_lowercase());
        }
        crash_entries.push((entry_name, cand.kind, scrubbed));
    }

    // 4. Parse GPU from redacted latest.log or crash-*.txt, then assemble allowlisted metadata.json
    let mut gpu_from_logs = latest_log.as_deref().and_then(parse_gpu_from_log_text);
    if gpu_from_logs.is_none() {
        for (_, kind, content) in &crash_entries {
            if *kind == DiagnosticFileKind::CrashReport
                && let Some(gpu) = parse_gpu_from_log_text(content)
            {
                gpu_from_logs = Some(gpu);
                break;
            }
        }
    }

    let metadata = build_diagnostic_metadata(
        cfg,
        resolved_game_dir,
        java_version,
        java_source,
        gpu_from_logs,
        scrub_ctx,
    );
    let metadata_json = serde_json::to_string_pretty(&metadata)
        .context("Failed to serialize diagnostic metadata")?;

    // 5. Build dynamic list of text files (metadata.json is always kept intact)
    let mut optional_files: Vec<(String, bool, String)> = Vec::new();
    if let Some(content) = launcher_log {
        optional_files.push(("logs/launcher.log".to_string(), true, content));
    }
    if let Some(content) = latest_log {
        optional_files.push(("logs/latest.log".to_string(), true, content));
    }
    for (entry_name, _, content) in crash_entries {
        optional_files.push((entry_name, false, content));
    }

    // 6. Compress and strictly enforce max_zip_bytes (8 MiB default)
    let mut zip_bytes = pack_entries(&metadata_json, &optional_files)?;
    let mut shrink_round = 0usize;
    while zip_bytes.len() > limits.max_zip_bytes && shrink_round < 16 {
        shrink_round += 1;
        let mut shrank_any = false;
        for (_, keep_tail, content) in &mut optional_files {
            if content.len() > 4096 {
                let target = content.len() / 2;
                *content = if *keep_tail {
                    truncate_text_tail_bytes(content, target)
                } else {
                    truncate_text_head_bytes(content, target)
                };
                shrank_any = true;
            }
        }
        if !shrank_any && optional_files.pop().is_none() {
            break;
        }
        zip_bytes = pack_entries(&metadata_json, &optional_files)?;
    }

    if zip_bytes.len() > limits.max_zip_bytes {
        bail!(
            "Diagnostic bundle exceeds the maximum compressed size limit ({} bytes > {} bytes).",
            zip_bytes.len(),
            limits.max_zip_bytes
        );
    }

    let file_count = 1 + optional_files.len();
    Ok(AssembledDiagnosticBundle {
        zip_bytes,
        file_count,
        metadata,
    })
}

fn pack_entries(metadata_json: &str, optional_files: &[(String, bool, String)]) -> Result<Vec<u8>> {
    let mut entries: Vec<(&str, &[u8])> = Vec::with_capacity(1 + optional_files.len());
    entries.push(("metadata.json", metadata_json.as_bytes()));
    for (name, _, content) in optional_files {
        entries.push((name.as_str(), content.as_bytes()));
    }
    build_zip_bytes(&entries)
}

pub fn write_diagnostic_zip(
    dest_path: &Path,
    bundle: &AssembledDiagnosticBundle,
) -> Result<DiagnosticExportResult> {
    if dest_path.as_os_str().is_empty() {
        bail!("Destination path must not be empty.");
    }
    if let Ok(meta) = fs::symlink_metadata(dest_path) {
        if is_reparse_or_symlink(&meta) {
            bail!("Refusing to overwrite symlink or reparse point at destination path.");
        }
        if meta.is_dir() {
            bail!("Destination path is a directory, expected a .zip file path.");
        }
    }
    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        if let Ok(meta) = fs::symlink_metadata(parent)
            && is_reparse_or_symlink(&meta)
        {
            bail!("Refusing to write into symlink or reparse point directory.");
        }
        fs::create_dir_all(parent).with_context(|| {
            format!("Failed to create destination folder '{}'", parent.display())
        })?;
    }

    write_atomic_file_sync(dest_path, &bundle.zip_bytes)
        .map_err(|e| anyhow!("Failed to write diagnostic zip: {e}"))?;

    Ok(DiagnosticExportResult {
        path: dest_path.to_string_lossy().into_owned(),
        size_bytes: bundle.zip_bytes.len() as u64,
        file_count: bundle.file_count,
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PortalDiagnosticUploadResponse {
    id: String,
    expires_at: String,
}

#[derive(Debug, Deserialize)]
struct PortalErrorBody {
    error: Option<String>,
    message: Option<String>,
}

fn is_same_origin(portal: &str, target: &str) -> bool {
    let (Ok(p), Ok(t)) = (Url::parse(portal), Url::parse(target)) else {
        return false;
    };
    p.origin() == t.origin()
}

async fn read_bounded_response(mut resp: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    if let Some(cl) = resp.content_length()
        && cl > limit as u64
    {
        bail!("Lampas Portal response exceeded size limit.");
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .context("Failed to read response from Lampas Portal")?
    {
        if out.len() + chunk.len() > limit {
            bail!("Lampas Portal response exceeded size limit.");
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn extract_short_error_detail(body: &[u8]) -> Option<String> {
    let parsed: PortalErrorBody = serde_json::from_slice(body).ok()?;
    let raw = parsed.error.or(parsed.message)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut clean = scrub_diagnostic_line(trimmed, &ScrubContext::from_env());
    if clean.len() > 180 {
        let mut end = 180;
        while end > 0 && !clean.is_char_boundary(end) {
            end -= 1;
        }
        clean.truncate(end);
    }
    Some(clean)
}

/// Uploads a pre-assembled diagnostic `.zip` bundle to `<portal_url>/api/launcher/diagnostics`.
/// Enforces same-origin validation, disables redirects, and requires an active Portal bearer token.
pub async fn upload_diagnostic_zip(
    portal_url: &str,
    bearer_token: &str,
    bundle: &AssembledDiagnosticBundle,
) -> Result<DiagnosticUploadResult> {
    upload_diagnostic_zip_with_client(&DIAGNOSTIC_UPLOAD_CLIENT, portal_url, bearer_token, bundle)
        .await
}

pub async fn upload_diagnostic_zip_with_client(
    no_redirect_client: &reqwest::Client,
    portal_url: &str,
    bearer_token: &str,
    bundle: &AssembledDiagnosticBundle,
) -> Result<DiagnosticUploadResult> {
    let token = bearer_token.trim();
    if token.is_empty() {
        bail!("Sign in to Lampas Portal before sending diagnostics to staff.");
    }

    let canonical_portal = normalize_portal_url(Some(portal_url))
        .map_err(|e| anyhow!("Invalid Lampas Portal URL: {e}"))?;
    let upload_url = format!("{canonical_portal}/api/launcher/diagnostics");

    let mut opts = TransportPolicyOptions::new(TransportKind::PortalAuth);
    opts.approved_origins.push(canonical_portal.clone());
    validate_transport_url(&upload_url, &opts)
        .map_err(|e| anyhow!("Diagnostic upload destination rejected: {e}"))?;

    if !is_same_origin(&canonical_portal, &upload_url) {
        bail!("Diagnostic upload refused: destination origin does not match Lampas Portal.");
    }

    if bundle.zip_bytes.len() > MAX_DIAGNOSTIC_ZIP_BYTES {
        bail!(
            "Diagnostic bundle exceeds the 8 MiB upload limit ({} bytes).",
            bundle.zip_bytes.len()
        );
    }
    if !bundle.zip_bytes.starts_with(b"PK\x03\x04") {
        bail!("Diagnostic bundle is not a valid ZIP archive.");
    }

    let resp = no_redirect_client
        .post(&upload_url)
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
        .header(reqwest::header::CONTENT_TYPE, "application/zip")
        .body(bundle.zip_bytes.clone())
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                anyhow!("Uploading diagnostics timed out. Check your connection or save the .zip locally.")
            } else {
                anyhow!("Could not reach Lampas Portal to upload diagnostics: {e}")
            }
        })?;

    let status = resp.status().as_u16();
    if (300..400).contains(&status) {
        bail!(
            "Diagnostic upload rejected: Lampas Portal returned an unexpected redirect (HTTP {status})."
        );
    }

    let body = read_bounded_response(resp, MAX_UPLOAD_RESPONSE_BYTES).await?;
    match status {
        201 => {
            let parsed: PortalDiagnosticUploadResponse = serde_json::from_slice(&body)
                .context("Lampas Portal returned an unexpected diagnostic upload response.")?;
            let id = parsed.id.trim().to_string();
            let expires_at = parsed.expires_at.trim().to_string();
            if id.is_empty() || expires_at.is_empty() {
                bail!("Lampas Portal response was missing diagnostic reference ID or expiry.");
            }
            Ok(DiagnosticUploadResult {
                id,
                expires_at,
                size_bytes: bundle.zip_bytes.len() as u64,
                file_count: bundle.file_count,
            })
        }
        401 => bail!(
            "Your Lampas Portal session expired. Please sign in again before sending diagnostics."
        ),
        413 => bail!(
            "Diagnostic bundle was too large for Lampas Portal (HTTP 413). Try saving the .zip locally instead."
        ),
        429 => bail!(
            "You have sent too many diagnostic bundles recently. Please wait and try again later, or save the .zip locally."
        ),
        _ => {
            if let Some(detail) = extract_short_error_detail(&body) {
                bail!(
                    "Lampas Portal could not accept the diagnostic bundle (HTTP {status}): {detail}"
                );
            }
            bail!("Lampas Portal could not accept the diagnostic bundle (HTTP {status}).");
        }
    }
}
