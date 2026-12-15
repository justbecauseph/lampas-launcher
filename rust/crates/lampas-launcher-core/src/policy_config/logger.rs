use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use super::privacy::{MAX_RAW_LOG_BYTES, sanitize_log_text};

pub const MAX_LOG_RECORD_BYTES: usize = 16_384;
pub const DEFAULT_MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
pub const DEFAULT_MAX_AGE_SECS: u64 = 7 * 24 * 60 * 60;
pub const DEFAULT_MAX_PENDING_BYTES: usize = 5 * 1024 * 1024;
pub const DEFAULT_MAX_PENDING_RECORDS: usize = 10_000;
const MAX_ROTATED_FILES: usize = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoggerMetrics {
    pub produced_count: u64,
    pub produced_bytes: u64,
    pub written_count: u64,
    pub written_bytes: u64,
    pub dropped_count: u64,
    pub dropped_bytes: u64,
    pub error_count: u64,
}

struct LoggerInner {
    logs_dir: PathBuf,
    log_file_path: PathBuf,
    previous_log_file_path: PathBuf,
    older_log_file_path: PathBuf,
    max_file_bytes: u64,
    max_pending_bytes: usize,
    max_pending_records: usize,
    current_file_bytes: u64,
    writer: Option<BufWriter<File>>,
    queue: VecDeque<String>,
    pending_bytes: usize,
    metrics: LoggerMetrics,
    closed: bool,
}

#[derive(Clone)]
pub struct LauncherLogger {
    inner: Arc<Mutex<LoggerInner>>,
}

impl LauncherLogger {
    pub fn init(logs_dir: impl AsRef<Path>) -> std::io::Result<Self> {
        let dir = logs_dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)?;

        cleanup_old_logs(&dir, Duration::from_secs(DEFAULT_MAX_AGE_SECS));

        let log_file_path = dir.join("launcher.log");
        let previous_log_file_path = dir.join("launcher.previous.log");
        let older_log_file_path = dir.join("launcher.older.log");

