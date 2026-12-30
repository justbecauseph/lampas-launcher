use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::Notify;

use super::client_content::{is_valid_server_address, verify_required_resource_packs};
use super::game_log_stream::ProcessLogFramer;
use super::game_session::{
    GameSessionRecord, GameSessionVerdict, ProcessProbe, SystemProcessProbe, classify_game_session,
    clear_game_session, new_game_session_id, read_game_session, session_marker_arg,
    write_game_session,
};
use super::internal::{
    JSON_LIMIT_BYTES, Result, RuntimeError, check_physical_ancestry, classify_java_args,
    current_iso8601_utc, current_time_hms, current_unix_ms, is_reparse_or_symlink, parse_java_args,
};
use super::java_runtime::JavaRuntimeManager;
use super::launch_secrets::{
    LaunchArgfile, scrub_jvm_crash_files, sweep_stale_launch_argfiles, write_launch_argfile,
};
use super::minecraft_bootstrap::{MinecraftBootstrap, VerificationMode};
use super::music_audio_helper::{
    MUSIC_AUDIO_PORT_PROPERTY, MUSIC_AUDIO_TOKEN_ENV, MusicAudioHelperSession, resolve_helper_exe,
    spawn_music_audio_helper,
};
use super::version_meta::validate_runtime_definition;
use super::window_maximizer::{MaximizeExit, WindowMaximizerHandle, maximize_game_window};
use crate::platform_win::resolve_store_game_dir;
use crate::types::{
    GameLogEntry, GameLogLevel, LaunchBlockReason, MinecraftRuntimeDefinition, ReleaseDescriptor,
    SyncProgress, SyncStatus, UserProfile,
};

const TOKEN_EXPIRY_SKEW_MS: u64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenProblem {
    Missing,
    Expired,
}

pub fn launch_sign_in_message(reason: LaunchBlockReason) -> &'static str {
    match reason {
        LaunchBlockReason::Login => "Sign in with your Lampas account to play.",
        LaunchBlockReason::Session => "You've been signed out. Sign in again to play.",
        LaunchBlockReason::Link => {
            "Your Lampas account isn't linked to a Minecraft account yet. Link one on the Lampas website, then sign in again."
        }
        LaunchBlockReason::Minecraft => {
            "Link the Microsoft account that owns Minecraft on the Lampas website, then sign in again."
        }
        LaunchBlockReason::Expired => {
            "Your Minecraft sign-in has expired. Sign out, sign in again, then press Play."
        }
    }
}

pub fn minecraft_token_problem(token: Option<&str>, now_ms: u64) -> Option<TokenProblem> {
    let token = token?;
    if !token.starts_with("ey") || token.len() <= 50 {
        return Some(TokenProblem::Missing);
    }
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Some(TokenProblem::Missing);
    }
    let decoded = match URL_SAFE_NO_PAD.decode(parts[1].trim_end_matches('=')) {
        Ok(b) => b,
        Err(_) => return Some(TokenProblem::Missing),
    };
    let payload: Value = match serde_json::from_slice(&decoded) {
        Ok(v) => v,
        Err(_) => return Some(TokenProblem::Missing),
    };
    let Some(obj) = payload.as_object() else {
        return Some(TokenProblem::Missing);
    };
    if let Some(exp) = obj.get("exp").and_then(|v| v.as_f64())
        && exp * 1000.0 < (now_ms as f64) - (TOKEN_EXPIRY_SKEW_MS as f64)
    {
        return Some(TokenProblem::Expired);
    }
    None
}

pub fn minecraft_token_problem_required(token: Option<&str>, now_ms: u64) -> Option<TokenProblem> {
    if token.is_none() {
        return Some(TokenProblem::Missing);
    }
    minecraft_token_problem(token, now_ms)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchIdentity {
    pub username: String,
    pub uuid: String,
    pub token: String,
}

pub fn resolve_launch_identity(
    user: &UserProfile,
    stored_token: Option<&str>,
    now_ms: u64,
) -> std::result::Result<LaunchIdentity, LaunchBlockReason> {
    let username = user
        .minecraft_username
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&user.name);
    let uuid = user.minecraft_uuid.as_deref().unwrap_or("");
    if username.is_empty() || uuid.is_empty() || uuid == "00000000-0000-0000-0000-000000000000" {
        return Err(LaunchBlockReason::Link);
    }
    let token = user
        .minecraft_access_token
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(stored_token);

    match minecraft_token_problem_required(token, now_ms) {
        Some(TokenProblem::Expired) => Err(LaunchBlockReason::Expired),
        Some(TokenProblem::Missing) => Err(LaunchBlockReason::Minecraft),
        None => Ok(LaunchIdentity {
            username: username.to_string(),
            uuid: uuid.to_string(),
            token: token.unwrap().to_string(),
        }),
    }
}

