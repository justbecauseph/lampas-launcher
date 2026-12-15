use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::StreamExt;
use rand::Rng;
use regex::Regex;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::sync::Semaphore;

use crate::types::LaunchBlockReason;

pub const JSON_LIMIT_BYTES: usize = 8 * 1024 * 1024;
pub const TEXT_LIMIT_BYTES: usize = 256 * 1024;
pub const CHECKSUM_LIMIT_BYTES: usize = 16 * 1024;
pub const ARTIFACT_LIMIT_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub const MAX_RAW_LOG_BYTES: usize = 64 * 1024;
pub const DISCARDED_LOG_RECORD: &str = "[Oversized log record discarded]";

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("{0}")]
    InvalidInput(String),

    #[error("Path containment violation: {0}")]
    PathContainment(String),

    #[error("Transfer limit exceeded for {label}: limit {limit} bytes, actual {actual} bytes")]
    TransferLimit {
        label: String,
        limit: u64,
        actual: u64,
    },

    #[error("Permanent Fabric Meta error: {0}")]
    PermanentFabricMeta(String),

    #[error("Transient Fabric Meta error: {0}")]
    TransientFabricMeta(String),

    #[error("Fabric checksum missing: {0}")]
    FabricChecksumMissing(String),

    #[error("{message}")]
    AuthRequired {
        reason: LaunchBlockReason,
        message: String,
    },

    #[error("{0}")]
    InstallationState(String),

    #[error("{0}")]
    ModPolicy(String),

    #[error("Press Play once so Minecraft creates its game options, then turn the pack on.")]
    GameOptionsMissing,

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, RuntimeError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashAlgorithm {
    Sha1,
    Sha256,
}

impl HashAlgorithm {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sha1 => "SHA-1",
            Self::Sha256 => "SHA-256",
        }
    }
}

pub fn validate_digest_string(hash: &str, algorithm: HashAlgorithm) -> Result<String> {
    let trimmed = hash.trim().to_ascii_lowercase();
    let expected_len = match algorithm {
        HashAlgorithm::Sha1 => 40,
        HashAlgorithm::Sha256 => 64,
    };
    if trimmed.len() != expected_len || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(RuntimeError::PathContainment(format!(
            "Invalid {} digest format: '{}' (expected {} hex characters)",
            algorithm.as_str(),
            hash,
            expected_len
        )));
    }
    Ok(trimmed)
}

