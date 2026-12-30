use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use rand::RngCore;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

pub const MUSIC_AUDIO_PORT_PROPERTY: &str = "lampas.musicAudio.port";
pub const MUSIC_AUDIO_TOKEN_ENV: &str = "LAMPAS_MUSIC_AUDIO_TOKEN";

#[cfg(windows)]
pub const MUSIC_AUDIO_HELPER_FILENAME: &str = "lampas-music-audio.exe";
#[cfg(not(windows))]
pub const MUSIC_AUDIO_HELPER_FILENAME: &str = "lampas-music-audio";

pub struct MusicAudioHelperSession {
    pub port: u16,
    pub token: String,
    child: Option<Child>,
}

impl std::fmt::Debug for MusicAudioHelperSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MusicAudioHelperSession")
            .field("port", &self.port)
            .field("token", &"[REDACTED]")
            .field("pid", &self.child.as_ref().and_then(Child::id))
            .finish()
    }
}

impl MusicAudioHelperSession {
    pub fn jvm_port_arg(&self) -> String {
        format!("-D{MUSIC_AUDIO_PORT_PROPERTY}={}", self.port)
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().and_then(Child::id)
    }

    /// Terminates the helper process if it is still running.
    pub async fn terminate(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        }
    }

    /// Detaches the child handle without killing the helper (used when the launcher closes
    /// on game start — the helper exits automatically when Minecraft disconnects).
    pub fn detach(&mut self) {
        let _ = self.child.take();
    }
}

impl Drop for MusicAudioHelperSession {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
        }
    }
}

pub fn generate_helper_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn resolve_helper_exe() -> Option<PathBuf> {
    let current = std::env::current_exe().ok()?;
    resolve_helper_exe_near(&current)
}

pub fn resolve_helper_exe_near(launcher_exe: &Path) -> Option<PathBuf> {
    let dir = launcher_exe.parent()?;
    let candidate = dir.join(MUSIC_AUDIO_HELPER_FILENAME);
    if candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

pub fn parse_port_line(line: &str) -> Option<u16> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("PORT=")?;
    let port: u16 = rest.parse().ok()?;
    if port == 0 { None } else { Some(port) }
}

pub async fn spawn_music_audio_helper(exe: &Path) -> std::io::Result<MusicAudioHelperSession> {
    let token = generate_helper_token();
    let mut cmd = Command::new(exe);
    cmd.arg("--token-stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }

    let mut child = cmd.spawn()?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(token.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        drop(stdin);
    }

    let stdout = child.stdout.take().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::BrokenPipe, "helper stdout unavailable")
    })?;
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    let read_res = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line)).await;

    let port = match read_res {
        Ok(Ok(n)) if n > 0 => parse_port_line(&line),
        _ => None,
    };

    match port {
        Some(port) => Ok(MusicAudioHelperSession {
            port,
            token,
            child: Some(child),
        }),
        None => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "lampas-music-audio did not report a valid loopback port",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_64_hex_char_tokens() {
        let a = generate_helper_token();
        let b = generate_helper_token();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn parses_port_handshake_line() {
        assert_eq!(parse_port_line("PORT=51234\r\n"), Some(51234));
        assert_eq!(parse_port_line("PORT=1234\n"), Some(1234));
        assert_eq!(parse_port_line("PORT=0\n"), None);
        assert_eq!(parse_port_line("OTHER=1234\n"), None);
    }

    #[test]
    fn resolves_sibling_helper_binary() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = dir.path().join("lampas-launcher-gpui.exe");
        std::fs::write(&launcher, b"").unwrap();
        assert!(resolve_helper_exe_near(&launcher).is_none());

        let helper = dir.path().join(MUSIC_AUDIO_HELPER_FILENAME);
        std::fs::write(&helper, b"").unwrap();
        assert_eq!(resolve_helper_exe_near(&launcher), Some(helper));
    }
}