        let current_file_bytes = fs::metadata(&log_file_path)
            .map(|m| m.len())
            .unwrap_or(0);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_file_path)?;

        Ok(Self {
            inner: Arc::new(Mutex::new(LoggerInner {
                logs_dir: dir,
                log_file_path,
                previous_log_file_path,
                older_log_file_path,
                max_file_bytes: DEFAULT_MAX_FILE_BYTES,
                max_pending_bytes: DEFAULT_MAX_PENDING_BYTES,
                max_pending_records: DEFAULT_MAX_PENDING_RECORDS,
                current_file_bytes,
                writer: Some(BufWriter::new(file)),
                queue: VecDeque::new(),
                pending_bytes: 0,
                metrics: LoggerMetrics::default(),
                closed: false,
            })),
        })
    }

    pub fn set_max_file_bytes(&self, max_bytes: u64) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.max_file_bytes = max_bytes.max(1024);
        }
    }

    pub fn set_queue_limits(&self, max_records: usize, max_bytes: usize) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.max_pending_records = max_records.max(1);
            guard.max_pending_bytes = max_bytes.max(256);
        }
    }

    pub fn sanitize(text: &str) -> String {
        sanitize_log_text(text)
    }

    pub fn log_file_path(&self) -> PathBuf {
        self.inner
            .lock()
            .map(|g| g.log_file_path.clone())
            .unwrap_or_default()
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.inner
            .lock()
            .map(|g| g.logs_dir.clone())
            .unwrap_or_default()
    }

    pub fn info(&self, message: &str) {
        self.write_record("INFO", message);
    }

    pub fn warn(&self, message: &str) {
        self.write_record("WARN", message);
    }

    pub fn error(&self, message: &str) {
        self.write_record("ERROR", message);
    }

    pub fn write_record(&self, level: &str, message: &str) {
        let mut sanitized = sanitize_log_text(message);
        if sanitized.len() > MAX_LOG_RECORD_BYTES {
            let mut end = MAX_LOG_RECORD_BYTES;
            while end > 0 && !sanitized.is_char_boundary(end) {
                end -= 1;
            }
            sanitized.truncate(end);
            sanitized.push_str("...[truncated]");
        }
        let line = format!("[{level}] {sanitized}\n");

        if let Ok(mut guard) = self.inner.lock() {
            if guard.closed {
                return;
            }
            let bytes = line.len();
            guard.metrics.produced_count += 1;
            guard.metrics.produced_bytes += bytes as u64;

            if guard.queue.len() >= guard.max_pending_records
                || guard.pending_bytes + bytes > guard.max_pending_bytes
            {
                guard.metrics.dropped_count += 1;
                guard.metrics.dropped_bytes += bytes as u64;
                return;
            }

            guard.pending_bytes += bytes;
            guard.queue.push_back(line);
        }
        let _ = self.flush();
    }

    pub fn flush(&self) -> std::io::Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| std::io::Error::other("logger lock poisoned"))?;

        while let Some(line) = guard.queue.pop_front() {
            let len = line.len();
            guard.pending_bytes = guard.pending_bytes.saturating_sub(len);

            if guard.current_file_bytes + len as u64 > guard.max_file_bytes {
                if let Err(err) = rotate_locked(&mut guard) {
                    guard.metrics.error_count += 1;
                    return Err(err);
                }
            }

            if let Some(writer) = guard.writer.as_mut() {
                if let Err(err) = writer.write_all(line.as_bytes()) {
                    guard.metrics.error_count += 1;
                    return Err(err);
                }
                guard.current_file_bytes += len as u64;
                guard.metrics.written_count += 1;
                guard.metrics.written_bytes += len as u64;
            }
        }

        if let Some(writer) = guard.writer.as_mut() {
            writer.flush()?;
        }
        Ok(())
    }

    pub fn close(&self) -> std::io::Result<()> {
        self.flush()?;
        if let Ok(mut guard) = self.inner.lock() {
            guard.closed = true;
            if let Some(mut writer) = guard.writer.take() {
                writer.flush()?;
            }
        }
        Ok(())
    }

    pub fn metrics(&self) -> LoggerMetrics {
        self.inner
            .lock()
            .map(|g| g.metrics.clone())
            .unwrap_or_default()
    }
}

fn rotate_locked(guard: &mut LoggerInner) -> std::io::Result<()> {
    if let Some(mut writer) = guard.writer.take() {
        let _ = writer.flush();
    }

    if MAX_ROTATED_FILES >= 3 {
        if guard.older_log_file_path.exists() {
            let _ = fs::remove_file(&guard.older_log_file_path);
        }
        if guard.previous_log_file_path.exists() {
            let _ = fs::rename(&guard.previous_log_file_path, &guard.older_log_file_path);
        }
    }
    if guard.log_file_path.exists() {
        let _ = fs::rename(&guard.log_file_path, &guard.previous_log_file_path);
    }

    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&guard.log_file_path)?;
    guard.writer = Some(BufWriter::new(file));
    guard.current_file_bytes = 0;
    Ok(())
}

fn cleanup_old_logs(logs_dir: &Path, max_age: Duration) {
    let Ok(entries) = fs::read_dir(logs_dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if !name.ends_with(".log") || name == "launcher.log" {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if let Ok(modified) = meta.modified() {
                if let Ok(age) = now.duration_since(modified) {
                    if age > max_age {
                        let _ = fs::remove_file(&path);
                    }
                }
            }
        }
    }
}

pub fn sanitize_bounded_bytes(data: &[u8]) -> String {
    if data.len() > MAX_RAW_LOG_BYTES {
        return super::privacy::DISCARDED_LOG_RECORD.to_string();
    }
    sanitize_log_text(&String::from_utf8_lossy(data))
}
