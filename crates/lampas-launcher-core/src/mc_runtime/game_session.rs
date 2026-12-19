use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use rand::Rng;
use serde::{Deserialize, Serialize};

use super::internal::{Result, hex_encode, is_reparse_or_symlink, write_atomic_file_sync};

pub const GAME_SESSION_FILENAME: &str = "game-session.json";
pub const SESSION_MARKER_PROPERTY: &str = "lampas.launcher.session";
const MAX_SESSION_FILE_BYTES: u64 = 16 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GameSessionRecord {
    pub version: u32,
    pub pid: u32,
    pub session_id: String,
    pub started_at: String,
    pub game_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_start_time_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameSessionVerdict {
    Adoptable,
    Mismatch,
    Dead,
    Unknown,
}

pub fn get_game_session_path(user_data_dir: &Path) -> PathBuf {
    user_data_dir.join(GAME_SESSION_FILENAME)
}

pub fn new_game_session_id() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill(&mut bytes);
    hex_encode(&bytes)
}

pub fn session_marker_arg(session_id: &str) -> String {
    format!("-D{SESSION_MARKER_PROPERTY}={session_id}")
}

pub fn write_game_session(user_data_dir: &Path, record: &GameSessionRecord) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(record).map_err(|e| {
        super::internal::RuntimeError::Other(format!("Serialize session error: {e}"))
    })?;
    write_atomic_file_sync(&get_game_session_path(user_data_dir), &bytes)
}

pub fn is_valid_session_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn read_bounded_session_file(file: &Path) -> std::io::Result<Option<String>> {
    let meta = fs::symlink_metadata(file)?;
    if is_reparse_or_symlink(&meta) || !meta.is_file() || meta.len() > MAX_SESSION_FILE_BYTES {
        return Ok(None);
    }
    let f = fs::File::open(file)?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    f.take(MAX_SESSION_FILE_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_SESSION_FILE_BYTES {
        return Ok(None);
    }
    Ok(String::from_utf8(buf).ok())
}

fn parse_game_session(text: &str) -> Option<GameSessionRecord> {
    let rec: GameSessionRecord = serde_json::from_str(text).ok()?;
    if rec.version != 1 || rec.pid == 0 || !is_valid_session_id(&rec.session_id) {
        return None;
    }
    Some(rec)
}

pub fn clear_game_session(user_data_dir: &Path, expected_session_id: Option<&str>) -> bool {
    let file = get_game_session_path(user_data_dir);
    if let Some(expected) = expected_session_id {
        match read_bounded_session_file(&file) {
            Ok(Some(text)) => {
                if let Some(current) = parse_game_session(&text)
                    && current.session_id != expected
                {
                    return false;
                }
            }
            Ok(None) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
            Err(_) => {}
        }
    }
    let _ = fs::remove_file(&file);
    true
}

pub fn read_game_session(user_data_dir: &Path) -> Option<GameSessionRecord> {
    let file = get_game_session_path(user_data_dir);
    match read_bounded_session_file(&file) {
        Ok(Some(text)) => {
            if let Some(rec) = parse_game_session(&text) {
                return Some(rec);
            }
        }
        Ok(None) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            if matches!(
                e.kind(),
                std::io::ErrorKind::PermissionDenied
                    | std::io::ErrorKind::WouldBlock
                    | std::io::ErrorKind::Interrupted
            ) {
                return None;
            }
        }
    }
    let _ = fs::remove_file(&file);
    None
}

pub trait ProcessProbe: Send + Sync {
    fn is_alive(&self, pid: u32) -> bool;
    fn read_command_line(&self, pid: u32) -> Option<String>;
    fn terminate(&self, pid: u32, force: bool);
    fn read_process_start_time_ms(&self, _pid: u32) -> Option<u64> {
        None
    }
    fn read_executable_name(&self, _pid: u32) -> Option<String> {
        None
    }
}