fn is_dos_device_name(seg: &str) -> bool {
    let stem = seg.split('.').next().unwrap_or(seg);
    let lower = stem.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

pub fn canonicalize_relative_path(rel_path: &str) -> Result<String> {
    if rel_path.is_empty() {
        return Err(RuntimeError::PathContainment(
            "Relative path must be a non-empty string.".to_string(),
        ));
    }
    if rel_path.bytes().any(|b| b <= 0x1f) {
        return Err(RuntimeError::PathContainment(
            "Relative path contains prohibited control characters.".to_string(),
        ));
    }
    let trimmed = rel_path.trim();
    if trimmed.starts_with("//")
        || trimmed.starts_with("\\\\")
        || trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || (trimmed.len() >= 2
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':')
    {
        return Err(RuntimeError::PathContainment(format!(
            "Absolute or drive-rooted paths are not permitted: '{rel_path}'"
        )));
    }

    let normalized = rel_path.replace('\\', "/");
    let segments: Vec<&str> = normalized.split('/').collect();
    let mut clean: Vec<&str> = Vec::with_capacity(segments.len());

    for (i, &seg) in segments.iter().enumerate() {
        if seg.is_empty() {
            if i == 0 && segments.len() > 1 {
                return Err(RuntimeError::PathContainment(format!(
                    "Path must not start with a slash: '{rel_path}'"
                )));
            }
            if i == segments.len() - 1 {
                continue;
            }
            return Err(RuntimeError::PathContainment(format!(
                "Path contains consecutive slashes: '{rel_path}'"
            )));
        }
        if seg == "." || seg == ".." {
            return Err(RuntimeError::PathContainment(format!(
                "Path traversal segment '{seg}' is prohibited: '{rel_path}'"
            )));
        }
        if matches!(seg, "__proto__" | "constructor" | "prototype") {
            return Err(RuntimeError::PathContainment(format!(
                "Prototype-sensitive segment '{seg}' is prohibited: '{rel_path}'"
            )));
        }
        if seg.contains(':') {
            return Err(RuntimeError::PathContainment(format!(
                "Windows Alternate Data Stream notation is prohibited: '{seg}'"
            )));
        }
        if seg.ends_with('.') || seg.ends_with(' ') {
            return Err(RuntimeError::PathContainment(format!(
                "Path segment with trailing space or dot is prohibited: '{seg}'"
            )));
        }
        if is_dos_device_name(seg) {
            return Err(RuntimeError::PathContainment(format!(
                "Reserved device name is prohibited: '{seg}'"
            )));
        }
        clean.push(seg);
    }

    if clean.is_empty() {
        return Err(RuntimeError::PathContainment(
            "Path resolved to empty target.".to_string(),
        ));
    }

    Ok(clean.join("/"))
}

pub fn normalize_path_key(rel_path: &str) -> Result<String> {
    let canonical = canonicalize_relative_path(rel_path)?;
    if cfg!(windows) {
        Ok(canonical.to_ascii_lowercase())
    } else {
        Ok(canonical)
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut stack: Vec<Component<'_>> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(stack.last(), Some(Component::Normal(_))) {
                    stack.pop();
                } else if !matches!(
                    stack.last(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    stack.push(comp);
                }
            }
            _ => stack.push(comp),
        }
    }
    stack.iter().collect()
}

pub fn resolve_and_contain_path(base_dir: &Path, rel_path: &str) -> Result<PathBuf> {
    let canonical = canonicalize_relative_path(rel_path)?;
    let mut out = base_dir.to_path_buf();
    for seg in canonical.split('/') {
        out.push(seg);
    }
    Ok(out)
}

pub fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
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

pub fn is_special_file(meta: &fs::Metadata) -> bool {
    is_reparse_or_symlink(meta)
}

