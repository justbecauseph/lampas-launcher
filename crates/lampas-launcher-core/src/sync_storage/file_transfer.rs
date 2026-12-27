use std::collections::HashMap;
use std::future::Future;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use futures::StreamExt;
use rand::Rng;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, BufWriter};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::policy_config::{
    PortalPolicy, TransportKind, TransportPolicyError, TransportPolicyOptions,
    fetch_with_client_and_redirect_policy, is_exact_loopback_host,
};

static ARTIFACT_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(format!(
            "Lampas-Launcher/{}",
            crate::types::LAUNCHER_VERSION
        ))
        .build()
        .expect("artifact http client")
});

pub const TRANSFER_LIMITS: TransferLimits = TransferLimits {
    json_bytes: 8 * 1024 * 1024,
    text_bytes: 256 * 1024,
    checksum_bytes: 16 * 1024,
    artifact_bytes: 2 * 1024 * 1024 * 1024,
    max_redirects: 4,
};

#[derive(Debug, Clone, Copy)]
pub struct TransferLimits {
    pub json_bytes: usize,
    pub text_bytes: usize,
    pub checksum_bytes: usize,
    pub artifact_bytes: u64,
    pub max_redirects: usize,
}

pub const DEFAULT_TRANSFER_ATTEMPTS: usize = 5;
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashAlgorithm {
    Sha1,
    Sha256,
}

impl HashAlgorithm {
    pub fn expected_hex_len(self) -> usize {
        match self {
            Self::Sha1 => 40,
            Self::Sha256 => 64,
        }
    }
}

#[derive(Debug, Error)]
pub enum TransferError {
    #[error("Transfer integrity failure for {path}: {message}")]
    Integrity { path: String, message: String },

    #[error("Transfer size mismatch for {path}: expected {expected} bytes, got {actual} bytes")]
    SizeMismatch {
        path: String,
        expected: u64,
        actual: u64,
    },

    #[error("Transfer limit exceeded for {label}: {actual} > {limit} bytes")]
    LimitExceeded {
        label: String,
        actual: u64,
        limit: u64,
    },

    #[error("Transport policy rejected {url}: {message}")]
    Policy { url: String, message: String },

    #[error("HTTP {status} for {url}")]
    HttpStatus {
        status: u16,
        url: String,
        retryable: bool,
    },

    #[error("Transfer idle timeout after {timeout_ms}ms for {url}")]
    Timeout { url: String, timeout_ms: u64 },

    #[error("Task conflict on {key}: {message}")]
    TaskConflict { key: String, message: String },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("HTTP error: {0}")]
    Reqwest(#[from] reqwest::Error),
}

impl TransferError {
    pub fn is_retryable(&self) -> bool {
        match self {
            // Retry ONLY on SizeMismatch, Timeout, retryable HTTP (429/5xx), or transient reqwest/IO
            Self::SizeMismatch { .. } | Self::Timeout { .. } => true,
            Self::HttpStatus { retryable, .. } => *retryable,
            Self::Reqwest(e) => e.is_timeout() || e.is_connect() || e.is_body() || e.is_decode(),
            Self::Io(e) => matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::Interrupted
            ),
            // Never retry Integrity (hash mismatch with expected size), LimitExceeded, Policy, or TaskConflict
            Self::Integrity { .. }
            | Self::LimitExceeded { .. }
            | Self::Policy { .. }
            | Self::TaskConflict { .. } => false,
        }
    }
}

pub fn normalize_expected_digest(algo: HashAlgorithm, raw: &str) -> Result<String, TransferError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let expected_len = algo.expected_hex_len();
    if trimmed.len() != expected_len || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(TransferError::Integrity {
            path: "<digest>".to_string(),
            message: format!("invalid {algo:?} digest (expected {expected_len} hex chars)"),
        });
    }
    Ok(trimmed)
}

