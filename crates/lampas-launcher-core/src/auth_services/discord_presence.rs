use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::platform_win::resolve_store_game_dir;
use crate::types::SyncStatus;

pub const DISCORD_APP_ID: &str = "1507103933326295050";

const PRESENCE_FILE_MAX_BYTES: u64 = 8 * 1024;
const PRESENCE_STALE_AFTER_MS: u64 = 30_000;
const PRESENCE_FUTURE_SKEW_MS: u64 = 60_000;
const MAX_IPC_FRAME_BYTES: usize = 1_048_576;
const MIN_UPDATE_INTERVAL: Duration = Duration::from_secs(3);
const MAX_ACTIVITY_TEXT_LEN: usize = 128;

const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;
const OP_PING: u32 = 3;
const OP_PONG: u32 = 4;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InGamePresenceFile {
    pub version: u32,
    pub session_id: String,
    pub updated_at_ms: u64,
    pub phase: String,
    #[serde(default)]
    pub dimension: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub miasma_state: Option<String>,
    #[serde(default)]
    pub party_size: u32,
    #[serde(default)]
    pub party_max: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresenceContext {
    pub is_syncing: bool,
    pub sync_status: SyncStatus,
    pub installed_version: Option<String>,
    pub game_running: bool,
    pub game_started_at_secs: Option<i64>,
    pub active_session_id: Option<String>,
    pub in_game: Option<InGamePresenceFile>,
    pub server_online_count: Option<u32>,
    pub player_on_lampas_server: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordActivity {
    pub details: Option<String>,
    pub state: Option<String>,
    pub start_timestamp: Option<i64>,
    pub party: Option<(String, u32, u32)>,
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn sanitize_text(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len().min(MAX_ACTIVITY_TEXT_LEN));
    let mut last_space = true;
    for ch in raw.chars() {
        let normalized = if ch.is_control() || ch.is_whitespace() {
            ' '
        } else {
            ch
        };
        if normalized == ' ' {
            if !last_space && out.len() < MAX_ACTIVITY_TEXT_LEN {
                out.push(' ');
                last_space = true;
            }
        } else {
            if out.len() + normalized.len_utf8() > MAX_ACTIVITY_TEXT_LEN {
                break;
            }
            out.push(normalized);
            last_space = false;
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn sanitize_opt(raw: Option<&str>) -> Option<String> {
    raw.and_then(sanitize_text)
}

fn format_online_count(count: u32) -> String {
    if count == 1 {
        "1 player online".to_string()
    } else {
        format!("{count} players online")
    }
}

pub fn read_valid_in_game_presence(
    game_dir: &Path,
    expected_session_id: &str,
    now_ms: u64,
) -> Option<InGamePresenceFile> {
    let resolved_dir = resolve_store_game_dir(game_dir);
    let lampas_dir = resolved_dir.join(".lampas");
    let dir_meta = fs::symlink_metadata(&lampas_dir).ok()?;
    if is_symlink_or_reparse(&dir_meta) || !dir_meta.is_dir() {
        return None;
    }

    let file_path = lampas_dir.join("presence.json");
    let meta = fs::symlink_metadata(&file_path).ok()?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() || meta.len() > PRESENCE_FILE_MAX_BYTES {
        return None;
    }

    let file = fs::File::open(&file_path).ok()?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    file.take(PRESENCE_FILE_MAX_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > PRESENCE_FILE_MAX_BYTES {
        return None;
    }

    let parsed: InGamePresenceFile = serde_json::from_slice(&buf).ok()?;
    if parsed.version != 1 || parsed.session_id != expected_session_id {
        return None;
    }
    if now_ms.saturating_sub(parsed.updated_at_ms) > PRESENCE_STALE_AFTER_MS {
        return None;
    }
    if parsed.updated_at_ms > now_ms.saturating_add(PRESENCE_FUTURE_SKEW_MS) {
        return None;
    }
    Some(parsed)
}

pub fn cleanup_presence_file(game_dir: &Path) {
    let resolved_dir = resolve_store_game_dir(game_dir);
    let lampas_dir = resolved_dir.join(".lampas");
    if let Ok(dir_meta) = fs::symlink_metadata(&lampas_dir)
        && (is_symlink_or_reparse(&dir_meta) || !dir_meta.is_dir())
    {
        return;
    }
    for name in ["presence.json", "presence.json.tmp"] {
        let target = lampas_dir.join(name);
        if let Ok(meta) = fs::symlink_metadata(&target)
            && !is_symlink_or_reparse(&meta)
            && meta.is_file()
        {
            let _ = fs::remove_file(&target);
        }
    }
}

pub fn build_activity(ctx: &PresenceContext) -> DiscordActivity {
    if !ctx.game_running {
        let syncing = ctx.is_syncing
            || matches!(
                ctx.sync_status,
                SyncStatus::Checking
                    | SyncStatus::Downloading
                    | SyncStatus::Verifying
                    | SyncStatus::Staging
                    | SyncStatus::Repairing
            );
        if syncing {
            return DiscordActivity {
                details: Some("Updating Lampas".to_string()),
                state: Some("Preparing game files".to_string()),
                start_timestamp: None,
                party: None,
            };
        }
        return DiscordActivity {
            details: Some("In Lampas Launcher".to_string()),
            state: ctx.server_online_count.map(format_online_count),
            start_timestamp: None,
            party: None,
        };
    }

    let start_timestamp = ctx.game_started_at_secs;

    if let Some(ref ig) = ctx.in_game {
        match ig.phase.as_str() {
            "title" => {
                return DiscordActivity {
                    details: Some("At the Title Screen".to_string()),
                    state: ctx.server_online_count.map(format_online_count),
                    start_timestamp,
                    party: None,
                };
            }
            "singleplayer" => {
                return DiscordActivity {
                    details: Some("In Singleplayer".to_string()),
                    state: sanitize_opt(ig.dimension.as_deref()),
                    start_timestamp,
                    party: None,
                };
            }
            "multiplayer" => {
                return DiscordActivity {
                    details: Some("Playing Minecraft".to_string()),
                    state: Some("Multiplayer".to_string()),
                    start_timestamp,
                    party: None,
                };
            }
            "lampas" => {
                let mut parts: Vec<String> = Vec::with_capacity(3);
                if let Some(loc) = sanitize_opt(ig.location.as_deref()) {
                    parts.push(loc);
                } else if let Some(dim) = sanitize_opt(ig.dimension.as_deref()) {
                    parts.push(dim);
                }
                if let Some(tier) = sanitize_opt(ig.tier.as_deref()) {
                    parts.push(tier);
                }
                if let Some(miasma) = sanitize_opt(ig.miasma_state.as_deref()) {
                    parts.push(miasma);
                }
                let details = if parts.is_empty() {
                    Some("Playing on Lampas".to_string())
                } else {
                    sanitize_text(&parts.join(" \u{00b7} "))
                };

                let (state, party) = if ig.party_size >= 2 && ig.party_max >= ig.party_size {
                    let prefix: String = ig.session_id.chars().take(16).collect();
                    let party_id = format!("lampas-party-{prefix}");
                    (
                        Some("In a party".to_string()),
                        Some((party_id, ig.party_size, ig.party_max)),
                    )
                } else {
                    (
                        ctx.server_online_count
                            .map(format_online_count)
                            .or_else(|| Some("Solo".to_string())),
                        None,
                    )
                };

                return DiscordActivity {
                    details,
                    state,
                    start_timestamp,
                    party,
                };
            }
            _ => {}
        }
    }

    if ctx.player_on_lampas_server {
        DiscordActivity {
            details: Some("Playing on Lampas".to_string()),
            state: ctx.server_online_count.map(format_online_count),
            start_timestamp,
            party: None,
        }
    } else {
        DiscordActivity {
            details: Some(
                if start_timestamp.is_some() {
                    "Playing Minecraft"
                } else {
                    "Starting Minecraft"
                }
                .to_string(),
            ),
            state: None,
            start_timestamp,
            party: None,
        }
    }
}

pub trait IpcTransport: Read + Write + Send {}
impl<T: Read + Write + Send> IpcTransport for T {}

pub fn encode_frame(opcode: u32, payload: &[u8]) -> io::Result<Vec<u8>> {
    if payload.len() > MAX_IPC_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Discord IPC payload exceeds frame limit",
        ));
    }
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

pub fn read_frame<R: Read>(reader: &mut R) -> io::Result<(u32, Vec<u8>)> {
    let mut header = [0u8; 8];
    reader.read_exact(&mut header)?;
    let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > MAX_IPC_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Discord IPC frame length {len} exceeds {MAX_IPC_FRAME_BYTES}"),
        ));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        reader.read_exact(&mut payload)?;
    }
    Ok((opcode, payload))
}

pub struct DiscordIpcClient<T: IpcTransport> {
    transport: T,
    nonce: u64,
}

impl<T: IpcTransport> DiscordIpcClient<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            nonce: 0,
        }
    }

    pub fn handshake(&mut self, app_id: &str) -> io::Result<()> {
        let body = serde_json::to_vec(&json!({
            "v": 1,
            "client_id": app_id,
        }))
        .map_err(io::Error::other)?;
        let frame = encode_frame(OP_HANDSHAKE, &body)?;
        self.transport.write_all(&frame)?;
        self.transport.flush()?;

        let (op, reply) = self.read_non_ping_frame()?;
        if op == OP_CLOSE {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "Discord IPC closed during handshake",
            ));
        }
        if op != OP_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Unexpected Discord IPC handshake opcode {op}"),
            ));
        }
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if parsed.get("evt").and_then(|v| v.as_str()) == Some("ERROR") {
            let msg = parsed
                .get("data")
                .and_then(|d| d.get("message"))
                .and_then(|m| m.as_str())
                .unwrap_or("Discord IPC handshake error");
            return Err(io::Error::other(msg.to_string()));
        }
        Ok(())
    }

    pub fn set_activity(&mut self, pid: u32, activity: Option<&DiscordActivity>) -> io::Result<()> {
        self.nonce = self.nonce.wrapping_add(1);
        let nonce = format!("lampas-{}", self.nonce);

        let activity_json = activity.map(|act| {
            let mut obj = serde_json::Map::new();
            if let Some(ref d) = act.details {
                obj.insert("details".to_string(), json!(d));
            }
            if let Some(ref s) = act.state {
                obj.insert("state".to_string(), json!(s));
            }
            if let Some(start) = act.start_timestamp {
                obj.insert("timestamps".to_string(), json!({ "start": start }));
            }
            if let Some((ref id, size, max)) = act.party {
                obj.insert(
                    "party".to_string(),
                    json!({
                        "id": id,
                        "size": [size, max],
                    }),
                );
            }
            Value::Object(obj)
        });

        let payload = serde_json::to_vec(&json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": pid,
                "activity": activity_json,
            },
            "nonce": nonce,
        }))
        .map_err(io::Error::other)?;

        let frame = encode_frame(OP_FRAME, &payload)?;
        self.transport.write_all(&frame)?;
        self.transport.flush()?;

        let (op, reply) = self.read_non_ping_frame()?;
        if op == OP_CLOSE {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "Discord IPC closed connection",
            ));
        }
        if op != OP_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Unexpected Discord IPC reply opcode {op}"),
            ));
        }
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if parsed.get("evt").and_then(|v| v.as_str()) == Some("ERROR") {
            let msg = parsed
                .get("data")
                .and_then(|d| d.get("message"))
                .and_then(|m| m.as_str())
                .unwrap_or("Discord SET_ACTIVITY error");
            return Err(io::Error::other(msg.to_string()));
        }
        Ok(())
    }

    pub fn close(mut self) {
        if let Ok(frame) = encode_frame(OP_CLOSE, b"{}") {
            let _ = self.transport.write_all(&frame);
            let _ = self.transport.flush();
        }
    }

    fn read_non_ping_frame(&mut self) -> io::Result<(u32, Vec<u8>)> {
        const MAX_CONSECUTIVE_PINGS: usize = 16;
        const READ_DEADLINE: Duration = Duration::from_secs(4);
        let started = Instant::now();
        let mut pings = 0usize;
        loop {
            if started.elapsed() >= READ_DEADLINE {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Discord IPC read deadline exceeded",
                ));
            }
            let (op, payload) = read_frame(&mut self.transport)?;
            if op == OP_PING {
                pings += 1;
                if pings > MAX_CONSECUTIVE_PINGS {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Discord IPC exceeded consecutive ping limit",
                    ));
                }
                if started.elapsed() >= READ_DEADLINE {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Discord IPC read deadline exceeded",
                    ));
                }
                let pong = encode_frame(OP_PONG, &payload)?;
                self.transport.write_all(&pong)?;
                self.transport.flush()?;
                continue;
            }
            return Ok((op, payload));
        }
    }
}