pub fn check_physical_ancestry(
    base_dir: &Path,
    target_path: &Path,
    disallow_symlinks: bool,
) -> Result<()> {
    let base_norm = normalize_lexical(
        &std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(base_dir),
    );
    let target_norm = normalize_lexical(
        &std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(target_path),
    );

    let rel = if cfg!(windows) {
        let base_str = base_norm.to_string_lossy().to_ascii_lowercase();
        let target_str = target_norm.to_string_lossy().to_ascii_lowercase();
        if target_str != base_str
            && !target_str.starts_with(&format!("{base_str}\\"))
            && !target_str.starts_with(&format!("{base_str}/"))
        {
            return Err(RuntimeError::PathContainment(format!(
                "Path '{}' escapes base directory '{}'",
                target_path.display(),
                base_dir.display()
            )));
        }
        let base_count = base_norm.components().count();
        target_norm
            .components()
            .skip(base_count)
            .collect::<PathBuf>()
    } else {
        target_norm
            .strip_prefix(&base_norm)
            .map_err(|_| {
                RuntimeError::PathContainment(format!(
                    "Path '{}' escapes base directory '{}'",
                    target_path.display(),
                    base_dir.display()
                ))
            })?
            .to_path_buf()
    };

    if disallow_symlinks {
        if let Ok(meta) = fs::symlink_metadata(&base_norm)
            && is_reparse_or_symlink(&meta)
        {
            return Err(RuntimeError::PathContainment(format!(
                "Prohibited symbolic link or junction at base directory: '{}'",
                base_dir.display()
            )));
        }
        let mut cursor = base_norm.clone();
        for comp in rel.components() {
            cursor.push(comp);
            match fs::symlink_metadata(&cursor) {
                Ok(meta) => {
                    if is_reparse_or_symlink(&meta) {
                        return Err(RuntimeError::PathContainment(format!(
                            "Prohibited symbolic link or junction along path: '{}'",
                            cursor.display()
                        )));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(e) => return Err(RuntimeError::Io(e)),
            }
        }
    }

    Ok(())
}

pub fn assert_subordinate_root(parent_root: &Path, child_root: &Path) -> Result<()> {
    let parent_norm = normalize_lexical(
        &std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(parent_root),
    );
    let child_norm = normalize_lexical(
        &std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(child_root),
    );

    let is_inside = if cfg!(windows) {
        let p = parent_norm.to_string_lossy().to_ascii_lowercase();
        let c = child_norm.to_string_lossy().to_ascii_lowercase();
        c.starts_with(&format!("{p}\\")) || c.starts_with(&format!("{p}/"))
    } else {
        child_norm.starts_with(&parent_norm) && child_norm != parent_norm
    };

    if !is_inside {
        return Err(RuntimeError::PathContainment(format!(
            "Subordinate root '{}' must be strictly inside '{}'",
            child_root.display(),
            parent_root.display()
        )));
    }
    check_physical_ancestry(parent_root, child_root, true)
}

pub fn check_ancestors_no_symlinks(path: &Path) -> Result<()> {
    let mut current = path.parent();
    while let Some(dir) = current {
        if dir.as_os_str().is_empty() {
            break;
        }
        if let Ok(meta) = fs::symlink_metadata(dir)
            && is_reparse_or_symlink(&meta)
        {
            return Err(RuntimeError::PathContainment(format!(
                "Cannot import from symbolic link or junction path: {}",
                path.display()
            )));
        }
        let next = dir.parent();
        if next == Some(dir) {
            break;
        }
        current = next;
    }
    Ok(())
}

pub fn hash_file_sync(path: &Path, algorithm: HashAlgorithm) -> Result<String> {
    let mut file = File::open(path)?;
    let mut buf = [0u8; 64 * 1024];
    match algorithm {
        HashAlgorithm::Sha1 => {
            let mut hasher = Sha1::new();
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            Ok(hex_encode(&hasher.finalize()))
        }
        HashAlgorithm::Sha256 => {
            let mut hasher = Sha256::new();
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            Ok(hex_encode(&hasher.finalize()))
        }
    }
}

pub async fn hash_file(path: &Path, algorithm: HashAlgorithm) -> Result<String> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || hash_file_sync(&path, algorithm))
        .await
        .map_err(|e| RuntimeError::Other(format!("Hash task failed: {e}")))?
}