/// Runs tasks over `items` with bounded `concurrency`, returning outputs in input order
/// and aborting remaining tasks on the first error.
pub async fn run_bounded_pool<T, R, E, F, Fut>(
    items: Vec<T>,
    concurrency: usize,
    worker: F,
) -> Result<Vec<R>, E>
where
    T: Send + 'static,
    R: Send + 'static,
    E: Send + 'static,
    F: Fn(T) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<R, E>> + Send + 'static,
{
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let limit = concurrency.max(1);
    let sem = Arc::new(Semaphore::new(limit));
    let worker = Arc::new(worker);
    let total = items.len();
    let mut set = JoinSet::new();

    for (idx, item) in items.into_iter().enumerate() {
        let sem = Arc::clone(&sem);
        let worker = Arc::clone(&worker);
        set.spawn(async move {
            let _permit = sem.acquire().await.expect("semaphore open");
            let res = worker(item).await;
            (idx, res)
        });
    }

    let mut results: Vec<Option<R>> = (0..total).map(|_| None).collect();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((idx, Ok(val))) => {
                results[idx] = Some(val);
            }
            Ok((_, Err(e))) => {
                set.abort_all();
                return Err(e);
            }
            Err(join_err) => {
                set.abort_all();
                panic!("bounded pool task panicked: {join_err}");
            }
        }
    }

    Ok(results
        .into_iter()
        .map(|o| o.expect("all slots filled"))
        .collect())
}

#[derive(Default)]
pub struct OperationSingleFlight {
    in_flight: Mutex<HashMap<String, String>>,
}

impl OperationSingleFlight {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn normalize_key(dest: &Path) -> String {
        let s = dest.to_string_lossy().to_string();
        if cfg!(windows) {
            s.to_ascii_lowercase()
        } else {
            s
        }
    }

    pub fn acquire(
        &self,
        dest: &Path,
        identity: &str,
    ) -> Result<SingleFlightGuard<'_>, TransferError> {
        let key = Self::normalize_key(dest);
        let mut map = self.in_flight.lock().expect("singleflight mutex");
        if let Some(existing) = map.get(&key) {
            if existing != identity {
                return Err(TransferError::TaskConflict {
                    key,
                    message: format!("conflicting identity '{identity}' vs '{existing}'"),
                });
            }
            return Err(TransferError::TaskConflict {
                key,
                message: "duplicate in-flight destination".to_string(),
            });
        }
        map.insert(key.clone(), identity.to_string());
        Ok(SingleFlightGuard { owner: self, key })
    }
}

pub struct SingleFlightGuard<'a> {
    owner: &'a OperationSingleFlight,
    key: String,
}

impl Drop for SingleFlightGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.owner.in_flight.lock() {
            map.remove(&self.key);
        }
    }
}