#[derive(Debug, Clone)]
pub struct LaunchArgumentOptions {
    pub game_dir: PathBuf,
    pub ram_gb: f64,
    pub runtime: MinecraftRuntimeDefinition,
    pub asset_index: String,
    pub username: String,
    pub uuid: String,
    pub token: String,
    pub custom_java_args: Vec<String>,
    pub main_class: String,
    pub classpath_string: String,
    pub auto_connect_server: Option<String>,
    pub session_id: Option<String>,
    pub music_audio_port: Option<u16>,
}

pub type ProgressCallback = Arc<dyn Fn(SyncProgress) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchArgumentParts {
    pub jvm: Vec<String>,
    pub app: Vec<String>,
}

fn format_jvm_memory_flag(prefix: &str, gb: f64) -> String {
    let clamped = gb.max(0.0);
    if clamped.fract() != 0.0 {
        format!("{prefix}{}M", (clamped * 1024.0).round() as u64)
    } else {
        format!("{prefix}{}G", clamped as u64)
    }
}

pub fn build_launch_argument_parts(options: &LaunchArgumentOptions) -> Result<LaunchArgumentParts> {
    let classification = classify_java_args(&options.custom_java_args);
    if classification.has_launch_target_override {
        return Err(RuntimeError::InstallationState(format!(
            "Process argument sink rejected launch target override: custom Java arguments contain an unauthorized launch target override: {}",
            classification.launch_target_violations.join(", ")
        )));
    }
    let policy_classification =
        crate::policy_config::java_args_policy::classify_java_args(&options.custom_java_args);
    if policy_classification.is_privileged {
        return Err(RuntimeError::InstallationState(format!(
            "Process argument sink rejected privileged custom Java arguments: {}",
            policy_classification.privileged_reasons.join(", ")
        )));
    }

    let raw_uuid = options.uuid.replace('-', "");
    let has_custom_error_file = options
        .custom_java_args
        .iter()
        .any(|a| a.starts_with("-XX:ErrorFile="));
    let xms = options.ram_gb.min(2.0);
    let natives_dir = options.game_dir.join("natives");
    let crash_file = options
        .game_dir
        .join("crash-reports")
        .join("hs_err_pid%p.log");

    let mut jvm = vec![
        format_jvm_memory_flag("-Xmx", options.ram_gb),
        format_jvm_memory_flag("-Xms", xms),
        "-XX:+UseZGC".to_string(),
        "-XX:+DisableExplicitGC".to_string(),
        "-XX:+AlwaysPreTouch".to_string(),
        "-Dfabric.disableTelemetry=true".to_string(),
        format!("-Djava.library.path={}", natives_dir.display()),
        format!(
            "-Dminecraft.applet.TargetDirectory={}",
            options.game_dir.display()
        ),
    ];
    if let Some(ref sid) = options.session_id {
        jvm.push(session_marker_arg(sid));
    }
    if let Some(port) = options.music_audio_port {
        jvm.push(format!("-D{MUSIC_AUDIO_PORT_PROPERTY}={port}"));
    }
    if !has_custom_error_file {
        jvm.push(format!("-XX:ErrorFile={}", crash_file.display()));
    }
    jvm.extend(options.custom_java_args.clone());
    jvm.push("-cp".to_string());
    jvm.push(options.classpath_string.clone());

    let mut app = vec![
        options.main_class.clone(),
        "--username".to_string(),
        options.username.clone(),
        "--version".to_string(),
        options.runtime.minecraft.clone(),
        "--gameDir".to_string(),
        options.game_dir.to_string_lossy().into_owned(),
        "--assetsDir".to_string(),
        options
            .game_dir
            .join("assets")
            .to_string_lossy()
            .into_owned(),
        "--assetIndex".to_string(),
        options.asset_index.clone(),
        "--uuid".to_string(),
        raw_uuid,
        "--accessToken".to_string(),
        options.token.clone(),
        "--userType".to_string(),
        "msa".to_string(),
        "--versionType".to_string(),
        "release".to_string(),
        "--userProperties".to_string(),
        "{}".to_string(),
    ];
    if let Some(ref server) = options.auto_connect_server {
        app.push("--quickPlayMultiplayer".to_string());
        app.push(server.clone());
    }

    Ok(LaunchArgumentParts { jvm, app })
}