pub fn hash_bytes(bytes: &[u8], algorithm: HashAlgorithm) -> String {
    match algorithm {
        HashAlgorithm::Sha1 => hex_encode(&Sha1::digest(bytes)),
        HashAlgorithm::Sha256 => hex_encode(&Sha256::digest(bytes)),
    }
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn random_suffix() -> String {
    let r: u64 = rand::rng().random();
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{}.{}.{r:016x}", std::process::id(), ts)
}

pub fn write_atomic_file_sync(dest: &Path, bytes: &[u8]) -> Result<()> {
    let parent = dest.parent().ok_or_else(|| {
        RuntimeError::InvalidInput(format!("Destination has no parent: {}", dest.display()))
    })?;
    fs::create_dir_all(parent)?;
    let file_name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let temp = parent.join(format!(".{file_name}.{}.tmp", random_suffix()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let write_res = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(e) = write_res {
        let _ = fs::remove_file(&temp);
        return Err(RuntimeError::Io(e));
    }
    if let Err(e) = replace_file_sync(&temp, dest) {
        let _ = fs::remove_file(&temp);
        return Err(e);
    }
    Ok(())
}

pub async fn write_atomic_file(dest: &Path, bytes: Vec<u8>) -> Result<()> {
    let dest = dest.to_path_buf();
    tokio::task::spawn_blocking(move || write_atomic_file_sync(&dest, &bytes))
        .await
        .map_err(|e| RuntimeError::Other(format!("Atomic write task failed: {e}")))?
}

pub fn copy_atomic_sync(src: &Path, dest: &Path) -> Result<()> {
    let bytes = fs::read(src)?;
    write_atomic_file_sync(dest, &bytes)
}

pub async fn copy_atomic(src: &Path, dest: &Path) -> Result<()> {
    let src = src.to_path_buf();
    let dest = dest.to_path_buf();
    tokio::task::spawn_blocking(move || copy_atomic_sync(&src, &dest))
        .await
        .map_err(|e| RuntimeError::Other(format!("Atomic copy task failed: {e}")))?
}

fn replace_file_sync(temp: &Path, dest: &Path) -> Result<()> {
    match fs::rename(temp, dest) {
        Ok(()) => Ok(()),
        Err(err) => {
            #[cfg(windows)]
            {
                if dest.exists() {
                    let backup = dest.with_extension(format!("previous.{}", random_suffix()));
                    fs::rename(dest, &backup)?;
                    match fs::rename(temp, dest) {
                        Ok(()) => {
                            let _ = fs::remove_file(&backup);
                            return Ok(());
                        }
                        Err(e2) => {
                            let _ = fs::rename(&backup, dest);
                            return Err(RuntimeError::Io(e2));
                        }
                    }
                }
            }
            Err(RuntimeError::Io(err))
        }
    }
}

const ALLOWED_RUNTIME_HOSTS: &[&str] = &[
    "meta.fabricmc.net",
    "maven.fabricmc.net",
    "piston-meta.mojang.com",
    "piston-data.mojang.com",
    "libraries.minecraft.net",
    "resources.download.minecraft.net",
    "launchermeta.mojang.com",
];

fn is_loopback_host(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    h.eq_ignore_ascii_case("localhost") || h == "127.0.0.1" || h == "::1"
}

fn is_forbidden_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
        }
        std::net::IpAddr::V6(v6) => {
            v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

pub fn validate_runtime_url(raw_url: &str) -> Result<url::Url> {
    let parsed = url::Url::parse(raw_url)
        .map_err(|e| RuntimeError::InvalidInput(format!("Invalid runtime URL '{raw_url}': {e}")))?;
    let host = parsed.host_str().ok_or_else(|| {
        RuntimeError::InvalidInput(format!("Runtime URL missing host: '{raw_url}'"))
    })?;
    let loopback = is_loopback_host(host);
    match parsed.scheme() {
        "https" => {}
        "http" if loopback => {}
        other => {
            return Err(RuntimeError::InvalidInput(format!(
                "Runtime URL scheme '{other}' is not permitted: '{raw_url}'"
            )));
        }
    }
    if !loopback {
        let stripped = host.trim_start_matches('[').trim_end_matches(']');
        if let Ok(ip) = stripped.parse::<std::net::IpAddr>()
            && (is_forbidden_ip(ip) || ip.is_loopback())
        {
            return Err(RuntimeError::InvalidInput(format!(
                "Runtime URL IP '{host}' is not permitted."
            )));
        }
        let lower = host.to_ascii_lowercase();
        if !ALLOWED_RUNTIME_HOSTS
            .iter()
            .any(|&allowed| lower == allowed)
        {
            return Err(RuntimeError::InvalidInput(format!(
                "Runtime URL host '{host}' is not on the runtime allowlist."
            )));
        }
    }
    Ok(parsed)
}

fn runtime_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 4 {
            return attempt.error("Too many redirects");
        }
        let next_url = attempt.url().as_str();
        if let Err(e) = validate_runtime_url(next_url) {
            return attempt.error(e);
        }
        attempt.follow()
    })
}