pub fn is_reparse_or_symlink(meta: &std::fs::Metadata) -> bool {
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

/// Atomically replaces `destination` with `staging_path`, refusing directories/symlinks
/// and handling Windows `EEXIST`/`EPERM` with a `.previous` sibling backup + rollback.
pub fn replace_file_atomic(staging_path: &Path, destination: &Path) -> Result<(), TransferError> {
    match std::fs::symlink_metadata(destination) {
        Ok(meta) => {
            if meta.is_dir() || is_reparse_or_symlink(&meta) {
                return Err(TransferError::Integrity {
                    path: destination.display().to_string(),
                    message: "refusing to replace directory, symlink, or reparse point".to_string(),
                });
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(TransferError::Io(e)),
    }

    match std::fs::rename(staging_path, destination) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            let is_win_replace_err = cfg!(windows)
                && matches!(
                    first_err.kind(),
                    std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                );
            if !is_win_replace_err {
                return Err(TransferError::Io(first_err));
            }

            let file_name = destination
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file");
            let backup_path = destination.with_file_name(format!(
                ".{file_name}.previous.{}.{}",
                std::process::id(),
                rand::rng().random::<u32>()
            ));

            std::fs::rename(destination, &backup_path)?;
            if let Err(promote_err) = std::fs::rename(staging_path, destination) {
                let _ = std::fs::rename(&backup_path, destination);
                return Err(TransferError::Io(promote_err));
            }
            let _ = std::fs::remove_file(&backup_path);
            Ok(())
        }
    }
}

pub fn write_atomic_file(destination: &Path, bytes: &[u8]) -> Result<(), TransferError> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file_name = destination
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let staging = destination.with_file_name(format!(
        ".{file_name}.tmp.{}.{}",
        std::process::id(),
        rand::rng().random::<u32>()
    ));

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)?;
    let write_res = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);

    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&staging);
        return Err(TransferError::Io(e));
    }

    if let Err(e) = replace_file_atomic(&staging, destination) {
        let _ = std::fs::remove_file(&staging);
        return Err(e);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedPlacementOutcome {
    Placed,
    Kept,
}

/// Places a seed file only if nothing exists at `destination` (including symlinks/dangling links).
pub fn place_seed_file_if_absent(
    destination: &Path,
    bytes: &[u8],
) -> Result<SeedPlacementOutcome, TransferError> {
    match std::fs::symlink_metadata(destination) {
        Ok(_) => return Ok(SeedPlacementOutcome::Kept),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(TransferError::Io(e)),
    }

    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let file_name = destination
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("seed");
    let staging = destination.with_file_name(format!(
        ".{file_name}.seed-tmp.{}.{}",
        std::process::id(),
        rand::rng().random::<u32>()
    ));

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)?;
    let seed_write = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(e) = seed_write {
        let _ = std::fs::remove_file(&staging);
        return Err(TransferError::Io(e));
    }

    let outcome = match std::fs::hard_link(&staging, destination) {
        Ok(()) => SeedPlacementOutcome::Placed,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => SeedPlacementOutcome::Kept,
        Err(_) => {
            // Fallback to exclusive copy
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(destination)
            {
                Ok(mut dest_file) => {
                    if let Err(e) = dest_file
                        .write_all(bytes)
                        .and_then(|()| dest_file.sync_all())
                    {
                        let _ = std::fs::remove_file(&staging);
                        return Err(TransferError::Io(e));
                    }
                    SeedPlacementOutcome::Placed
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    SeedPlacementOutcome::Kept
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&staging);
                    return Err(TransferError::Io(e));
                }
            }
        }
    };

    let _ = std::fs::remove_file(&staging);
    Ok(outcome)
}

enum StreamHasher {
    Sha1(Sha1),
    Sha256(Sha256),
}

impl StreamHasher {
    fn new(algo: HashAlgorithm) -> Self {
        match algo {
            HashAlgorithm::Sha1 => Self::Sha1(Sha1::new()),
            HashAlgorithm::Sha256 => Self::Sha256(Sha256::new()),
        }
    }

    fn update(&mut self, data: &[u8]) {
        match self {
            Self::Sha1(h) => h.update(data),
            Self::Sha256(h) => h.update(data),
        }
    }

    fn finalize_hex(self) -> String {
        use std::fmt::Write as _;
        fn encode(bytes: &[u8]) -> String {
            let mut hex = String::with_capacity(bytes.len() * 2);
            for b in bytes {
                let _ = write!(hex, "{b:02x}");
            }
            hex
        }
        match self {
            Self::Sha1(h) => encode(&h.finalize()),
            Self::Sha256(h) => encode(&h.finalize()),
        }
    }
}