#[cfg(windows)]
mod win_pipe {
    use std::io::{self, Read, Write};

    use windows::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, ReadFile,
        SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT, WriteFile,
    };
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows::core::{HRESULT, PCWSTR};

    const IPC_IO_TIMEOUT_MS: u32 = 2_000;

    struct OwnedEvent(HANDLE);

    impl OwnedEvent {
        fn new_manual_reset() -> io::Result<Self> {
            let handle = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
                .map_err(|e| io::Error::from_raw_os_error(e.code().0))?;
            Ok(Self(handle))
        }
    }

    impl Drop for OwnedEvent {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    pub struct OverlappedPipe(HANDLE);

    unsafe impl Send for OverlappedPipe {}

    impl Drop for OverlappedPipe {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    impl OverlappedPipe {
        pub fn open(pipe_name: &str) -> io::Result<Self> {
            let wide: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
            let handle = unsafe {
                CreateFileW(
                    PCWSTR::from_raw(wide.as_ptr()),
                    GENERIC_READ.0 | GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS | FILE_FLAG_OVERLAPPED,
                    None,
                )
            }
            .map_err(|e| io::Error::from_raw_os_error(e.code().0))?;
            Ok(Self(handle))
        }

        fn finish_overlapped(
            &self,
            op_res: windows::core::Result<()>,
            overlapped: &OVERLAPPED,
            event: &OwnedEvent,
        ) -> io::Result<usize> {
            let mut transferred: u32 = 0;
            match op_res {
                Ok(()) => {
                    unsafe { GetOverlappedResult(self.0, overlapped, &mut transferred, false) }
                        .map_err(|e| io::Error::from_raw_os_error(e.code().0))?;
                    Ok(transferred as usize)
                }
                Err(err) if err.code() == HRESULT::from_win32(ERROR_IO_PENDING.0) => {
                    let wait = unsafe { WaitForSingleObject(event.0, IPC_IO_TIMEOUT_MS) };
                    if wait == WAIT_OBJECT_0 {
                        unsafe { GetOverlappedResult(self.0, overlapped, &mut transferred, false) }
                            .map_err(|e| io::Error::from_raw_os_error(e.code().0))?;
                        Ok(transferred as usize)
                    } else {
                        unsafe {
                            let _ = CancelIoEx(self.0, Some(overlapped));
                            let mut cancelled_bytes: u32 = 0;
                            let _ =
                                GetOverlappedResult(self.0, overlapped, &mut cancelled_bytes, true);
                        }
                        if wait == WAIT_TIMEOUT {
                            Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "Discord IPC pipe I/O timed out",
                            ))
                        } else {
                            Err(io::Error::other("Discord IPC pipe wait failed"))
                        }
                    }
                }
                Err(err) => Err(io::Error::from_raw_os_error(err.code().0)),
            }
        }
    }

    impl Read for OverlappedPipe {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let event = OwnedEvent::new_manual_reset()?;
            let mut overlapped = OVERLAPPED {
                hEvent: event.0,
                ..Default::default()
            };
            let op_res = unsafe { ReadFile(self.0, Some(buf), None, Some(&mut overlapped)) };
            self.finish_overlapped(op_res, &overlapped, &event)
        }
    }

    impl Write for OverlappedPipe {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let event = OwnedEvent::new_manual_reset()?;
            let mut overlapped = OVERLAPPED {
                hEvent: event.0,
                ..Default::default()
            };
            let op_res = unsafe { WriteFile(self.0, Some(buf), None, Some(&mut overlapped)) };
            self.finish_overlapped(op_res, &overlapped, &event)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(windows)]