static RUNTIME_HTTP_CLIENT: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .redirect(runtime_redirect_policy())
        .user_agent(format!(
            "Lampas-Launcher/{}",
            crate::types::LAUNCHER_VERSION
        ))
        .build()
        .expect("runtime http client")
});

pub fn build_http_client(timeout: Duration) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(timeout)
        .redirect(runtime_redirect_policy())
        .user_agent(format!(
            "Lampas-Launcher/{}",
            crate::types::LAUNCHER_VERSION
        ))
        .build()
        .map_err(RuntimeError::Http)
}

pub async fn fetch_bounded_bytes(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
) -> Result<(u16, String, Vec<u8>)> {
    validate_runtime_url(url)?;
    let resp = client.get(url).send().await?;
    let status = resp.status().as_u16();
    let status_text = resp.status().canonical_reason().unwrap_or("").to_string();
    if !resp.status().is_success() {
        return Ok((status, status_text, Vec::new()));
    }
    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        return Err(RuntimeError::TransferLimit {
            label: url.to_string(),
            limit: max_bytes as u64,
            actual: len,
        });
    }
    let mut stream = resp.bytes_stream();
    let mut out = Vec::new();
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res?;
        if out.len() + chunk.len() > max_bytes {
            return Err(RuntimeError::TransferLimit {
                label: url.to_string(),
                limit: max_bytes as u64,
                actual: (out.len() + chunk.len()) as u64,
            });
        }
        out.extend_from_slice(&chunk);
    }
    Ok((status, status_text, out))
}

pub async fn fetch_json_with_retry(url: &str) -> Result<serde_json::Value> {
    let client = &*RUNTIME_HTTP_CLIENT;
    let mut last_err = None;
    for attempt in 0..3 {
        match fetch_bounded_bytes(client, url, JSON_LIMIT_BYTES).await {
            Ok((status, _reason, bytes)) if (200..300).contains(&status) => {
                return serde_json::from_slice(&bytes)
                    .map_err(|e| RuntimeError::Other(format!("Invalid JSON from {url}: {e}")));
            }
            Ok((status, reason, _)) => {
                last_err = Some(RuntimeError::Other(format!(
                    "HTTP {status} {reason} fetching {url}"
                )));
                if (400..500).contains(&status) && status != 429 {
                    break;
                }
            }
            Err(e) => {
                last_err = Some(e);
            }
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(500 * (attempt + 1) as u64)).await;
        }
    }
    Err(last_err.unwrap_or_else(|| RuntimeError::Other(format!("Failed to fetch {url}"))))
}