#[cfg(windows)]
pub(crate) struct OwnedHandle(pub(crate) windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemProcessProbe;

impl ProcessProbe for SystemProcessProbe {
    fn is_alive(&self, pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::STILL_ACTIVE;
            use windows::Win32::System::Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            };
            unsafe {
                let Ok(raw) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                    return false;
                };
                let handle = OwnedHandle(raw);
                let mut exit_code: u32 = 0;
                let ok = GetExitCodeProcess(handle.0, &mut exit_code).is_ok();
                ok && exit_code == STILL_ACTIVE.0 as u32
            }
        }
        #[cfg(unix)]
        {
            unsafe {
                unsafe extern "C" {
                    fn kill(pid: i32, sig: i32) -> i32;
                }
                let rc = kill(pid as i32, 0);
                if rc == 0 {
                    return true;
                }
                std::io::Error::last_os_error().raw_os_error() == Some(1) // EPERM
            }
        }
    }

    fn read_command_line(&self, pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        #[cfg(windows)]
        {
            read_windows_command_line(pid)
        }
        #[cfg(target_os = "linux")]
        {
            let bytes = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            let text = String::from_utf8_lossy(&bytes).replace('\0', " ");
            let trimmed = text.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        }
        #[cfg(target_os = "macos")]
        {
            let out = std::process::Command::new("ps")
                .args(["-o", "command=", "-p", &pid.to_string()])
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if text.is_empty() { None } else { Some(text) }
        }
    }

    fn terminate(&self, pid: u32, force: bool) {
        if pid == 0 {
            return;
        }
        #[cfg(windows)]
        {
            let _ = force;
            use windows::Win32::System::Threading::{
                OpenProcess, PROCESS_TERMINATE, TerminateProcess,
            };
            unsafe {
                if let Ok(raw) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                    let handle = OwnedHandle(raw);
                    let _ = TerminateProcess(handle.0, 1);
                }
            }
        }
        #[cfg(unix)]
        {
            unsafe {
                unsafe extern "C" {
                    fn kill(pid: i32, sig: i32) -> i32;
                }
                let sig = if force { 9 } else { 15 };
                kill(pid as i32, sig);
            }
        }
    }

    fn read_process_start_time_ms(&self, pid: u32) -> Option<u64> {
        if pid == 0 {
            return None;
        }
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::FILETIME;
            use windows::Win32::System::Threading::{
                GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            };
            unsafe {
                let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
                let handle = OwnedHandle(raw);
                let mut creation = FILETIME::default();
                let mut exit = FILETIME::default();
                let mut kernel = FILETIME::default();
                let mut user = FILETIME::default();
                GetProcessTimes(handle.0, &mut creation, &mut exit, &mut kernel, &mut user).ok()?;
                let ticks =
                    ((creation.dwHighDateTime as u64) << 32) | (creation.dwLowDateTime as u64);
                const WINDOWS_TO_UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;
                ticks
                    .checked_sub(WINDOWS_TO_UNIX_EPOCH_100NS)
                    .map(|t| t / 10_000)
            }
        }
        #[cfg(target_os = "linux")]
        {
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            let rparen = stat.rfind(')')?;
            let fields: Vec<&str> = stat[rparen + 2..].split_whitespace().collect();
            let start_ticks: u64 = fields.get(19)?.parse().ok()?;
            let proc_stat = fs::read_to_string("/proc/stat").ok()?;
            let btime_secs: u64 = proc_stat
                .lines()
                .find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok())?;
            Some(btime_secs * 1000 + start_ticks * 10)
        }
        #[cfg(target_os = "macos")]
        {
            let _ = pid;
            None
        }
    }

    fn read_executable_name(&self, pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        #[cfg(windows)]
        {
            use windows::Win32::System::Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            };
            use windows::core::PWSTR;
            unsafe {
                let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
                let handle = OwnedHandle(raw);
                let mut buf = vec![0u16; 1024];
                let mut len = buf.len() as u32;
                QueryFullProcessImageNameW(
                    handle.0,
                    PROCESS_NAME_WIN32,
                    PWSTR(buf.as_mut_ptr()),
                    &mut len,
                )
                .ok()?;
                let full = String::from_utf16_lossy(&buf[..len as usize]);
                Path::new(&full)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_ascii_lowercase())
            }
        }
        #[cfg(target_os = "linux")]
        {
            let exe = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
            exe.file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_ascii_lowercase())
        }
        #[cfg(target_os = "macos")]
        {
            let out = std::process::Command::new("ps")
                .args(["-o", "comm=", "-p", &pid.to_string()])
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            let full = String::from_utf8_lossy(&out.stdout).trim().to_string();
            Path::new(&full)
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_ascii_lowercase())
        }
    }
}