fn connect_discord_ipc() -> Option<Box<dyn IpcTransport>> {
    for idx in 0..10 {
        let pipe = format!(r"\\.\pipe\discord-ipc-{idx}");
        if let Ok(conn) = win_pipe::OverlappedPipe::open(&pipe) {
            return Some(Box::new(conn));
        }
    }
    None
}

#[cfg(unix)]
fn connect_discord_ipc() -> Option<Box<dyn IpcTransport>> {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::net::UnixStream;
    let current_uid = fs::metadata("/proc/self").ok().map(|m| m.uid());
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    for key in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        if let Ok(val) = std::env::var(key)
            && !val.trim().is_empty()
        {
            dirs.push(std::path::PathBuf::from(val));
        }
    }
    dirs.push(std::path::PathBuf::from("/tmp"));

    let subdirs = [
        "",
        "app/com.discordapp.Discord",
        "snap.discord",
        "app/com.discordapp.DiscordCanary",
        "app/com.discordapp.DiscordPTB",
    ];

    for dir in dirs {
        for sub in subdirs {
            let base = if sub.is_empty() {
                dir.clone()
            } else {
                dir.join(sub)
            };
            for idx in 0..10 {
                let sock = base.join(format!("discord-ipc-{idx}"));
                let Ok(meta) = fs::symlink_metadata(&sock) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                if let Some(uid) = current_uid
                    && meta.uid() != uid
                {
                    continue;
                }
                if let Ok(stream) = UnixStream::connect(&sock) {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    return Some(Box::new(stream));
                }
            }
        }
    }
    None
}