pub async fn download_verified(
    url: &str,
    dest: &Path,
    algorithm: HashAlgorithm,
    expected_hash: &str,
    expected_size: Option<u64>,
    max_bytes: u64,
) -> Result<()> {
    validate_runtime_url(url)?;
    let expected_hash = validate_digest_string(expected_hash, algorithm)?;
    let parent = dest.parent().ok_or_else(|| {
        RuntimeError::InvalidInput(format!("Destination has no parent: {}", dest.display()))
    })?;
    fs::create_dir_all(parent)?;

    let client = &*RUNTIME_HTTP_CLIENT;
    let mut last_err: Option<RuntimeError> = None;

    for attempt in 0..5 {
        let file_name = dest
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("artifact");
        let temp_path = parent.join(format!(".{file_name}.{}.part", random_suffix()));

        let attempt_res = async {
            let resp = client
                .get(url)
                .send()
                .await
                .map_err(|e| (true, RuntimeError::Http(e)))?;
            let status = resp.status();
            if !status.is_success() {
                return Err((
                    status.as_u16() == 429 || status.is_server_error(),
                    RuntimeError::Other(format!("HTTP {} downloading {}", status, url)),
                ));
            }
            if let Some(len) = resp.content_length()
                && len > max_bytes
            {
                return Err((
                    false,
                    RuntimeError::TransferLimit {
                        label: file_name.to_string(),
                        limit: max_bytes,
                        actual: len,
                    },
                ));
            }

            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp_path)
                .map_err(|e| (false, RuntimeError::Io(e)))?;

            let mut sha1_hasher = (algorithm == HashAlgorithm::Sha1).then(Sha1::new);
            let mut sha256_hasher = (algorithm == HashAlgorithm::Sha256).then(Sha256::new);
            let mut total_bytes: u64 = 0;

            let mut stream = resp.bytes_stream();
            while let Some(chunk_res) = stream.next().await {
                let chunk = chunk_res.map_err(|e| (true, RuntimeError::Http(e)))?;
                total_bytes += chunk.len() as u64;
                if total_bytes > max_bytes {
                    return Err((
                        false,
                        RuntimeError::TransferLimit {
                            label: file_name.to_string(),
                            limit: max_bytes,
                            actual: total_bytes,
                        },
                    ));
                }
                if let Some(ref mut h) = sha1_hasher {
                    h.update(&chunk);
                }
                if let Some(ref mut h) = sha256_hasher {
                    h.update(&chunk);
                }
                file.write_all(&chunk)
                    .map_err(|e| (false, RuntimeError::Io(e)))?;
            }
            file.sync_all().map_err(|e| (false, RuntimeError::Io(e)))?;
            drop(file);

            if let Some(exp_size) = expected_size
                && total_bytes != exp_size
            {
                return Err((
                    true,
                    RuntimeError::Other(format!(
                        "Size mismatch for {file_name}: expected {exp_size}, got {total_bytes}"
                    )),
                ));
            }

            let actual_hash = if let Some(h) = sha1_hasher {
                hex_encode(&h.finalize())
            } else if let Some(h) = sha256_hasher {
                hex_encode(&h.finalize())
            } else {
                unreachable!()
            };

            if actual_hash != expected_hash {
                return Err((
                    false,
                    RuntimeError::Other(format!(
                        "{} mismatch for {file_name}: expected {expected_hash}, got {actual_hash}",
                        algorithm.as_str()
                    )),
                ));
            }

            replace_file_sync(&temp_path, dest).map_err(|e| (false, e))?;
            Ok(())
        }
        .await;

        match attempt_res {
            Ok(()) => return Ok(()),
            Err((retryable, err)) => {
                let _ = fs::remove_file(&temp_path);
                last_err = Some(err);
                if !retryable || attempt == 4 {
                    break;
                }
                let backoff_ms = 500u64 * (1u64 << attempt).min(16);
                tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
            }
        }
    }

    Err(last_err.unwrap_or_else(|| RuntimeError::Other(format!("Download failed: {url}"))))
}

pub async fn run_bounded_pool<T, R, F, Fut>(
    items: Vec<T>,
    concurrency: usize,
    worker: F,
) -> Result<Vec<R>>
where
    T: Send + 'static,
    R: Send + 'static,
    F: Fn(T, usize) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<R>> + Send + 'static,
{
    let total = items.len();
    if total == 0 {
        return Ok(Vec::new());
    }
    let sem = Arc::new(Semaphore::new(concurrency.max(1)));
    let worker = Arc::new(worker);
    let mut handles = Vec::with_capacity(total);

    for (idx, item) in items.into_iter().enumerate() {
        let sem = Arc::clone(&sem);
        let worker = Arc::clone(&worker);
        handles.push(tokio::spawn(async move {
            let _permit = sem
                .acquire_owned()
                .await
                .map_err(|e| RuntimeError::Other(format!("Semaphore closed: {e}")))?;
            let res = worker(item, idx).await?;
            Ok::<(usize, R), RuntimeError>((idx, res))
        }));
    }

    let mut ordered: Vec<Option<R>> = (0..total).map(|_| None).collect();
    for handle in handles {
        let (idx, val) = handle
            .await
            .map_err(|e| RuntimeError::Other(format!("Worker panicked: {e}")))??;
        ordered[idx] = Some(val);
    }
    Ok(ordered.into_iter().map(|v| v.unwrap()).collect())
}