pub fn spawn_detached_process(
    exe: &Path,
    args: &[String],
    cwd: &Path,
    pipe_stdio: bool,
) -> std::io::Result<Child> {
    spawn_detached_process_with_env(exe, args, cwd, pipe_stdio, &[])
}

pub fn spawn_detached_process_with_env(
    exe: &Path,
    args: &[String],
    cwd: &Path,
    pipe_stdio: bool,
    extra_env: &[(&str, &str)],
) -> std::io::Result<Child> {
    let mut cmd = Command::new(exe);
    cmd.args(args).current_dir(cwd).stdin(Stdio::null());
    for &(k, v) in extra_env {
        cmd.env(k, v);
    }
    if pipe_stdio {
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    } else {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }

    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS | CREATE_NO_WINDOW);
    }

    #[cfg(unix)]
    unsafe {
        unsafe extern "C" {
            fn setsid() -> i32;
        }
        cmd.pre_exec(|| {
            if setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    cmd.spawn()
}

pub struct GameLaunchRequest {
    pub user_data_dir: PathBuf,
    pub game_dir: PathBuf,
    pub user: UserProfile,
    pub stored_mc_token: Option<String>,
    pub ram_gb: f64,
    pub java_path: Option<String>,
    pub java_args: Option<String>,
    pub skip_auto_join: bool,
    pub separate_music_audio: bool,
    pub release_override: Option<ReleaseDescriptor>,
    pub on_progress: Option<ProgressCallback>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveGameSessionInfo {
    pub session_id: String,
    pub game_dir: PathBuf,
    pub process_start_time_ms: Option<u64>,
}

struct RunnerState {
    is_starting: bool,
    adoption_pending: bool,
    running_pid: Option<u32>,
    running_session_id: Option<String>,
    running_game_dir: Option<PathBuf>,
    adopted_pid: Option<u32>,
    adopted_session_id: Option<String>,
    adopted_record: Option<GameSessionRecord>,
    released_for_shutdown: bool,
    pending_argfile: Option<LaunchArgfile>,
    music_audio_helper: Option<MusicAudioHelperSession>,
    maximizer: Option<WindowMaximizerHandle>,
    exit_notify: Option<Arc<Notify>>,
    stop_adoption: Arc<std::sync::atomic::AtomicBool>,
}

impl Default for RunnerState {
    fn default() -> Self {
        Self {
            is_starting: false,
            adoption_pending: false,
            running_pid: None,
            running_session_id: None,
            running_game_dir: None,
            adopted_pid: None,
            adopted_session_id: None,
            adopted_record: None,
            released_for_shutdown: false,
            pending_argfile: None,
            music_audio_helper: None,
            maximizer: None,
            exit_notify: None,
            stop_adoption: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
}

pub struct GameRunner {
    state: Arc<Mutex<RunnerState>>,
    probe: Arc<dyn ProcessProbe>,
    adopted_poll_ms: u64,
    adoption_retry_ms: u64,
    adoption_attempts: usize,
}

impl Default for GameRunner {
    fn default() -> Self {
        Self::new(Arc::new(SystemProcessProbe))
    }
}

impl GameRunner {
    pub fn new(probe: Arc<dyn ProcessProbe>) -> Self {
        Self {
            state: Arc::new(Mutex::new(RunnerState::default())),
            probe,
            adopted_poll_ms: 2000,
            adoption_retry_ms: 5000,
            adoption_attempts: 3,
        }
    }

    pub fn with_timings(
        mut self,
        adopted_poll_ms: u64,
        adoption_retry_ms: u64,
        adoption_attempts: usize,
    ) -> Self {
        self.adopted_poll_ms = adopted_poll_ms;
        self.adoption_retry_ms = adoption_retry_ms;
        self.adoption_attempts = adoption_attempts.max(1);
        self
    }

    pub fn is_game_running(&self) -> bool {
        let st = self.state.lock().unwrap();
        st.is_starting
            || st.adoption_pending
            || st.running_pid.is_some()
            || st.adopted_pid.is_some()
    }

    /// True only when a Minecraft JVM process is actually spawned or adopted (excludes pre-spawn bootstrap).
    pub fn is_process_running(&self) -> bool {
        self.running_pid().is_some()
    }

    pub fn adopted_pid(&self) -> Option<u32> {
        self.state.lock().unwrap().adopted_pid
    }

    pub fn running_pid(&self) -> Option<u32> {
        let st = self.state.lock().unwrap();
        st.running_pid.or(st.adopted_pid)
    }

    pub fn active_session_info(&self) -> Option<ActiveGameSessionInfo> {
        let st = self.state.lock().unwrap();
        if st.running_pid.is_some()
            && let (Some(sid), Some(dir)) =
                (st.running_session_id.as_ref(), st.running_game_dir.as_ref())
        {
            return Some(ActiveGameSessionInfo {
                session_id: sid.clone(),
                game_dir: dir.clone(),
                process_start_time_ms: None,
            });
        }
        if st.adopted_pid.is_some()
            && let Some(rec) = st.adopted_record.as_ref()
        {
            return Some(ActiveGameSessionInfo {
                session_id: rec.session_id.clone(),
                game_dir: PathBuf::from(&rec.game_dir),
                process_start_time_ms: rec.process_start_time_ms,
            });
        }
        None
    }

    pub async fn adopt_running_game<FLog, FExit>(
        &self,
        user_data_dir: &Path,
        game_dir: &Path,
        on_log: FLog,
        on_exit: FExit,
    ) -> Option<u32>
    where
        FLog: Fn(GameLogEntry) + Send + Sync + 'static,
        FExit: FnOnce(Option<i32>) + Send + 'static,
    {
        let _ = scrub_jvm_crash_files(&resolve_store_game_dir(game_dir));
        sweep_stale_launch_argfiles(None, Duration::from_secs(120));

        let record = read_game_session(user_data_dir)?;

        {
            let mut st = self.state.lock().unwrap();
            if st.is_starting
                || st.adoption_pending
                || st.running_pid.is_some()
                || st.adopted_pid.is_some()
            {
                return None;
            }
            st.adoption_pending = true;
        }

        let mut verdict = GameSessionVerdict::Unknown;
        for attempt in 1..=self.adoption_attempts {
            verdict = classify_game_session(&record, self.probe.as_ref());
            if matches!(
                verdict,
                GameSessionVerdict::Dead | GameSessionVerdict::Mismatch
            ) {
                clear_game_session(user_data_dir, Some(&record.session_id));
                self.state.lock().unwrap().adoption_pending = false;
                return None;
            }
            if verdict == GameSessionVerdict::Adoptable {
                break;
            }
            if attempt < self.adoption_attempts {
                tokio::time::sleep(Duration::from_millis(self.adoption_retry_ms)).await;
            }
        }

        {
            let mut st = self.state.lock().unwrap();
            st.adoption_pending = false;
            if verdict != GameSessionVerdict::Adoptable
                || st.is_starting
                || st.running_pid.is_some()
                || st.adopted_pid.is_some()
            {
                return None;
            }
            st.adopted_pid = Some(record.pid);
            st.adopted_session_id = Some(record.session_id.clone());
            st.adopted_record = Some(record.clone());
            st.stop_adoption
                .store(false, std::sync::atomic::Ordering::Release);
        }

        let pid = record.pid;
        let session_id = record.session_id.clone();
        let rec_game_dir = PathBuf::from(&record.game_dir);
        let user_data = user_data_dir.to_path_buf();
        let state_arc = Arc::clone(&self.state);
        let probe_arc = Arc::clone(&self.probe);
        let poll_ms = self.adopted_poll_ms;
        let stop_flag = Arc::clone(&self.state.lock().unwrap().stop_adoption);

        let latest_log_path = resolve_store_game_dir(&rec_game_dir)
            .join("logs")
            .join("latest.log");
        let mut log_offset = fs::metadata(&latest_log_path).map(|m| m.len()).unwrap_or(0);

        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(poll_ms)).await;
                if stop_flag.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                if let Some(new_offset) = tail_log_file(&latest_log_path, log_offset, &on_log) {
                    log_offset = new_offset;
                }
                if !probe_arc.is_alive(pid) {
                    let mut st = state_arc.lock().unwrap();
                    st.adopted_pid = None;
                    st.adopted_session_id = None;
                    st.adopted_record = None;
                    drop(st);
                    clear_game_session(&user_data, Some(&session_id));
                    let _ = scrub_jvm_crash_files(&resolve_store_game_dir(&rec_game_dir));
                    on_exit(None);
                    break;
                }
            }
        });

        Some(pid)
    }

    pub async fn launch_game<FLog, FExit>(
        &self,
        req: GameLaunchRequest,
        on_log: FLog,
        on_exit: FExit,
    ) -> Result<u32>
    where
        FLog: Fn(GameLogEntry) + Send + Sync + 'static,
        FExit: FnOnce(Option<i32>) + Send + 'static,
    {
        {
            let mut st = self.state.lock().unwrap();
            if st.adoption_pending {
                return Err(RuntimeError::Other(
                    "Still checking whether Minecraft is running from a previous launcher session. Try again in a moment.".to_string(),
                ));
            }
            if st.is_starting || st.running_pid.is_some() || st.adopted_pid.is_some() {
                return Err(RuntimeError::Other(
                    "Minecraft is already running!".to_string(),
                ));
            }
            st.is_starting = true;
            st.released_for_shutdown = false;
        }

        let res = self.launch_game_inner(req, on_log, on_exit).await;
        if res.is_err() {
            let mut st = self.state.lock().unwrap();
            st.is_starting = false;
            if let Some(af) = st.pending_argfile.take() {
                af.dispose();
            }
        }
        res
    }

    async fn launch_game_inner<FLog, FExit>(
        &self,
        req: GameLaunchRequest,
        on_log: FLog,
        on_exit: FExit,
    ) -> Result<u32>
    where
        FLog: Fn(GameLogEntry) + Send + Sync + 'static,
        FExit: FnOnce(Option<i32>) + Send + 'static,
    {
        let live_token: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let live_token_cb = Arc::clone(&live_token);
        let raw_on_log: Arc<dyn Fn(GameLogEntry) + Send + Sync> = Arc::new(on_log);
        let log_arc: Arc<dyn Fn(GameLogEntry) + Send + Sync> =
            Arc::new(move |mut entry: GameLogEntry| {
                if let Some(ref tok) = *live_token_cb.lock().unwrap()
                    && tok.len() >= 8
                    && entry.message.contains(tok.as_str())
                {
                    entry.message = entry.message.replace(tok.as_str(), "[REDACTED]");
                }
                raw_on_log(entry);
            });
        let emit_log = |level: GameLogLevel, msg: &str| {
            log_arc(GameLogEntry {
                timestamp: current_time_hms(),
                level,
                message: msg.to_string(),
            });
        };

        let identity =
            resolve_launch_identity(&req.user, req.stored_mc_token.as_deref(), current_unix_ms())
                .map_err(|reason| RuntimeError::AuthRequired {
                reason,
                message: launch_sign_in_message(reason).to_string(),
            })?;
        *live_token.lock().unwrap() = Some(identity.token.clone());

        let release = if let Some(rel) = req.release_override {
            rel
        } else {
            let release_path = req.game_dir.join(".lampas").join("release.json");
            let install_path = req.game_dir.join(".lampas").join("installation.json");
            if !release_path.exists() || !install_path.exists() {
                return Err(RuntimeError::InstallationState(
                    "The pack isn't installed yet. Press Play with pack updates on, or use Repair game files in Settings.".to_string(),
                ));
            }
            check_physical_ancestry(&req.game_dir, &release_path, true)?;
            check_physical_ancestry(&req.game_dir, &install_path, true)?;
            let meta = fs::symlink_metadata(&release_path)?;
            if is_reparse_or_symlink(&meta)
                || !meta.is_file()
                || meta.len() > JSON_LIMIT_BYTES as u64
            {
                return Err(RuntimeError::InstallationState(
                    "Your game files don't match the current pack. Use Repair game files in Settings.".to_string(),
                ));
            }
            let rel: ReleaseDescriptor = serde_json::from_slice(&fs::read(&release_path)?).map_err(|_| {
                RuntimeError::InstallationState(
                    "Your game files don't match the current pack. Use Repair game files in Settings.".to_string(),
                )
            })?;
            rel
        };

        let runtime = validate_runtime_definition(
            &MinecraftRuntimeDefinition {
                minecraft: release.minecraft.clone(),
                loader: release.loader.clone(),
            },
            "release descriptor",
        )?;

        if let Some(ref launch) = release.launch
            && let Some(ref req_packs) = launch.required_resource_packs
            && !req_packs.is_empty()
        {
            emit_log(
                GameLogLevel::Info,
                &format!(
                    "Verifying {} required Lampas resource pack(s)...",
                    req_packs.len()
                ),
            );
            verify_required_resource_packs(&req.game_dir, req_packs).await?;
            emit_log(GameLogLevel::Info, "Required resource pack(s) verified.");
        }

        emit_log(
            GameLogLevel::Info,
            "Preparing Standalone Minecraft + Fabric Environment (Java 25)...",
        );
        emit_log(
            GameLogLevel::Info,
            &format!("Game Directory: {}", req.game_dir.display()),
        );
        let launch_dir = resolve_store_game_dir(&req.game_dir);
        let _ = scrub_jvm_crash_files(&launch_dir);
        sweep_stale_launch_argfiles(None, Duration::from_secs(120));

        let log_clone = Arc::clone(&log_arc);
        let java_exe = JavaRuntimeManager::ensure_java_25_with_progress(
            &launch_dir,
            req.java_path.as_deref(),
            VerificationMode::Fast,
            &move |msg| {
                log_clone(GameLogEntry {
                    timestamp: current_time_hms(),
                    level: GameLogLevel::Info,
                    message: msg.to_string(),
                });
            },
            req.on_progress.as_ref(),
        )
        .await?;

        let log_clone2 = Arc::clone(&log_arc);
        let env = MinecraftBootstrap::prepare_game_environment_with_progress(
            &launch_dir,
            &runtime,
            VerificationMode::Fast,
            None,
            &move |msg| {
                log_clone2(GameLogEntry {
                    timestamp: current_time_hms(),
                    level: GameLogLevel::Info,
                    message: msg.to_string(),
                });
            },
            req.on_progress.as_ref(),
        )
        .await?;

        let cp_sep = if cfg!(windows) { ";" } else { ":" };
        let classpath_string = env
            .classpath
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(cp_sep);

        let custom_java_args = parse_java_args(req.java_args.as_deref().unwrap_or(""));
        let mut auto_connect_server = release
            .launch
            .as_ref()
            .and_then(|l| {
                if l.auto_connect == Some(true) {
                    l.server.as_deref()
                } else {
                    None
                }
            })
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        if auto_connect_server.is_some() && req.skip_auto_join {
            emit_log(
                GameLogLevel::Info,
                "Auto-join is turned off in Settings; starting at the title screen.",
            );
            auto_connect_server = None;
        } else if let Some(ref srv) = auto_connect_server
            && !is_valid_server_address(srv)
        {
            return Err(RuntimeError::InvalidInput(format!(
                "Malformed auto-connect server address: '{srv}'"
            )));
        }

        let mut music_helper: Option<MusicAudioHelperSession> = None;
        if cfg!(windows) && req.separate_music_audio {
            if let Some(helper_exe) = resolve_helper_exe() {
                match spawn_music_audio_helper(&helper_exe).await {
                    Ok(session) => {
                        emit_log(
                            GameLogLevel::Info,
                            &format!(
                                "Started Lampas Music Audio helper (PID {:?}) for separate OBS/Twitch VOD routing.",
                                session.pid()
                            ),
                        );
                        music_helper = Some(session);
                    }
                    Err(err) => {
                        emit_log(
                            GameLogLevel::Warn,
                            &format!(
                                "Could not start Lampas Music Audio helper ({err}); falling back to default game audio."
                            ),
                        );
                    }
                }
            } else {
                emit_log(
                    GameLogLevel::Warn,
                    "Separate music audio channel is enabled, but lampas-music-audio binary was not found next to the launcher; using default game audio.",
                );
            }
        }

        let session_id = new_game_session_id();
        let parts = build_launch_argument_parts(&LaunchArgumentOptions {
            game_dir: launch_dir.clone(),
            ram_gb: if req.ram_gb > 0.0 { req.ram_gb } else { 8.0 },
            runtime,
            asset_index: env.asset_index,
            username: identity.username,
            uuid: identity.uuid,
            token: identity.token,
            custom_java_args: custom_java_args.clone(),
            main_class: env.main_class,
            classpath_string,
            auto_connect_server,
            session_id: Some(session_id.clone()),
            music_audio_port: music_helper.as_ref().map(|h| h.port),
        })?;

        let _ = fs::create_dir_all(launch_dir.join("crash-reports"));

        let mut spawn_args = parts.jvm.clone();
        // Keep @argfile disabled on Windows: Windows process command lines are not
        // world-readable to other local users, whereas writing a plaintext argfile
        // into %TEMP% would introduce a new local-disk exposure (per 8470aa8:src/game-runner.ts).
        #[cfg(not(windows))]
        if custom_java_args.iter().any(|a| a == "--disable-@files") {
            return Err(RuntimeError::InstallationState(
                "The --disable-@files Java argument is not supported on this platform.".to_string(),
            ));
        }
        if cfg!(not(windows)) {
            let af = write_launch_argfile(&parts.app, None)?;
            spawn_args.push(format!("@{}", af.path.display()));
            self.state.lock().unwrap().pending_argfile = Some(af);
        } else {
            spawn_args.extend(parts.app);
        }

        if let Some(ref cb) = req.on_progress {
            cb(SyncProgress {
                status: SyncStatus::Staging,
                message: "Starting Minecraft…".to_string(),
                current_file: None,
                files_completed: 0,
                total_files: 0,
                percent: 99.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            });
        }
        emit_log(
            GameLogLevel::Info,
            &format!(
                "Starting Minecraft client via {}...",
                parts.jvm.last().map(String::as_str).unwrap_or("")
            ),
        );

        let mut extra_env: Vec<(&str, &str)> = Vec::new();
        if let Some(ref helper) = music_helper {
            extra_env.push((MUSIC_AUDIO_TOKEN_ENV, helper.token.as_str()));
        }
        let mut child = match spawn_detached_process_with_env(
            &java_exe,
            &spawn_args,
            &launch_dir,
            true,
            &extra_env,
        ) {
            Ok(c) => c,
            Err(err) => {
                if let Some(mut helper) = music_helper {
                    helper.terminate().await;
                }
                return Err(err.into());
            }
        };
        let pid = child.id().unwrap_or(0);
        let exit_notify = Arc::new(Notify::new());

        {
            let mut st = self.state.lock().unwrap();
            st.is_starting = false;
            st.running_pid = Some(pid);
            st.running_session_id = Some(session_id.clone());
            st.running_game_dir = Some(launch_dir.clone());
            st.music_audio_helper = music_helper;
            st.exit_notify = Some(Arc::clone(&exit_notify));
        }

        if pid > 0 {
            let exe_name = self.probe.read_executable_name(pid).or_else(|| {
                java_exe
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_ascii_lowercase())
            });
            let start_ms = self.probe.read_process_start_time_ms(pid);
            let _ = write_game_session(
                &req.user_data_dir,
                &GameSessionRecord {
                    version: 1,
                    pid,
                    session_id: session_id.clone(),
                    started_at: current_iso8601_utc(),
                    game_dir: launch_dir.to_string_lossy().into_owned(),
                    process_start_time_ms: start_ms,
                    executable_name: exe_name,
                },
            );
        }

        let max_log = Arc::clone(&log_arc);
        let maximizer = maximize_game_window(pid, move |code| {
            if let Some(c) = code {
                if c == MaximizeExit::Maximized {
                    max_log(GameLogEntry {
                        timestamp: current_time_hms(),
                        level: GameLogLevel::Info,
                        message: "Maximized Minecraft window.".to_string(),
                    });
                } else if !matches!(c, MaximizeExit::ProcessGone | MaximizeExit::NotMaximizable) {
                    max_log(GameLogEntry {
                        timestamp: current_time_hms(),
                        level: GameLogLevel::Warn,
                        message: format!(
                            "Could not maximize Minecraft window (code {}).",
                            c as i32
                        ),
                    });
                }
            }
        });
        self.state.lock().unwrap().maximizer = maximizer;

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let state_for_stdout = Arc::clone(&self.state);
        let log_for_stdout = Arc::clone(&log_arc);
        let stdout_task = tokio::spawn(async move {
            if let Some(mut out) = stdout {
                let mut framer = ProcessLogFramer::new(
                    GameLogLevel::Info,
                    move |entry| log_for_stdout(entry),
                    None,
                );
                let mut buf = [0u8; 8192];
                let mut disposed = false;
                loop {
                    match out.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if !disposed {
                                disposed = true;
                                if let Some(af) =
                                    state_for_stdout.lock().unwrap().pending_argfile.take()
                                {
                                    af.dispose();
                                }
                            }
                            framer.push_chunk(&buf[..n]);
                        }
                    }
                }
                framer.finish_once();
            }
        });

        let log_for_stderr = Arc::clone(&log_arc);
        let stderr_task = tokio::spawn(async move {
            if let Some(mut err) = stderr {
                let mut framer = ProcessLogFramer::new(
                    GameLogLevel::Warn,
                    move |entry| log_for_stderr(entry),
                    None,
                );
                let mut buf = [0u8; 8192];
                loop {
                    match err.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => framer.push_chunk(&buf[..n]),
                    }
                }
                framer.finish_once();
            }
        });

        // 30s fallback argfile disposal
        let state_for_timer = Arc::clone(&self.state);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            if let Some(af) = state_for_timer.lock().unwrap().pending_argfile.take() {
                af.dispose();
            }
        });

        let state_for_exit = Arc::clone(&self.state);
        let user_data_dir = req.user_data_dir.clone();
        let log_for_exit = Arc::clone(&log_arc);
        tokio::spawn(async move {
            let status = child.wait().await.ok();
            let code = status.and_then(|s| s.code());
            let _ = stdout_task.await;
            let _ = stderr_task.await;

            let (released, helper_to_stop) = {
                let mut st = state_for_exit.lock().unwrap();
                if let Some(af) = st.pending_argfile.take() {
                    af.dispose();
                }
                if let Some(m) = st.maximizer.take() {
                    m.cancel();
                }
                let helper = st.music_audio_helper.take();
                st.running_pid = None;
                st.running_session_id = None;
                st.running_game_dir = None;
                st.exit_notify = None;
                (st.released_for_shutdown, helper)
            };
            if let Some(mut helper) = helper_to_stop {
                helper.terminate().await;
            }

            let _ = scrub_jvm_crash_files(&launch_dir);
            if !released {
                clear_game_session(&user_data_dir, Some(&session_id));
            }
            exit_notify.notify_waiters();
            log_for_exit(GameLogEntry {
                timestamp: current_time_hms(),
                level: if code == Some(0) {
                    GameLogLevel::Info
                } else {
                    GameLogLevel::Error
                },
                message: format!("Minecraft exited with code {code:?}"),
            });
            on_exit(code);
        });

        Ok(pid)
    }

    pub async fn kill_game(&self, timeout_ms: u64) {
        let (pid, adopted_rec, notify) = {
            let st = self.state.lock().unwrap();
            (
                st.running_pid.or(st.adopted_pid),
                if st.running_pid.is_none() {
                    st.adopted_record.clone()
                } else {
                    None
                },
                st.exit_notify.clone(),
            )
        };
        let Some(pid) = pid else {
            return;
        };

        // Re-verify adopted session identity right before terminating to guard against PID reuse.
        if let Some(ref rec) = adopted_rec
            && classify_game_session(rec, self.probe.as_ref()) != GameSessionVerdict::Adoptable
        {
            return;
        }

        self.probe.terminate(pid, false);
        let first_wait = Duration::from_millis(timeout_ms.min(2500));

        if let Some(ref n) = notify {
            let _ = tokio::time::timeout(first_wait, n.notified()).await;
        } else {
            wait_pid_exit(self.probe.as_ref(), pid, first_wait).await;
        }

        if self.probe.is_alive(pid) {
            if let Some(ref rec) = adopted_rec
                && classify_game_session(rec, self.probe.as_ref()) != GameSessionVerdict::Adoptable
            {
                return;
            }
            self.probe.terminate(pid, true);
            let second_wait = Duration::from_millis(timeout_ms.saturating_sub(2500).max(1000));
            if let Some(ref n) = notify {
                let _ = tokio::time::timeout(second_wait, n.notified()).await;
            } else {
                wait_pid_exit(self.probe.as_ref(), pid, second_wait).await;
            }
        }
    }

    pub fn release_for_shutdown(&self) {
        let mut st = self.state.lock().unwrap();
        st.released_for_shutdown = true;
        if let Some(af) = st.pending_argfile.take() {
            af.dispose();
        }
        if let Some(m) = st.maximizer.take() {
            m.cancel();
        }
        if let Some(mut helper) = st.music_audio_helper.take() {
            helper.detach();
        }
        st.stop_adoption
            .store(true, std::sync::atomic::Ordering::Release);
        st.adopted_pid = None;
        st.adopted_session_id = None;
        st.adopted_record = None;
    }
}

async fn wait_pid_exit(probe: &dyn ProcessProbe, pid: u32, max_wait: Duration) {
    let deadline = Instant::now() + max_wait;
    while Instant::now() < deadline {
        if !probe.is_alive(pid) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

const TAIL_MAX_LINE_BYTES: usize = 16 * 1024;

pub fn tail_log_file<F>(path: &Path, offset: u64, on_log: &F) -> Option<u64>
where
    F: Fn(GameLogEntry),
{
    let meta = fs::metadata(path).ok()?;
    let len = meta.len();
    let mut start = if len < offset { 0 } else { offset };
    if len == start {
        return Some(start);
    }
    let mut f = fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut reader = BufReader::new(f);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = match std::io::Read::by_ref(&mut reader)
            .take(TAIL_MAX_LINE_BYTES as u64)
            .read_until(b'\n', &mut buf)
        {
            Ok(n) => n,
            Err(_) => break,
        };
        if n == 0 {
            break;
        }
        start += n as u64;
        let text = String::from_utf8_lossy(&buf);
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            on_log(GameLogEntry {
                timestamp: current_time_hms(),
                level: GameLogLevel::Info,
                message: super::internal::sanitize_log_text(trimmed),
            });
        }
        buf.clear();
    }
    Some(start)
}
