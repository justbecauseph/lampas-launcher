use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rand::Rng;
use regex::Regex;

use super::internal::{Result, RuntimeError, is_reparse_or_symlink, write_atomic_file_sync};

const ARGFILE_DIR_PREFIX: &str = "lampas-launch-";
const MAX_CRASH_LOG_BYTES: u64 = 8 * 1024 * 1024;

pub fn quote_argfile_token(value: &str) -> Result<String> {
    if value.contains('\n') || value.contains('\r') || value.contains('\0') {
        return Err(RuntimeError::InvalidInput(
            "Launch argument contains a line break or NUL".to_string(),
        ));
    }
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("\"{escaped}\""))
}

pub struct LaunchArgfile {
    pub path: PathBuf,
    dir: PathBuf,
}

impl LaunchArgfile {
    pub fn dispose(self) {
        let _ = fs::remove_dir_all(&self.dir);
    }

    pub fn dispose_ref(&self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub fn write_launch_argfile(args: &[String], base_dir: Option<&Path>) -> Result<LaunchArgfile> {
    let mut body = String::new();
    for arg in args {
        body.push_str(&quote_argfile_token(arg)?);
        body.push('\n');
    }

    let root = base_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    let suffix: u64 = rand::rng().random();
    let dir = root.join(format!("{ARGFILE_DIR_PREFIX}{suffix:016x}"));
    fs::create_dir(&dir)?;

    let res = (|| -> Result<PathBuf> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        let file_path = dir.join("args");
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&file_path)?;
        f.write_all(body.as_bytes())?;
        Ok(file_path)
    })();

    match res {
        Ok(path) => Ok(LaunchArgfile { path, dir }),
        Err(e) => {
            let _ = fs::remove_dir_all(&dir);
            Err(e)
        }
    }
}

pub fn sweep_stale_launch_argfiles(base_dir: Option<&Path>, max_age: Duration) {
    let root = base_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with(ARGFILE_DIR_PREFIX) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_dir() || is_reparse_or_symlink(&meta) {
            continue;
        }
        if let Ok(mtime) = meta.modified() {
            if let Ok(elapsed) = now.duration_since(mtime) {
                if elapsed <= max_age {
                    continue;
                }
            } else {
                continue;
            }
        }
        let _ = fs::remove_dir_all(&path);
    }
}

pub fn scrub_jvm_crash_files(game_dir: &Path) -> usize {
    static CRASH_NAME_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let crash_re = CRASH_NAME_RE.get_or_init(|| Regex::new(r"^hs_err_pid\d+\.log$").unwrap());

    let mut rewritten = 0;
    for dir in [game_dir.to_path_buf(), game_dir.join("crash-reports")] {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if !crash_re.is_match(name_str) {
                continue;
            }
            if scrub_crash_log(&entry.path()) {
                rewritten += 1;
            }
        }
    }
    rewritten
}

fn scrub_crash_log(file: &Path) -> bool {
    static TOKEN_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let token_re = TOKEN_RE
        .get_or_init(|| Regex::new(r"(--accessToken[ \t]+|LAMPAS_MUSIC_AUDIO_TOKEN=)\S+").unwrap());

    let Ok(meta) = fs::symlink_metadata(file) else {
        return false;
    };
    if is_reparse_or_symlink(&meta) || !meta.is_file() || meta.len() > MAX_CRASH_LOG_BYTES {
        return false;
    }
    let Ok(bytes) = fs::read(file) else {
        return false;
    };
    // Map bytes 1:1 to chars via latin1-equivalent lossless mapping for regex matching
    let text: String = bytes.iter().map(|&b| b as char).collect();
    let redacted = token_re.replace_all(&text, "${1}[REDACTED]");
    if redacted == text {
        return false;
    }
    let out_bytes: Vec<u8> = redacted.chars().map(|c| c as u8).collect();
    write_atomic_file_sync(file, &out_bytes).is_ok()
}