fn is_secret_field(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(|&c| c != '-' && c != '_')
        .collect::<String>()
        .to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "token"
            | "accesstoken"
            | "refreshtoken"
            | "minecraftaccesstoken"
            | "publishsecret"
            | "secret"
            | "password"
            | "codeverifier"
            | "code"
            | "authorization"
            | "auth"
            | "cookie"
            | "setcookie"
            | "key"
            | "apikey"
            | "clientsecret"
            | "signature"
            | "xamzcredential"
            | "xamzsignature"
            | "xamzsecuritytoken"
    )
}

pub fn sanitize_log_text(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    if text.len() > MAX_RAW_LOG_BYTES {
        return DISCARDED_LOG_RECORD.to_string();
    }

    use std::sync::OnceLock;
    static URL_RE: OnceLock<Regex> = OnceLock::new();
    static HDR_RE: OnceLock<Regex> = OnceLock::new();
    static BEARER_RE: OnceLock<Regex> = OnceLock::new();
    static JWT_RE: OnceLock<Regex> = OnceLock::new();
    static JSON_RE: OnceLock<Regex> = OnceLock::new();
    static CLI_RE: OnceLock<Regex> = OnceLock::new();
    static KV_RE: OnceLock<Regex> = OnceLock::new();

    let url_re = URL_RE.get_or_init(|| Regex::new(r#"(?i)https?://[^\s<>\"']+"#).unwrap());
    let hdr_re = HDR_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(set-cookie|cookie|authorization|x-api-key|x-auth-token)\s*:\s*[^\r\n]+")
            .unwrap()
    });
    let bearer_re = BEARER_RE.get_or_init(|| Regex::new(r#"(?i)\bBearer\s+[^\s,;\"']+"#).unwrap());
    let jwt_re = JWT_RE.get_or_init(|| {
        Regex::new(r"eyJ[a-zA-Z0-9_-]{20,}\.[a-zA-Z0-9_-]{20,}\.[a-zA-Z0-9_-]+").unwrap()
    });
    let json_re =
        JSON_RE.get_or_init(|| Regex::new(r#""([^"\\]+)"\s*:\s*"(?:\\.|[^"\\])*(?:"|$)"#).unwrap());
    let cli_re = CLI_RE.get_or_init(|| {
        Regex::new(r#"(?i)(--(?:access[-_]?token|refresh[-_]?token|minecraft[-_]?access[-_]?token|auth[-_]?token|api[-_]?key|x[-_]?api[-_]?key|password|secret|token|code[-_]?verifier))(?:=|\s+)(?:"[^"]*"|'[^']*'|\S+)"#).unwrap()
    });
    let kv_re = KV_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(access_token|refresh_token|code_verifier|code|authorization|auth|api[-_]?key|x[-_]?api[-_]?key|password|secret|token)=([^&\s]+)").unwrap()
    });

    let s = url_re.replace_all(text, |caps: &regex::Captures<'_>| {
        let raw = &caps[0];
        if let Ok(mut parsed) = url::Url::parse(raw) {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            if parsed.query().is_some() {
                parsed.set_query(Some("redacted"));
            }
            if parsed.fragment().is_some() {
                parsed.set_fragment(None);
            }
            parsed.to_string()
        } else {
            "[Invalid URL]".to_string()
        }
    });
    let s = hdr_re.replace_all(&s, |caps: &regex::Captures<'_>| {
        format!("{}: [REDACTED]", &caps[1])
    });
    let s = bearer_re.replace_all(&s, "Bearer [REDACTED]");
    let s = jwt_re.replace_all(&s, "[JWT_REDACTED]");
    let s = json_re.replace_all(&s, |caps: &regex::Captures<'_>| {
        let key = &caps[1];
        if is_secret_field(key) {
            format!("\"{key}\": \"[REDACTED]\"")
        } else {
            caps[0].to_string()
        }
    });
    let s = cli_re.replace_all(&s, "$1 [REDACTED]");
    let s = kv_re.replace_all(&s, "$1=[REDACTED]");
    s.into_owned()
}