enum PresenceCommand {
    Update(DiscordActivity),
    Clear,
    Shutdown,
}

struct WorkerState {
    tx: Option<Sender<PresenceCommand>>,
    handle: Option<JoinHandle<()>>,
}

pub struct DiscordPresenceManager {
    app_id: String,
    enabled: AtomicBool,
    last_desired: Mutex<Option<DiscordActivity>>,
    worker: Mutex<WorkerState>,
}

impl DiscordPresenceManager {
    pub fn new(app_id: &str, enabled: bool) -> Arc<Self> {
        let mgr = Arc::new(Self {
            app_id: app_id.to_string(),
            enabled: AtomicBool::new(enabled),
            last_desired: Mutex::new(None),
            worker: Mutex::new(WorkerState {
                tx: None,
                handle: None,
            }),
        });
        if enabled {
            mgr.ensure_worker_started();
        }
        mgr
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub fn set_enabled(&self, enabled: bool) {
        let prev = self.enabled.swap(enabled, Ordering::AcqRel);
        if enabled {
            self.ensure_worker_started();
            if !prev
                && let Some(act) = self.last_desired.lock().unwrap().clone()
                && let Some(tx) = self.worker.lock().unwrap().tx.as_ref()
            {
                let _ = tx.send(PresenceCommand::Update(act));
            }
        } else {
            self.stop_worker();
        }
    }

    pub fn update(&self, activity: DiscordActivity) {
        *self.last_desired.lock().unwrap() = Some(activity.clone());
        if !self.is_enabled() {
            return;
        }
        self.ensure_worker_started();
        if let Some(tx) = self.worker.lock().unwrap().tx.as_ref() {
            let _ = tx.send(PresenceCommand::Update(activity));
        }
    }

    pub fn clear(&self) {
        *self.last_desired.lock().unwrap() = None;
        if let Some(tx) = self.worker.lock().unwrap().tx.as_ref() {
            let _ = tx.send(PresenceCommand::Clear);
        }
    }

    pub fn shutdown(&self) {
        self.stop_worker();
    }

    fn ensure_worker_started(&self) {
        let mut guard = self.worker.lock().unwrap();
        if guard.handle.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let app_id = self.app_id.clone();
        let initial = self.last_desired.lock().unwrap().clone();
        if let Some(act) = initial {
            let _ = tx.send(PresenceCommand::Update(act));
        }
        let handle = thread::Builder::new()
            .name("discord-ipc".to_string())
            .spawn(move || worker_loop(app_id, rx))
            .ok();
        if let Some(h) = handle {
            guard.tx = Some(tx);
            guard.handle = Some(h);
        }
    }

    fn stop_worker(&self) {
        let (tx, handle) = {
            let mut guard = self.worker.lock().unwrap();
            (guard.tx.take(), guard.handle.take())
        };
        if let Some(sender) = tx {
            let _ = sender.send(PresenceCommand::Shutdown);
        }
        if let Some(h) = handle {
            let _ = h.join();
        }
    }
}

impl Drop for DiscordPresenceManager {
    fn drop(&mut self) {
        self.stop_worker();
    }
}

fn worker_loop(app_id: String, rx: mpsc::Receiver<PresenceCommand>) {
    let pid = std::process::id();
    let mut client: Option<DiscordIpcClient<Box<dyn IpcTransport>>> = None;
    let mut desired: Option<DiscordActivity> = None;
    let mut last_sent: Option<Option<DiscordActivity>> = None;
    let mut last_send_at: Option<Instant> = None;
    let mut backoff_secs: u64 = 5;
    let mut next_connect_at = Instant::now();

    loop {
        let now = Instant::now();
        let wait_timeout = if client.is_none() && desired.is_some() {
            next_connect_at
                .saturating_duration_since(now)
                .min(Duration::from_secs(1))
        } else if client.is_some() && last_sent.as_ref() != Some(&desired) {
            let since_send = last_send_at
                .map(|t| MIN_UPDATE_INTERVAL.saturating_sub(t.elapsed()))
                .unwrap_or(Duration::ZERO);
            since_send.min(Duration::from_secs(1))
        } else {
            Duration::from_secs(2)
        };

        match rx.recv_timeout(wait_timeout) {
            Ok(PresenceCommand::Update(act)) => {
                desired = Some(act);
            }
            Ok(PresenceCommand::Clear) => {
                desired = None;
            }
            Ok(PresenceCommand::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(mut c) = client.take() {
                    let _ = c.set_activity(pid, None);
                    c.close();
                }
                break;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }

        // Drain any coalesced commands queued right behind.
        let mut should_shutdown = false;
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                PresenceCommand::Update(act) => desired = Some(act),
                PresenceCommand::Clear => desired = None,
                PresenceCommand::Shutdown => {
                    should_shutdown = true;
                    break;
                }
            }
        }
        if should_shutdown {
            if let Some(mut c) = client.take() {
                let _ = c.set_activity(pid, None);
                c.close();
            }
            break;
        }

        if client.is_none() {
            if desired.is_none() || Instant::now() < next_connect_at {
                continue;
            }
            if let Some(transport) = connect_discord_ipc() {
                let mut ipc = DiscordIpcClient::new(transport);
                if ipc.handshake(&app_id).is_ok() {
                    client = Some(ipc);
                    last_sent = None;
                    backoff_secs = 5;
                } else {
                    next_connect_at = Instant::now() + Duration::from_secs(backoff_secs);
                    backoff_secs = (backoff_secs * 2).min(30);
                }
            } else {
                next_connect_at = Instant::now() + Duration::from_secs(backoff_secs);
                backoff_secs = (backoff_secs * 2).min(30);
            }
        }

        if let Some(ref mut ipc) = client
            && last_sent.as_ref() != Some(&desired)
        {
            let rate_ok = last_send_at
                .map(|t| t.elapsed() >= MIN_UPDATE_INTERVAL)
                .unwrap_or(true);
            if rate_ok || desired.is_none() {
                match ipc.set_activity(pid, desired.as_ref()) {
                    Ok(()) => {
                        last_sent = Some(desired.clone());
                        last_send_at = Some(Instant::now());
                    }
                    Err(_) => {
                        client = None;
                        last_sent = None;
                        next_connect_at = Instant::now() + Duration::from_secs(backoff_secs);
                        backoff_secs = (backoff_secs * 2).min(30);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct MockTransport {
        incoming: VecDeque<u8>,
        outgoing: Vec<u8>,
    }

    impl MockTransport {
        fn new() -> Self {
            Self {
                incoming: VecDeque::new(),
                outgoing: Vec::new(),
            }
        }

        fn push_reply(&mut self, opcode: u32, json_body: &Value) {
            let bytes = serde_json::to_vec(json_body).unwrap();
            let frame = encode_frame(opcode, &bytes).unwrap();
            self.incoming.extend(frame);
        }

        fn take_outgoing_frames(&mut self) -> Vec<(u32, Value)> {
            let mut cursor = io::Cursor::new(std::mem::take(&mut self.outgoing));
            let mut frames = Vec::new();
            while (cursor.position() as usize) < cursor.get_ref().len() {
                let (op, body) = read_frame(&mut cursor).unwrap();
                let val: Value = serde_json::from_slice(&body).unwrap();
                frames.push((op, val));
            }
            frames
        }
    }

    impl Read for MockTransport {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.incoming.read(buf)
        }
    }

    impl Write for MockTransport {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.outgoing.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn frame_roundtrip_and_oversize_rejection() {
        let frame = encode_frame(OP_FRAME, br#"{"hello":"world"}"#).unwrap();
        let mut cursor = io::Cursor::new(frame);
        let (op, body) = read_frame(&mut cursor).unwrap();
        assert_eq!(op, OP_FRAME);
        assert_eq!(body, br#"{"hello":"world"}"#);

        let mut bad = Vec::new();
        bad.extend_from_slice(&OP_FRAME.to_le_bytes());
        bad.extend_from_slice(&((MAX_IPC_FRAME_BYTES as u32) + 1).to_le_bytes());
        let mut bad_cursor = io::Cursor::new(bad);
        assert!(read_frame(&mut bad_cursor).is_err());
    }

    #[test]
    fn mock_handshake_and_set_activity_payload() {
        let mut mock = MockTransport::new();
        mock.push_reply(OP_FRAME, &json!({ "cmd": "DISPATCH", "evt": "READY" }));
        mock.push_reply(OP_FRAME, &json!({ "cmd": "SET_ACTIVITY", "evt": null }));
        mock.push_reply(OP_FRAME, &json!({ "cmd": "SET_ACTIVITY", "evt": null }));

        let mut client = DiscordIpcClient::new(mock);
        client.handshake(DISCORD_APP_ID).unwrap();

        let act = DiscordActivity {
            details: Some("Maraha · Haven · Sheltered".to_string()),
            state: Some("In a party".to_string()),
            start_timestamp: Some(1_765_800_000),
            party: Some(("lampas-party-0123456789abcdef".to_string(), 3, 8)),
        };
        client.set_activity(4242, Some(&act)).unwrap();
        client.set_activity(4242, None).unwrap();

        let frames = client.transport.take_outgoing_frames();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].0, OP_HANDSHAKE);
        assert_eq!(frames[0].1["v"], 1);
        assert_eq!(frames[0].1["client_id"], DISCORD_APP_ID);

        assert_eq!(frames[1].0, OP_FRAME);
        assert_eq!(frames[1].1["cmd"], "SET_ACTIVITY");
        assert_eq!(frames[1].1["args"]["pid"], 4242);
        let sent_act = &frames[1].1["args"]["activity"];
        assert!(sent_act.get("assets").is_none());
        assert_eq!(sent_act["details"], "Maraha · Haven · Sheltered");
        assert_eq!(sent_act["state"], "In a party");
        assert_eq!(sent_act["timestamps"]["start"], 1_765_800_000);
        assert_eq!(sent_act["party"]["size"], json!([3, 8]));

        assert!(frames[2].1["args"]["activity"].is_null());
    }

    #[test]
    fn build_activity_covers_all_phases() {
        let base = PresenceContext {
            is_syncing: false,
            sync_status: SyncStatus::Idle,
            installed_version: Some("2.6.33".to_string()),
            game_running: false,
            game_started_at_secs: None,
            active_session_id: None,
            in_game: None,
            server_online_count: Some(12),
            player_on_lampas_server: false,
        };

        let idle = build_activity(&base);
        assert_eq!(idle.details.as_deref(), Some("In Lampas Launcher"));
        assert_eq!(idle.state.as_deref(), Some("12 players online"));

        let syncing = build_activity(&PresenceContext {
            is_syncing: true,
            sync_status: SyncStatus::Downloading,
            ..base.clone()
        });
        assert_eq!(syncing.details.as_deref(), Some("Updating Lampas"));

        let fallback_lampas = build_activity(&PresenceContext {
            game_running: true,
            game_started_at_secs: Some(100),
            player_on_lampas_server: true,
            ..base.clone()
        });
        assert_eq!(
            fallback_lampas.details.as_deref(),
            Some("Playing on Lampas")
        );
        assert_eq!(fallback_lampas.state.as_deref(), Some("12 players online"));
        assert_eq!(fallback_lampas.start_timestamp, Some(100));

        let sid = "0123456789abcdef0123456789abcdef".to_string();
        let lampas_party = build_activity(&PresenceContext {
            game_running: true,
            game_started_at_secs: Some(200),
            in_game: Some(InGamePresenceFile {
                version: 1,
                session_id: sid.clone(),
                updated_at_ms: 5000,
                phase: "lampas".to_string(),
                dimension: Some("Maraha".to_string()),
                location: Some("Overworld - Cavite - Imus".to_string()),
                tier: Some("Haven".to_string()),
                miasma_state: Some("Sheltered".to_string()),
                party_size: 3,
                party_max: 8,
            }),
            ..base.clone()
        });
        assert_eq!(
            lampas_party.details.as_deref(),
            Some("Overworld - Cavite - Imus \u{00b7} Haven \u{00b7} Sheltered")
        );
        assert_eq!(lampas_party.state.as_deref(), Some("In a party"));
        assert_eq!(
            lampas_party.party,
            Some(("lampas-party-0123456789abcdef".to_string(), 3, 8))
        );

        let third_party = build_activity(&PresenceContext {
            game_running: true,
            game_started_at_secs: Some(300),
            in_game: Some(InGamePresenceFile {
                version: 1,
                session_id: sid,
                updated_at_ms: 5000,
                phase: "multiplayer".to_string(),
                dimension: Some("Secret".to_string()),
                location: None,
                tier: None,
                miasma_state: None,
                party_size: 0,
                party_max: 0,
            }),
            ..base
        });
        assert_eq!(third_party.details.as_deref(), Some("Playing Minecraft"));
        assert_eq!(third_party.state.as_deref(), Some("Multiplayer"));
        assert!(third_party.party.is_none());
    }

    #[test]
    fn read_valid_in_game_presence_enforces_session_freshness_and_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let lampas = dir.path().join(".lampas");
        fs::create_dir_all(&lampas).unwrap();
        let file = lampas.join("presence.json");
        let sid = "0123456789abcdef0123456789abcdef";

        let valid = json!({
            "version": 1,
            "sessionId": sid,
            "updatedAtMs": 100_000u64,
            "phase": "lampas",
            "dimension": "Maraha",
            "partySize": 1,
            "partyMax": 8
        });
        fs::write(&file, serde_json::to_vec(&valid).unwrap()).unwrap();

        assert!(read_valid_in_game_presence(dir.path(), sid, 110_000).is_some());
        assert!(read_valid_in_game_presence(dir.path(), "wrong", 110_000).is_none());
        assert!(read_valid_in_game_presence(dir.path(), sid, 131_000).is_none());

        let bad_ver = json!({
            "version": 2,
            "sessionId": sid,
            "updatedAtMs": 100_000u64,
            "phase": "lampas",
        });
        fs::write(&file, serde_json::to_vec(&bad_ver).unwrap()).unwrap();
        assert!(read_valid_in_game_presence(dir.path(), sid, 105_000).is_none());

        let huge = vec![b' '; (PRESENCE_FILE_MAX_BYTES as usize) + 16];
        fs::write(&file, huge).unwrap();
        assert!(read_valid_in_game_presence(dir.path(), sid, 105_000).is_none());
    }

    #[test]
    fn read_non_ping_frame_caps_consecutive_pings() {
        let mut ok_mock = MockTransport::new();
        for _ in 0..16 {
            ok_mock.push_reply(OP_PING, &json!({}));
        }
        ok_mock.push_reply(OP_FRAME, &json!({ "cmd": "DISPATCH", "evt": "READY" }));
        let mut ok_client = DiscordIpcClient::new(ok_mock);
        assert!(ok_client.handshake(DISCORD_APP_ID).is_ok());

        let mut fail_mock = MockTransport::new();
        for _ in 0..17 {
            fail_mock.push_reply(OP_PING, &json!({}));
        }
        fail_mock.push_reply(OP_FRAME, &json!({ "cmd": "DISPATCH", "evt": "READY" }));
        let mut fail_client = DiscordIpcClient::new(fail_mock);
        let err = fail_client.handshake(DISCORD_APP_ID).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn build_activity_handles_multibyte_utf8_session_id_for_party_id() {
        let sid = "🔥".repeat(20);
        let act = build_activity(&PresenceContext {
            is_syncing: false,
            sync_status: SyncStatus::Idle,
            installed_version: None,
            game_running: true,
            game_started_at_secs: Some(100),
            active_session_id: Some(sid.clone()),
            in_game: Some(InGamePresenceFile {
                version: 1,
                session_id: sid,
                updated_at_ms: 5000,
                phase: "lampas".to_string(),
                dimension: Some("Maraha".to_string()),
                location: None,
                tier: None,
                miasma_state: None,
                party_size: 2,
                party_max: 4,
            }),
            server_online_count: None,
            player_on_lampas_server: true,
        });
        let expected_id = format!("lampas-party-{}", "🔥".repeat(16));
        assert_eq!(act.party, Some((expected_id, 2, 4)));
    }
}