/// Streams from `reader` into an exclusive sibling temp file while computing `algo` hash,
/// enforcing `max_bytes`, checking `expected_size` and `expected_hash`, and atomically promoting.
pub async fn stream_verified<R: AsyncRead + Unpin>(
    mut reader: R,
    destination: &Path,
    algo: HashAlgorithm,
    expected_hash: &str,
    expected_size: Option<u64>,
    max_bytes: u64,
    idle_timeout: Duration,
) -> Result<(u64, String), TransferError> {
    let expected_hex = normalize_expected_digest(algo, expected_hash)?;
    if let Some(parent) = destination.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let file_name = destination
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("artifact");
    let staging = destination.with_file_name(format!(
        ".{file_name}.part.{}.{}",
        std::process::id(),
        rand::rng().random::<u32>()
    ));

    let file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)
        .await?;
    let mut writer = BufWriter::with_capacity(64 * 1024, file);

    let mut hasher = StreamHasher::new(algo);
    let mut total_bytes: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];

    let stream_res: Result<(), TransferError> = async {
        loop {
            let read_fut = reader.read(&mut buf);
            let n = tokio::time::timeout(idle_timeout, read_fut)
                .await
                .map_err(|_| TransferError::Timeout {
                    url: destination.display().to_string(),
                    timeout_ms: idle_timeout.as_millis() as u64,
                })??;
            if n == 0 {
                break;
            }
            total_bytes = total_bytes.saturating_add(n as u64);
            if total_bytes > max_bytes {
                return Err(TransferError::LimitExceeded {
                    label: destination.display().to_string(),
                    actual: total_bytes,
                    limit: max_bytes,
                });
            }
            if let Some(exp) = expected_size
                && total_bytes > exp
            {
                return Err(TransferError::SizeMismatch {
                    path: destination.display().to_string(),
                    expected: exp,
                    actual: total_bytes,
                });
            }
            hasher.update(&buf[..n]);
            writer.write_all(&buf[..n]).await?;
        }
        writer.flush().await?;
        writer.get_ref().sync_all().await?;
        Ok(())
    }
    .await;

    drop(writer);
    if let Err(e) = stream_res {
        let _ = tokio::fs::remove_file(&staging).await;
        return Err(e);
    }

    if let Some(exp) = expected_size
        && total_bytes != exp
    {
        let _ = tokio::fs::remove_file(&staging).await;
        return Err(TransferError::SizeMismatch {
            path: destination.display().to_string(),
            expected: exp,
            actual: total_bytes,
        });
    }

    let actual_hex = hasher.finalize_hex();
    if actual_hex != expected_hex {
        let _ = tokio::fs::remove_file(&staging).await;
        return Err(TransferError::Integrity {
            path: destination.display().to_string(),
            message: format!("hash mismatch: expected {expected_hex}, got {actual_hex}"),
        });
    }

    if let Err(e) = replace_file_atomic(&staging, destination) {
        let _ = tokio::fs::remove_file(&staging).await;
        return Err(e);
    }

    Ok((total_bytes, actual_hex))
}

pub fn retry_delay_ms(attempt_index: usize) -> u64 {
    let base = 1000u64.saturating_mul(1u64 << attempt_index.min(4));
    let capped = base.min(10_000);
    let half = capped / 2;
    let jitter = if half > 0 {
        rand::rng().random_range(0..=half)
    } else {
        0
    };
    half + jitter
}