pub fn parse_java_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut has_token = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\\' && !in_single {
            if let Some(&next) = chars.peek()
                && (next == '"' || next == '\'' || next == '\\' || next.is_whitespace())
            {
                current.push(chars.next().unwrap());
                has_token = true;
                continue;
            }
            current.push(c);
            has_token = true;
        } else if c == '\'' && !in_double {
            in_single = !in_single;
            has_token = true;
        } else if c == '"' && !in_single {
            in_double = !in_double;
            has_token = true;
        } else if c.is_whitespace() && !in_single && !in_double {
            if has_token {
                args.push(std::mem::take(&mut current));
                has_token = false;
            }
        } else {
            current.push(c);
            has_token = true;
        }
    }
    if has_token {
        args.push(current);
    }
    args
}

#[derive(Debug, Clone, Default)]
pub struct JavaArgClassification {
    pub has_launch_target_override: bool,
    pub launch_target_violations: Vec<String>,
}

pub fn classify_java_args(tokens: &[String]) -> JavaArgClassification {
    let mut res = JavaArgClassification::default();
    let mut record = |tok: &str| {
        res.has_launch_target_override = true;
        if !res.launch_target_violations.iter().any(|v| v == tok) {
            res.launch_target_violations.push(tok.to_string());
        }
    };

    let blocked_prefixes = [
        "-javaagent",
        "-agentpath",
        "-agentlib",
        "-xx:onerror",
        "-xx:onoutofmemoryerror",
        "-xbootclasspath",
        "--patch-module",
        "-dlampas.",
    ];

    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i].trim();
        if tok.is_empty() {
            i += 1;
            continue;
        }
        let lower = tok.to_ascii_lowercase();
        if tok
            .chars()
            .any(|c| c == '\0' || (c.is_control() && !c.is_whitespace()))
            || tok.starts_with('@')
            || tok.contains("=@")
            || tok.contains(";@")
            || tok.contains(":@")
            || !tok.starts_with('-')
        {
            record(tok);
        } else if matches!(
            lower.as_str(),
            "-cp" | "-classpath" | "--class-path" | "-jar" | "-m" | "--module" | "--source"
        ) || lower.starts_with("-jar=")
            || lower.starts_with("-m=")
            || lower.starts_with("--module=")
            || lower.starts_with("--source=")
            || lower.starts_with("--class-path=")
        {
            record(tok);
            if matches!(
                lower.as_str(),
                "-cp" | "-classpath" | "--class-path" | "-jar" | "-m" | "--module" | "--source"
            ) {
                i += 1;
            }
        } else if blocked_prefixes.iter().any(|p| lower.starts_with(p)) {
            record(tok);
        } else if let Some(rest) = lower.strip_prefix("-d") {
            let prop = rest.split('=').next().unwrap_or("");
            if prop.starts_with("lampas.")
                || prop == "java.library.path"
                || prop == "org.lwjgl.librarypath"
                || prop == "minecraft.applet.targetdirectory"
                || prop == "java.system.class.loader"
                || prop == "java.class.path"
                || prop.starts_with("jdk.module.")
                || prop.starts_with("com.sun.management.")
                || prop.starts_with("java.rmi.server.")
                || prop.starts_with("java.security.")
            {
                record(tok);
            }
        }
        i += 1;
    }

    res
}

pub fn current_time_hms() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let h = (secs / 3600) % 24;
    let m = (secs / 60) % 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

pub fn current_iso8601_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

pub fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