#[cfg(windows)]
fn read_windows_command_line(pid: u32) -> Option<String> {
    use std::ffi::c_void;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::core::PCWSTR;

    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *const u16,
    }

    type NtQueryInfoFn = unsafe extern "system" fn(
        process_handle: HANDLE,
        process_information_class: u32,
        process_information: *mut c_void,
        process_information_length: u32,
        return_length: *mut u32,
    ) -> i32;

    const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(lp_module_name: PCWSTR) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
    }

    unsafe {
        let ntdll_name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
        let h_mod = GetModuleHandleW(PCWSTR(ntdll_name.as_ptr()));
        if h_mod.is_null() {
            return None;
        }
        let proc_ptr = GetProcAddress(h_mod, c"NtQueryInformationProcess".as_ptr().cast());
        if proc_ptr.is_null() {
            return None;
        }
        let nt_query: NtQueryInfoFn = std::mem::transmute(proc_ptr);

        let Ok(raw) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return None;
        };
        let handle = OwnedHandle(raw);

        let mut needed: u32 = 0;
        let _ = nt_query(
            handle.0,
            PROCESS_COMMAND_LINE_INFORMATION,
            std::ptr::null_mut(),
            0,
            &mut needed,
        );
        if needed < std::mem::size_of::<UnicodeString>() as u32 || needed > 1024 * 1024 {
            return None;
        }

        let mut buf = vec![0u8; needed as usize];
        let status = nt_query(
            handle.0,
            PROCESS_COMMAND_LINE_INFORMATION,
            buf.as_mut_ptr() as *mut c_void,
            needed,
            &mut needed,
        );
        if status < 0 {
            return None;
        }

        let us: UnicodeString = std::ptr::read_unaligned(buf.as_ptr() as *const UnicodeString);
        if us.length == 0 || !us.length.is_multiple_of(2) || us.buffer.is_null() {
            return None;
        }
        let base = buf.as_ptr() as usize;
        let end_of_buf = base.checked_add(buf.len().min(needed as usize))?;
        let start = us.buffer as usize;
        let end = start.checked_add(us.length as usize)?;
        if start < base || end > end_of_buf {
            return None;
        }
        let offset = start - base;
        let units: Vec<u16> = buf[offset..offset + us.length as usize]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let text = String::from_utf16_lossy(&units).trim().to_string();
        if text.is_empty() { None } else { Some(text) }
    }
}

const START_TIME_TOLERANCE_MS: u64 = 15_000;

fn is_java_image_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "java" | "java.exe" | "javaw" | "javaw.exe"
    )
}

pub fn classify_game_session(
    record: &GameSessionRecord,
    probe: &dyn ProcessProbe,
) -> GameSessionVerdict {
    if !probe.is_alive(record.pid) {
        return GameSessionVerdict::Dead;
    }
    if let Some(actual_exe) = probe.read_executable_name(record.pid) {
        let exe_ok = match record.executable_name.as_deref() {
            Some(expected) => actual_exe.eq_ignore_ascii_case(expected),
            None => is_java_image_name(&actual_exe),
        };
        if !exe_ok {
            return GameSessionVerdict::Mismatch;
        }
    }
    if let Some(actual_start_ms) = probe.read_process_start_time_ms(record.pid) {
        let recorded_ms = record
            .process_start_time_ms
            .or_else(|| record.started_at.parse::<u64>().ok().map(|s| s * 1000));
        if let Some(rec_ms) = recorded_ms
            && actual_start_ms.abs_diff(rec_ms) > START_TIME_TOLERANCE_MS
        {
            return GameSessionVerdict::Mismatch;
        }
    }
    let Some(cmd) = probe.read_command_line(record.pid) else {
        return GameSessionVerdict::Unknown;
    };
    if cmd.contains(&session_marker_arg(&record.session_id)) {
        GameSessionVerdict::Adoptable
    } else {
        GameSessionVerdict::Mismatch
    }
}

pub fn find_adoptable_game(record: &GameSessionRecord, probe: &dyn ProcessProbe) -> bool {
    classify_game_session(record, probe) == GameSessionVerdict::Adoptable
}