/// Downloads `url` with up to `max_attempts` (default 5), verifying size and hash while streaming.
/// Retries ONLY on `TransferError::SizeMismatch`, `Timeout`, retryable HTTP (429/5xx), or transient I/O.
/// Fails immediately on hash mismatch (`TransferError::Integrity`) when size matches or is unspecified.
#[allow(clippy::too_many_arguments)]
pub async fn download_verified(
    _client: &reqwest::Client,
    url: &str,
    destination: &Path,
    algo: HashAlgorithm,
    expected_hash: &str,
    expected_size: Option<u64>,
    max_bytes: u64,
    max_attempts: usize,
) -> Result<(u64, String), TransferError> {
    let attempts = max_attempts.max(1);
    let mut last_err: Option<TransferError> = None;

    let mut transport_opts = TransportPolicyOptions::new(TransportKind::Artifact);
    transport_opts.max_redirects = Some(TRANSFER_LIMITS.max_redirects);
    if !PortalPolicy::is_packaged_production()
        && let Ok(parsed) = url::Url::parse(url)
        && (parsed.scheme() == "http" || parsed.scheme() == "https")
        && is_exact_loopback_host(parsed.host_str().unwrap_or(""))
    {
        transport_opts
            .approved_origins
            .push(parsed.origin().ascii_serialization());
    }

    for attempt in 0..attempts {
        if attempt > 0 {
            let delay = retry_delay_ms(attempt - 1);
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }

        let res = async {
            let resp = tokio::time::timeout(
                DEFAULT_IDLE_TIMEOUT,
                fetch_with_client_and_redirect_policy(
                    &ARTIFACT_HTTP_CLIENT,
                    url,
                    None,
                    &transport_opts,
                ),
            )
            .await
            .map_err(|_| TransferError::Timeout {
                url: url.to_string(),
                timeout_ms: DEFAULT_IDLE_TIMEOUT.as_millis() as u64,
            })?
            .map_err(|e| match e {
                TransportPolicyError::Transport(msg) => TransferError::Io(std::io::Error::new(
                    std::io::ErrorKind::ConnectionReset,
                    msg,
                )),
                other => TransferError::Policy {
                    url: url.to_string(),
                    message: other.to_string(),
                },
            })?;

            let status = resp.status().as_u16();
            if !resp.status().is_success() {
                let retryable = status == 429 || (500..600).contains(&status);
                return Err(TransferError::HttpStatus {
                    status,
                    url: url.to_string(),
                    retryable,
                });
            }

            if let Some(cl) = resp.content_length() {
                if cl > max_bytes {
                    return Err(TransferError::LimitExceeded {
                        label: url.to_string(),
                        actual: cl,
                        limit: max_bytes,
                    });
                }
                if let Some(exp) = expected_size
                    && cl != exp
                {
                    return Err(TransferError::SizeMismatch {
                        path: destination.display().to_string(),
                        expected: exp,
                        actual: cl,
                    });
                }
            }

            let byte_stream = resp
                .bytes_stream()
                .map(|r| r.map(|b| b.to_vec()).map_err(std::io::Error::other));
            let reader = BytesStreamReader::new(Box::pin(byte_stream));
            stream_verified(
                reader,
                destination,
                algo,
                expected_hash,
                expected_size,
                max_bytes,
                DEFAULT_IDLE_TIMEOUT,
            )
            .await
        }
        .await;

        match res {
            Ok(ok) => return Ok(ok),
            Err(e) => {
                let retryable = e.is_retryable();
                last_err = Some(e);
                if !retryable || attempt + 1 >= attempts {
                    break;
                }
            }
        }
    }

    Err(last_err.expect("at least one attempt ran"))
}

pub struct BytesStreamReader<S> {
    stream: S,
    current: Vec<u8>,
    pos: usize,
}

impl<S> BytesStreamReader<S> {
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            current: Vec::new(),
            pos: 0,
        }
    }
}

impl<S> AsyncRead for BytesStreamReader<S>
where
    S: futures::Stream<Item = std::io::Result<Vec<u8>>> + Unpin,
{
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        use std::task::Poll;
        loop {
            if self.pos < self.current.len() {
                let remaining = &self.current[self.pos..];
                let to_copy = remaining.len().min(buf.remaining());
                buf.put_slice(&remaining[..to_copy]);
                self.pos += to_copy;
                return Poll::Ready(Ok(()));
            }
            match std::pin::Pin::new(&mut self.stream).poll_next(cx) {
                Poll::Ready(Some(Ok(chunk))) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    self.current = chunk;
                    self.pos = 0;
                }
                Poll::Ready(Some(Err(e))) => return Poll::Ready(Err(e)),
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}
