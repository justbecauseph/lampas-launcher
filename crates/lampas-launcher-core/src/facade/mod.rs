//! Unified `LauncherService` facade connecting all core subsystems (Phase 3, Track 1).

pub mod bench;

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use serde::Deserialize;

use crate::auth_services::auth::LauncherAuth;
use crate::auth_services::cosmetics::{CosmeticImageBroker, create_mod_icon_resolver};
use crate::auth_services::credential_store::CredentialStore;
use crate::auth_services::discord_presence::{
    DISCORD_APP_ID, DiscordPresenceManager, InGamePresenceFile, PresenceContext, build_activity,
    cleanup_presence_file, read_valid_in_game_presence,
};
use crate::auth_services::normalize_portal_url;
use crate::auth_services::server_status::ServerStatusClient;
use crate::auth_services::session_manager::SessionManager;
use crate::auth_services::update_check::{
    LauncherUpdateChecker, STORE_APP_URI, is_newer, parse_semver,
};
use crate::mc_runtime::client_content::{ClientModManager, ResourcePackManager, ShaderPackManager};
use crate::mc_runtime::game_runner::{
    GameLaunchRequest, GameRunner, launch_sign_in_message, resolve_launch_identity,
};
use crate::mc_runtime::game_session::SystemProcessProbe;
use crate::mc_runtime::game_start_watcher::GameStartWatcher;
use crate::mc_runtime::internal::current_unix_ms;
use crate::platform_win;
use crate::policy_config::{
    ConfigManager, LauncherLogger, LauncherOperationType, OperationCoordinator, classify_java_args,
    config_manager::{default_config, default_game_dir, to_external_path},
    get_user_data_dir, parse_java_args, validate_web_url,
};
use crate::sync_storage::{
    ClientManifest, GameDirectoryManager, LauncherSync, SyncOptions, SyncSafety, build_mod_catalog,
    game_files_removal::{
        measure_entry_bytes, plan_game_files_removal_for_folder, remove_game_files_for_folder,
    },
    get_installed_runtime, resolve_safe_game_subfolder, scan_game_dir_storage,
};
use crate::types::{
    AuthStorageStatusDto, CosmeticImageResult, CustomShaderPack, DiagnosticExportResult,
    DiagnosticUploadResult, DirectoryMoveProgress, DirectoryMoveResult, DirectoryStatus,
    DirectoryValidationResult, GameDirStorageReport, GameFilesRemovalPlanDto,
    GameFilesRemovalResultDto, GameLogEntry, InstalledRuntimeInfo, KnownLocationId,
    LAUNCHER_VERSION, LaunchBlockReason, LaunchReadiness, LauncherConfig, LauncherUpdateInfo,
    MinecraftServerState, ModCatalogEntry, PresenceFreshness, ReleaseDescriptor,
    RendererSettingsDto, RendererUserProfile, ResourcePackListing, ServerPlayersInfo,
    ServerPresenceInfo, ServerStateInfo, ServerStatus, SyncProgress, SyncResult, SyncStatus,
    UpdateSettingsDto, UserProfile,
};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChannelPointerResponse {
    #[allow(dead_code)]
    channel: String,
    version: String,
    release: String,
}

#[derive(Debug, Clone)]
struct CachedModCatalog {
    key: String,
    fetched_at: Instant,
    entries: Vec<ModCatalogEntry>,
}

const MOD_CATALOG_TTL: Duration = Duration::from_secs(300);
const LOG_RING_CAPACITY: usize = 1000;
const PRESENCE_REFRESH_THROTTLE: Duration = Duration::from_secs(1);

fn is_same_origin(portal: &str, url: &str) -> bool {
    let (Ok(p), Ok(u)) = (url::Url::parse(portal), url::Url::parse(url)) else {
        return false;
    };
    p.origin() == u.origin()
}

fn push_log_entry(
    logs: &Mutex<VecDeque<GameLogEntry>>,
    log_seq: &AtomicU64,
    dropped_logs: &Mutex<u64>,
    entry: GameLogEntry,
) {
    if let Ok(mut guard) = logs.lock() {
        if guard.len() >= LOG_RING_CAPACITY {
            guard.pop_front();
            if let Ok(mut dropped) = dropped_logs.lock() {
                *dropped = dropped.saturating_add(1);
            }
        }
        guard.push_back(entry);
        log_seq.fetch_add(1, Ordering::Release);
    }
}

pub type GameExitState = Arc<Mutex<Option<(u64, Option<i32>)>>>;
type CachedInGamePresence = Arc<Mutex<Option<(Instant, Option<InGamePresenceFile>)>>>;

pub struct LauncherService {
    pub user_data_dir: PathBuf,
    pub credential_store: Arc<CredentialStore>,
    pub session_manager: Arc<SessionManager>,
    pub auth: Arc<LauncherAuth>,
    pub cosmetics: Arc<CosmeticImageBroker>,
    pub server_status: ServerStatusClient,
    pub update_checker: LauncherUpdateChecker,
    pub game_runner: Arc<GameRunner>,
    pub discord_presence: Arc<DiscordPresenceManager>,
    pub logs: Arc<Mutex<VecDeque<GameLogEntry>>>,
    log_seq: Arc<AtomicU64>,
    pub dropped_logs: Arc<Mutex<u64>>,
    pub last_sync_progress: Arc<Mutex<SyncProgress>>,
    pub last_move_progress: Arc<Mutex<Option<DirectoryMoveProgress>>>,
    pub game_started_at_ms: Arc<Mutex<Option<u64>>>,
    pub last_game_exit: GameExitState,
    game_exit_seq: Arc<AtomicU64>,
    last_server_status: Arc<Mutex<Option<ServerStatus>>>,
    last_in_game_presence: CachedInGamePresence,
    last_presence_refresh_at: Arc<Mutex<Option<Instant>>>,
    pub cached_manifest: Arc<Mutex<Option<ClientManifest>>>,
    cached_mod_catalog: Arc<Mutex<Option<CachedModCatalog>>>,
    pub http_client: reqwest::Client,
    self_weak: Arc<OnceLock<Weak<Self>>>,
}

impl LauncherService {
    pub async fn initialize() -> Result<Arc<Self>> {
        // 1. Resolve userData & initialize logger
        let user_data_dir = get_user_data_dir();
        std::fs::create_dir_all(&user_data_dir)?;
        let logger = LauncherLogger::init(user_data_dir.join("logs"))?;
        logger.info("[Startup] Initializing Lampas Launcher Rust core");

        // 2. Load config (resolves Store LocalCache via platform_win inside ConfigManager)
        let mut cfg = ConfigManager::load();

        // 3. Run startup move recovery BEFORE any mutations
        match GameDirectoryManager::recover_interrupted_move(&user_data_dir) {
            Ok(Some(recovered_dir)) => {
                logger.info(&format!(
                    "[Startup] Recovered interrupted directory move to {recovered_dir}"
                ));
                cfg.game_dir = recovered_dir;
                cfg.game_dir_configured = Some(true);
                if let Err(err) = ConfigManager::save(&cfg) {
                    logger.error(&format!(
                        "[Startup] Failed to persist recovered game directory: {err}"
                    ));
                    OperationCoordinator::block_mutations(format!("{err}"));
                }
            }
            Ok(None) => {}
            Err(err) => {
                logger.error(&format!("[Startup] Move recovery failed: {err}"));
                OperationCoordinator::block_mutations(format!("{err}"));
            }
        }

        // 4. Initialize CredentialStore & SessionManager (scrubs legacy config.json secrets)
        let credential_store = Arc::new(CredentialStore::new(user_data_dir.clone()));
        let session_manager = Arc::new(SessionManager::new(
            Arc::clone(&credential_store),
            &cfg.portal_url,
        )?);
        let config_path = ConfigManager::config_path();
        if let Err(err) = session_manager.initialize(Some(&config_path)) {
            logger.warn(&format!("[Startup] Session init warning: {err}"));
        }

        let auth = Arc::new(LauncherAuth::new());
        let cosmetics = Arc::new(CosmeticImageBroker::new(
            cfg.external_images.unwrap_or(true),
        ));
        let server_status = ServerStatusClient::new(Duration::from_secs(5));
        let update_checker = LauncherUpdateChecker::new(LAUNCHER_VERSION);
        let game_runner = Arc::new(GameRunner::new(Arc::new(SystemProcessProbe)));
        let discord_presence =
            DiscordPresenceManager::new(DISCORD_APP_ID, cfg.discord_presence.unwrap_or(false));
        let logs = Arc::new(Mutex::new(VecDeque::new()));
        let log_seq = Arc::new(AtomicU64::new(0));
        let dropped_logs = Arc::new(Mutex::new(0u64));
        let game_started_at_ms = Arc::new(Mutex::new(None));
        let last_game_exit = Arc::new(Mutex::new(None));
        let game_exit_seq = Arc::new(AtomicU64::new(0));
        let self_weak: Arc<OnceLock<Weak<Self>>> = Arc::new(OnceLock::new());

        // 5. Adopt any detached running Minecraft 26.2 process
        let game_dir = PathBuf::from(&cfg.game_dir);
        let game_dir_adopt_exit = game_dir.clone();
        let logs_ref = Arc::clone(&logs);
        let log_seq_adopt = Arc::clone(&log_seq);
        let dropped_adopt = Arc::clone(&dropped_logs);
        let started_adopt = Arc::clone(&game_started_at_ms);
        let exit_adopt = Arc::clone(&last_game_exit);
        let seq_adopt = Arc::clone(&game_exit_seq);
        let svc_weak_adopt = Arc::clone(&self_weak);
        let _ = game_runner
            .adopt_running_game(
                &user_data_dir,
                &game_dir,
                move |entry| {
                    push_log_entry(&logs_ref, &log_seq_adopt, &dropped_adopt, entry);
                },
                move |code| {
                    OperationCoordinator::set_game_running(false);
                    *started_adopt.lock().unwrap() = None;
                    cleanup_presence_file(&platform_win::resolve_store_game_dir(
                        &game_dir_adopt_exit,
                    ));
                    let seq = seq_adopt.fetch_add(1, Ordering::SeqCst) + 1;
                    *exit_adopt.lock().unwrap() = Some((seq, code));
                    if let Some(svc) = svc_weak_adopt.get().and_then(|w| w.upgrade()) {
                        svc.refresh_discord_presence_inner(true);
                    }
                },
            )
            .await;

        if game_runner.is_process_running() {
            OperationCoordinator::set_game_running(true);
        }

        let http_client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(format!("Lampas-Launcher/{LAUNCHER_VERSION}"))
            .timeout(Duration::from_secs(30))
            .build()?;

        let svc = Arc::new(Self {
            user_data_dir,
            credential_store,
            session_manager,
            auth,
            cosmetics,
            server_status,
            update_checker,
            game_runner,
            discord_presence,
            logs,
            log_seq,
            dropped_logs,
            last_sync_progress: Arc::new(Mutex::new(SyncProgress {
                status: SyncStatus::Idle,
                message: "Ready to play".to_string(),
                current_file: None,
                files_completed: 0,
                total_files: 0,
                percent: 0.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            })),
            last_move_progress: Arc::new(Mutex::new(None)),
            game_started_at_ms,
            last_game_exit,
            game_exit_seq,
            last_server_status: Arc::new(Mutex::new(None)),
            last_in_game_presence: Arc::new(Mutex::new(None)),
            last_presence_refresh_at: Arc::new(Mutex::new(None)),
            cached_manifest: Arc::new(Mutex::new(None)),
            cached_mod_catalog: Arc::new(Mutex::new(None)),
            http_client,
            self_weak,
        });
        let _ = svc.self_weak.set(Arc::downgrade(&svc));
        svc.refresh_discord_presence_inner(true);
        Ok(svc)
    }

    // --- Auth ---

    pub fn current_user(&self) -> Option<RendererUserProfile> {
        self.session_manager
            .active_session()
            .and_then(|s| s.user.clone())
            .map(|u| RendererUserProfile::from(&u))
    }

    pub fn get_auth_storage_status(&self) -> AuthStorageStatusDto {
        let mut status = self.credential_store.get_storage_status();
        status.session_persisted = Some(self.session_manager.active_session().is_some());
        status
    }

    pub async fn login(&self) -> Result<Option<RendererUserProfile>> {
        let portal = self.session_manager.active_portal_url();
        let res = self.auth.login(&portal).await?;
        self.session_manager.save_login_result(
            &portal,
            &res.user,
            &res.token,
            res.refresh_token.as_deref(),
        )?;
        Ok(Some(RendererUserProfile::from(&res.user)))
    }

    pub async fn logout(&self) -> Result<()> {
        let _ = self.session_manager.logout()?;
        self.cosmetics.clear();
        self.discord_presence.clear();
        Ok(())
    }

    pub async fn verify_or_refresh_session(&self) -> Result<Option<UserProfile>> {
        let Some(sess) = self.session_manager.active_session() else {
            return Ok(None);
        };
        match self
            .auth
            .verify_session(&sess.portal_url, &sess.token)
            .await
        {
            Ok(res) if res.valid => {
                if let Some(user) = res.user {
                    self.session_manager
                        .update_from_verify(&sess.portal_url, user.clone());
                    let merged = self
                        .session_manager
                        .active_session()
                        .and_then(|s| s.user.clone())
                        .unwrap_or(user);
                    Ok(Some(merged))
                } else {
                    Ok(None)
                }
            }
            Ok(res) if res.cleared => {
                if sess.refresh_token.is_some() {
                    let r = self.session_manager.coalesced_refresh(&self.auth).await?;
                    if r.valid {
                        return Ok(r.user);
                    }
                    if r.cleared {
                        let _ = self.session_manager.logout();
                    }
                    Ok(None)
                } else {
                    let _ = self.session_manager.logout();
                    Ok(None)
                }
            }
            Ok(_) => Ok(None),
            Err(e) => Err(e),
        }
    }

    // --- Cosmetics ---

    pub async fn get_avatar(&self) -> Option<CosmeticImageResult> {
        let user = self
            .session_manager
            .active_session()
            .and_then(|s| s.user.clone());
        self.cosmetics.get_avatar(user.as_ref()).await
    }

    pub async fn get_avatar_bytes(&self) -> Option<(String, Vec<u8>)> {
        let res = self.get_avatar().await?;
        CosmeticImageBroker::decode_data_url(&res.data_url)
    }

    pub async fn get_mod_icon(&self, id: &str) -> Option<CosmeticImageResult> {
        let catalog = self.get_mod_catalog();
        let resolver = create_mod_icon_resolver(catalog);
        self.cosmetics.get_mod_icon(id, &resolver).await
    }

    pub async fn get_mod_icon_bytes(&self, id: &str) -> Option<(String, Vec<u8>)> {
        let res = self.get_mod_icon(id).await?;
        CosmeticImageBroker::decode_data_url(&res.data_url)
    }

    // --- Server Status & Updates ---

    pub async fn get_server_status(&self) -> ServerStatus {
        let Some(sess) = self.session_manager.active_session() else {
            self.refresh_discord_presence();
            return ServerStatus {
                server: ServerStateInfo {
                    state: MinecraftServerState::Unknown,
                    management_connected: false,
                },
                players: ServerPlayersInfo {
                    online: None,
                    list: Vec::new(),
                },
                presence: ServerPresenceInfo {
                    freshness: PresenceFreshness::Unavailable,
                    updated_at: None,
                },
            };
        };
        match self
            .server_status
            .get_status(&sess.portal_url, &sess.token)
            .await
        {
            Ok(s) => {
                if s.presence.freshness != PresenceFreshness::Unavailable {
                    *self.last_server_status.lock().unwrap() = Some(s.clone());
                }
                self.refresh_discord_presence();
                s
            }
            Err(_) => {
                self.refresh_discord_presence();
                ServerStatus {
                    server: ServerStateInfo {
                        state: MinecraftServerState::Unknown,
                        management_connected: false,
                    },
                    players: ServerPlayersInfo {
                        online: None,
                        list: Vec::new(),
                    },
                    presence: ServerPresenceInfo {
                        freshness: PresenceFreshness::Unavailable,
                        updated_at: None,
                    },
                }
            }
        }
    }

    pub async fn check_for_updates(&self) -> Option<LauncherUpdateInfo> {
        self.update_checker.check().await.ok().flatten()
    }

    // --- Settings / Config ---

    pub fn get_settings(&self) -> RendererSettingsDto {
        let cfg = ConfigManager::get();
        ConfigManager::to_renderer_dto(&cfg)
    }

    pub fn update_settings(&self, patch: UpdateSettingsDto) -> Result<RendererSettingsDto> {
        OperationCoordinator::assert_can_update_settings(&patch)?;
        if let Some(ref args) = patch.java_args {
            let tokens = parse_java_args(args);
            let cls = classify_java_args(&tokens);
            if cls.is_privileged {
                bail!(
                    "Disallowed JVM arguments: {}",
                    cls.privileged_reasons.join("; ")
                );
            }
        }
        let prev = ConfigManager::get();
        let updated = ConfigManager::set(patch.clone())?;
        if let Some(ext) = patch.external_images {
            self.cosmetics.set_external_images(ext);
        }
        if let Some(dp) = patch.discord_presence {
            self.discord_presence.set_enabled(dp);
            self.refresh_discord_presence_inner(true);
        }
        if prev.portal_url != updated.portal_url {
            let _ = self
                .session_manager
                .set_active_portal_url(&updated.portal_url)?;
            self.cosmetics.clear();
        }
        Ok(ConfigManager::to_renderer_dto(&updated))
    }

    // --- Directory Management ---

    pub fn get_directory_status(&self) -> DirectoryStatus {
        let cfg = ConfigManager::get();
        let game_dir = PathBuf::from(&cfg.game_dir);
        let default_dir = default_game_dir();
        DirectoryStatus {
            game_dir: cfg.game_dir.clone(),
            is_configured: cfg.game_dir_configured.unwrap_or(false),
            default_game_dir: default_dir.to_string_lossy().to_string(),
            default_is_app_storage: platform_win::get_store_package_cache_dir().is_some(),
            exists: game_dir.exists(),
            has_installation: game_dir.join(".lampas").join("installation.json").exists(),
        }
    }

    pub fn validate_directory(&self, target: &str) -> DirectoryValidationResult {
        let cfg = ConfigManager::get();
        validate_directory_for_config(
            &cfg,
            target,
            platform_win::get_store_package_cache_dir().is_some(),
        )
    }

    pub fn configure_initial_directory(&self, target: &str) -> Result<RendererSettingsDto> {
        let mut cfg = ConfigManager::get();
        apply_initial_directory_config(
            &mut cfg,
            target,
            platform_win::get_store_package_cache_dir().is_some(),
        )?;
        ConfigManager::save(&cfg)?;
        Ok(ConfigManager::to_renderer_dto(&cfg))
    }

    pub async fn move_directory(&self, target: &str) -> Result<DirectoryMoveResult> {
        let _scope = OperationCoordinator::acquire(
            LauncherOperationType::Move,
            Some("Moving game directory".to_string()),
        )?;
        let cfg = ConfigManager::get();
        let cfg_for_hook = cfg.clone();
        let target_for_hook = target.to_string();
        let move_arc = Arc::clone(&self.last_move_progress);
        let cb = move |p: DirectoryMoveProgress| {
            if let Ok(mut g) = move_arc.lock() {
                *g = Some(p);
            }
        };
        let move_res = GameDirectoryManager::move_game_directory_with_hook(
            &self.user_data_dir,
            Path::new(&cfg.game_dir),
            Path::new(target),
            false,
            Some(&cb),
            move || {
                let mut next = cfg_for_hook;
                next.game_dir = target_for_hook;
                next.game_dir_configured = Some(true);
                Ok(ConfigManager::save(&next)?)
            },
        )
        .await;
        if let Ok(mut g) = self.last_move_progress.lock() {
            *g = None;
        }
        let res = move_res?;
        Ok(res)
    }

    fn is_default_game_dir(configured_game_dir: &str) -> bool {
        let cur_norm = configured_game_dir.replace('\\', "/");
        let cur_trim = cur_norm.trim_end_matches('/');
        let def_str = default_game_dir().to_string_lossy().replace('\\', "/");
        let def_trim = def_str.trim_end_matches('/');
        if cfg!(windows) {
            cur_trim.eq_ignore_ascii_case(def_trim)
        } else {
            cur_trim == def_trim
        }
    }

    pub fn scan_game_dir_storage(&self) -> Result<GameDirStorageReport> {
        let cfg = ConfigManager::get();
        scan_game_dir_storage(Path::new(&cfg.game_dir))
    }

    pub fn open_game_subfolder(&self, folder_name: &str) -> Result<()> {
        let cfg = ConfigManager::get();
        let target = resolve_safe_game_subfolder(Path::new(&cfg.game_dir), folder_name)?;
        let ext = to_external_path(&target);
        #[cfg(windows)]
        {
            platform_win::shell_open_windows(&ext.to_string_lossy())?;
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open").arg(&ext).spawn();
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            let _ = std::process::Command::new("xdg-open").arg(&ext).spawn();
        }
        Ok(())
    }

    pub fn plan_remove_game_files(&self) -> Result<GameFilesRemovalPlanDto> {
        let cfg = ConfigManager::get();
        let pre = cfg.game_dir_preexisting_entries.clone().unwrap_or_default();
        let game_dir = Path::new(&cfg.game_dir);
        let is_default_folder = Self::is_default_game_dir(&cfg.game_dir);
        let plan = plan_game_files_removal_for_folder(game_dir, is_default_folder, &pre)?;

        let mut total_bytes = 0u64;
        let mut entries: Vec<String> = Vec::with_capacity(plan.entries_to_remove.len());
        for p in &plan.entries_to_remove {
            total_bytes = total_bytes.saturating_add(measure_entry_bytes(p));
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                entries.push(name.to_string());
            }
        }
        entries.sort();

        Ok(GameFilesRemovalPlanDto {
            game_dir: cfg.game_dir,
            total_bytes,
            is_default_folder,
            entries,
            leftover_entries: plan.leftover_entry_names,
        })
    }

    pub async fn remove_game_files(
        &self,
        reset_settings: bool,
    ) -> Result<GameFilesRemovalResultDto> {
        let _scope = OperationCoordinator::acquire(
            LauncherOperationType::Remove,
            Some("Removing game files".to_string()),
        )?;
        let cfg = ConfigManager::get();
        let pre = cfg.game_dir_preexisting_entries.clone().unwrap_or_default();
        let game_dir = PathBuf::from(&cfg.game_dir);
        let is_default_folder = Self::is_default_game_dir(&cfg.game_dir);
        let mut res = remove_game_files_for_folder(&game_dir, is_default_folder, &pre)?;

        if reset_settings && res.failed_entries.is_empty() {
            if let Err(err) = self.logout().await {
                res.sign_out_warning = Some(err.to_string());
            }
            let defaults = default_config();
            ConfigManager::save(&defaults)?;
            self.discord_presence.set_enabled(false);
            self.cosmetics.set_external_images(true);
            res.settings_reset = true;
            return Ok(res);
        }

        let mut next = cfg.clone();
        let mut changed = false;
        let failed_lower: HashSet<String> = res
            .failed_entries
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        if !failed_lower.contains("mods") && !game_dir.join("mods").exists() {
            next.custom_client_mods = Some(Vec::new());
            changed = true;
        }
        if !failed_lower.contains("shaderpacks") && !game_dir.join("shaderpacks").exists() {
            next.custom_shader_packs = Some(Vec::new());
            changed = true;
        }
        if !failed_lower.contains("resourcepacks") && !game_dir.join("resourcepacks").exists() {
            next.custom_resource_packs = Some(Vec::new());
            changed = true;
        }
        if next.no_sync.unwrap_or(false) {
            next.no_sync = Some(false);
            res.no_sync_turned_off = Some(true);
            changed = true;
        }
        if changed {
            ConfigManager::save(&next)?;
        }
        Ok(res)
    }

    // --- Sync, Mods, Shaders, Resource Packs ---

    pub fn get_installed_runtime(&self) -> Option<InstalledRuntimeInfo> {
        let cfg = ConfigManager::get();
        get_installed_runtime(Path::new(&cfg.game_dir))
    }

    pub fn get_mod_catalog(&self) -> Vec<ModCatalogEntry> {
        let cfg = ConfigManager::get();
        let guard = self.cached_manifest.lock().unwrap();
        build_catalog_for_config(&cfg, guard.as_ref())
    }

    async fn portal_get_bytes(
        &self,
        portal: &str,
        url: &str,
        token: Option<&str>,
    ) -> Result<Vec<u8>> {
        let attach_auth = token.filter(|_| is_same_origin(portal, url));
        const MAX_RETRIES: usize = 2;
        let mut last_err: Option<anyhow::Error> = None;

        for attempt in 0..=MAX_RETRIES {
            let mut req = self.http_client.get(url);
            if let Some(tok) = attach_auth {
                req = req.header("Authorization", format!("Bearer {tok}"));
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_redirection() {
                        bail!("Portal redirect rejected ({status}) for {url}");
                    }
                    if status.as_u16() == 410 {
                        bail!("Release was revoked (HTTP 410) at {portal}");
                    }
                    if status.is_server_error() {
                        let err = resp.error_for_status().unwrap_err();
                        last_err = Some(err.into());
                    } else {
                        let resp = resp.error_for_status()?;
                        match resp.bytes().await {
                            Ok(bytes) => return Ok(bytes.to_vec()),
                            Err(e) => {
                                last_err = Some(e.into());
                            }
                        }
                    }
                }
                Err(e) => {
                    last_err = Some(e.into());
                }
            }
            if attempt < MAX_RETRIES {
                tokio::time::sleep(Duration::from_millis(250 * (attempt as u64 + 1))).await;
            }
        }

        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("Portal request failed for {url}")))
    }

    async fn fetch_channel_release_and_manifest(
        &self,
        portal: &str,
        channel: &str,
    ) -> Result<(ReleaseDescriptor, ClientManifest)> {
        let canonical_portal = normalize_portal_url(portal)?;
        let token = self.session_manager.active_session().and_then(|s| {
            if s.portal_url == canonical_portal {
                Some(s.token.clone())
            } else {
                None
            }
        });

        let channel_url = format!("{canonical_portal}/api/v1/channels/{channel}");
        let ch_bytes = self
            .portal_get_bytes(&canonical_portal, &channel_url, token.as_deref())
            .await?;
        let ch: ChannelPointerResponse = serde_json::from_slice(&ch_bytes)?;
        if ch.version.is_empty()
            || ch.version.contains("..")
            || !ch
                .version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
        {
            bail!("Channel returned an invalid release version");
        }
        let expected_rel_path = format!("/api/v1/releases/{}", ch.version);
        if ch.release.trim_end_matches('/') != expected_rel_path {
            bail!(
                "Channel release path '{}' does not match '{}'",
                ch.release,
                expected_rel_path
            );
        }

        let release_url = format!("{canonical_portal}/{}", ch.release.trim_start_matches('/'));
        let rel_bytes = self
            .portal_get_bytes(&canonical_portal, &release_url, token.as_deref())
            .await?;
        let rel_json: serde_json::Value = serde_json::from_slice(&rel_bytes)?;
        if rel_json
            .get("status")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("REVOKED"))
        {
            bail!("Release {} has been revoked", ch.version);
        }
        let release: ReleaseDescriptor = serde_json::from_value(rel_json)?;
        if release.version != ch.version {
            bail!(
                "Release version '{}' does not match channel version '{}'",
                release.version,
                ch.version
            );
        }
        if let (Some(min_ver), Some(cur_ver)) = (
            parse_semver(&release.minimum_launcher_version),
            parse_semver(LAUNCHER_VERSION),
        ) && is_newer(min_ver, cur_ver)
        {
            bail!(
                "Launcher update required: release {} requires minimum launcher version {} (current {})",
                release.version,
                release.minimum_launcher_version,
                LAUNCHER_VERSION
            );
        }

        let manifest_url = if release.client_manifest.starts_with("http") {
            release.client_manifest.clone()
        } else {
            format!(
                "{canonical_portal}/{}",
                release.client_manifest.trim_start_matches('/')
            )
        };
        let man_bytes = self
            .portal_get_bytes(&canonical_portal, &manifest_url, token.as_deref())
            .await?;
        let manifest: ClientManifest = serde_json::from_slice(&man_bytes)?;
        *self.cached_manifest.lock().unwrap() = Some(manifest.clone());

        Ok((release, manifest))
    }

    pub async fn fetch_mod_catalog(&self) -> Vec<ModCatalogEntry> {
        let cfg = ConfigManager::get();
        let canonical_portal =
            normalize_portal_url(&cfg.portal_url).unwrap_or_else(|_| cfg.portal_url.clone());
        let channel = cfg.selected_channel.as_str();
        let has_token = self
            .session_manager
            .active_session()
            .is_some_and(|s| s.portal_url == canonical_portal);
        let cache_key = format!("{canonical_portal}|{channel}|{has_token}");

        if let Ok(guard) = self.cached_mod_catalog.lock()
            && let Some(ref cached) = *guard
            && cached.key == cache_key
            && cached.fetched_at.elapsed() < MOD_CATALOG_TTL
        {
            return cached.entries.clone();
        }

        let _ = self
            .fetch_channel_release_and_manifest(&canonical_portal, channel)
            .await;

        let mut entries = self.get_mod_catalog();
        for sp in ShaderPackManager::list(&cfg) {
            entries.push(ModCatalogEntry {
                id: format!("shader:{}", sp.filename),
                name: Some(sp.filename.clone()),
                filename: Some(sp.filename),
                description: None,
                side: crate::types::ModSide::Client,
                categories: None,
                source: crate::types::ModSource::Custom,
                kind: Some(crate::types::ModKind::Shaderpack),
                enabled: true,
                can_disable: false,
                size: Some(sp.size),
                icon_url: None,
                source_url: None,
            });
        }

        if let Ok(mut guard) = self.cached_mod_catalog.lock() {
            *guard = Some(CachedModCatalog {
                key: cache_key,
                fetched_at: Instant::now(),
                entries: entries.clone(),
            });
        }
        entries
    }

    fn invalidate_mod_catalog_cache(&self) {
        if let Ok(mut guard) = self.cached_mod_catalog.lock() {
            *guard = None;
        }
    }

    pub async fn sync_pack(&self, full_repair: bool) -> Result<SyncResult> {
        let op_type = if full_repair {
            LauncherOperationType::Repair
        } else {
            LauncherOperationType::Sync
        };
        let _scope = OperationCoordinator::acquire(op_type, Some("Syncing pack".to_string()))?;
        if let Ok(mut g) = self.last_sync_progress.lock() {
            *g = SyncProgress {
                status: if full_repair {
                    SyncStatus::Repairing
                } else {
                    SyncStatus::Checking
                },
                message: if full_repair {
                    "Checking every game file…".to_string()
                } else {
                    "Checking for pack updates…".to_string()
                },
                current_file: None,
                files_completed: 0,
                total_files: 0,
                percent: 0.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            };
        }
        let res = self.sync_pack_inner(full_repair, false).await;
        match res {
            Ok(sync_res) => {
                if full_repair {
                    let cfg = ConfigManager::get();
                    if let Err(err) = SyncSafety::clear_block(Path::new(&cfg.game_dir)) {
                        if let Ok(mut g) = self.last_sync_progress.lock() {
                            g.status = SyncStatus::Error;
                        }
                        return Err(err);
                    }
                }
                Ok(sync_res)
            }
            Err(err) => {
                if let Ok(mut g) = self.last_sync_progress.lock() {
                    g.status = SyncStatus::Error;
                }
                Err(err)
            }
        }
    }

    /// Callers must hold an `OperationCoordinator` scope for the duration of the sync.
    async fn sync_pack_inner(
        &self,
        full_repair: bool,
        transition_to_bootstrap: bool,
    ) -> Result<SyncResult> {
        let cfg = ConfigManager::get();
        let portal = normalize_portal_url(&cfg.portal_url)?;
        let channel = cfg.selected_channel.as_str();
        let (release, manifest) = self
            .fetch_channel_release_and_manifest(&portal, channel)
            .await?;

        let disabled: HashSet<String> = cfg
            .disabled_client_mods
            .clone()
            .unwrap_or_default()
            .into_iter()
            .collect();
        let custom: HashSet<String> = cfg
            .custom_client_mods
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|c| c.filename)
            .collect();
        let custom_shader_packs: Vec<String> = cfg
            .custom_shader_packs
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.filename)
            .collect();
        let custom_resource_packs: Vec<String> = cfg
            .custom_resource_packs
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.filename)
            .collect();

        let progress_arc = Arc::clone(&self.last_sync_progress);
        let cb: Arc<dyn Fn(SyncProgress) + Send + Sync> = Arc::new(move |p: SyncProgress| {
            let next = if transition_to_bootstrap && p.status == SyncStatus::Complete {
                SyncProgress {
                    status: SyncStatus::Staging,
                    message: "Preparing Minecraft 26.2 runtime…".to_string(),
                    current_file: None,
                    files_completed: 0,
                    total_files: 0,
                    percent: 2.0,
                    bytes_downloaded: 0,
                    total_bytes: 0,
                }
            } else {
                p
            };
            if let Ok(mut g) = progress_arc.lock() {
                *g = next;
            }
        });

        let res = LauncherSync::sync_pack(
            &self.http_client,
            SyncOptions {
                game_dir: Path::new(&cfg.game_dir),
                release: &release,
                manifest: &manifest,
                base_url: &portal,
                full_repair,
                disabled_mod_ids: &disabled,
                custom_mod_filenames: &custom,
                custom_shader_packs,
                custom_resource_packs,
                defer_clear_integrity_hold: full_repair,
                progress_cb: Some(cb),
            },
        )
        .await;
        self.invalidate_mod_catalog_cache();
        res
    }

    pub fn toggle_mod(&self, id_or_filename: &str, enabled: bool) -> Result<Vec<ModCatalogEntry>> {
        let _scope = OperationCoordinator::acquire(
            LauncherOperationType::ModMutation,
            Some("Toggling mod".to_string()),
        )?;
        let mut cfg = ConfigManager::get();
        let manifest = self.cached_manifest.lock().unwrap().clone();
        apply_mod_toggle(&mut cfg, manifest.as_ref(), id_or_filename, enabled)?;
        ConfigManager::save(&cfg)?;
        self.invalidate_mod_catalog_cache();
        Ok(build_catalog_for_config(&cfg, manifest.as_ref()))
    }

    pub fn add_custom_mods(&self, paths: &[PathBuf]) -> Result<Vec<ModCatalogEntry>> {
        let _scope = OperationCoordinator::acquire(
            LauncherOperationType::ModMutation,
            Some("Adding custom mods".to_string()),
        )?;
        let mut cfg = ConfigManager::get();
        ClientModManager::add(&mut cfg, paths)?;
        ConfigManager::save(&cfg)?;
        self.invalidate_mod_catalog_cache();
        Ok(self.get_mod_catalog())
    }

    pub fn remove_custom_mod(&self, filename: &str) -> Result<Vec<ModCatalogEntry>> {
        let _scope = OperationCoordinator::acquire(
            LauncherOperationType::ModMutation,
            Some("Removing custom mod".to_string()),
        )?;
        let mut cfg = ConfigManager::get();
        ClientModManager::remove(&mut cfg, filename)?;
        ConfigManager::save(&cfg)?;
        self.invalidate_mod_catalog_cache();
        Ok(self.get_mod_catalog())
    }

    pub fn list_custom_shaders(&self) -> Vec<CustomShaderPack> {
        let cfg = ConfigManager::get();
        ShaderPackManager::list(&cfg)
    }

    pub fn add_custom_shaders(&self, paths: &[PathBuf]) -> Result<Vec<CustomShaderPack>> {
        let _scope = OperationCoordinator::acquire(
            LauncherOperationType::ModMutation,
            Some("Adding shader packs".to_string()),
        )?;
        let mut cfg = ConfigManager::get();
        let list = ShaderPackManager::add(&mut cfg, paths)?;
        ConfigManager::save(&cfg)?;
        self.invalidate_mod_catalog_cache();
        Ok(list)
    }

    pub fn remove_custom_shader(&self, filename: &str) -> Result<Vec<CustomShaderPack>> {
        let _scope = OperationCoordinator::acquire(
            LauncherOperationType::ModMutation,
            Some("Removing shader pack".to_string()),
        )?;
        let mut cfg = ConfigManager::get();
        let list = ShaderPackManager::remove(&mut cfg, filename)?;
        ConfigManager::save(&cfg)?;
        self.invalidate_mod_catalog_cache();
        Ok(list)
    }

    pub fn list_resource_packs(&self) -> ResourcePackListing {
        let cfg = ConfigManager::get();
        ResourcePackManager::list(&cfg, None)
    }

    pub fn toggle_resource_pack(
        &self,
        filename: &str,
        enabled: bool,
    ) -> Result<ResourcePackListing> {
        let _scope = OperationCoordinator::acquire(
            LauncherOperationType::ModMutation,
            Some("Toggling resource pack".to_string()),
        )?;
        let cfg = ConfigManager::get();
        let res = ResourcePackManager::set_enabled(&cfg, filename, enabled)?;
        ConfigManager::save(&cfg)?;
        Ok(res)
    }

    pub fn add_resource_packs(&self, paths: &[PathBuf]) -> Result<ResourcePackListing> {
        let _scope = OperationCoordinator::acquire(
            LauncherOperationType::ModMutation,
            Some("Adding resource packs".to_string()),
        )?;
        let mut cfg = ConfigManager::get();
        let res = ResourcePackManager::add(&mut cfg, paths)?;
        ConfigManager::save(&cfg)?;
        Ok(res)
    }

    pub fn remove_resource_pack(&self, filename: &str) -> Result<ResourcePackListing> {
        let _scope = OperationCoordinator::acquire(
            LauncherOperationType::ModMutation,
            Some("Removing resource pack".to_string()),
        )?;
        let mut cfg = ConfigManager::get();
        let res = ResourcePackManager::remove(&mut cfg, filename)?;
        ConfigManager::save(&cfg)?;
        Ok(res)
    }

    // --- Game Launch & Lifecycle ---

    pub async fn check_game_ready(&self) -> LaunchReadiness {
        let user = match self.verify_or_refresh_session().await {
            Ok(Some(u)) => u,
            Ok(None) => {
                return LaunchReadiness::blocked(
                    LaunchBlockReason::Login,
                    launch_sign_in_message(LaunchBlockReason::Login),
                );
            }
            Err(_) => {
                return LaunchReadiness::blocked(
                    LaunchBlockReason::Session,
                    launch_sign_in_message(LaunchBlockReason::Session),
                );
            }
        };
        let stored_mc_token = self
            .session_manager
            .active_session()
            .and_then(|s| s.minecraft_access_token.clone());
        if let Err(block_reason) =
            resolve_launch_identity(&user, stored_mc_token.as_deref(), current_unix_ms())
        {
            return LaunchReadiness::blocked(block_reason, launch_sign_in_message(block_reason));
        }
        LaunchReadiness::ready()
    }

    pub async fn launch_game(&self, force_repair: bool) -> Result<LaunchReadiness> {
        let _scope = OperationCoordinator::acquire(
            LauncherOperationType::Launch,
            Some("Launching Minecraft".to_string()),
        )?;
        let cfg = ConfigManager::get();
        let will_sync = !cfg.no_sync.unwrap_or(false) || force_repair;
        if let Ok(mut g) = self.last_sync_progress.lock() {
            *g = if force_repair {
                SyncProgress {
                    status: SyncStatus::Repairing,
                    message: "Checking every game file…".to_string(),
                    current_file: None,
                    files_completed: 0,
                    total_files: 0,
                    percent: 0.0,
                    bytes_downloaded: 0,
                    total_bytes: 0,
                }
            } else if will_sync {
                SyncProgress {
                    status: SyncStatus::Checking,
                    message: "Checking for pack updates…".to_string(),
                    current_file: None,
                    files_completed: 0,
                    total_files: 0,
                    percent: 0.0,
                    bytes_downloaded: 0,
                    total_bytes: 0,
                }
            } else {
                SyncProgress {
                    status: SyncStatus::Staging,
                    message: "Preparing Minecraft 26.2 runtime…".to_string(),
                    current_file: None,
                    files_completed: 0,
                    total_files: 0,
                    percent: 2.0,
                    bytes_downloaded: 0,
                    total_bytes: 0,
                }
            };
        }

        let res = self.launch_game_inner(force_repair, &cfg, will_sync).await;
        if res.is_err()
            && let Ok(mut g) = self.last_sync_progress.lock()
        {
            g.status = SyncStatus::Error;
        }
        res
    }

    async fn launch_game_inner(
        &self,
        force_repair: bool,
        cfg: &crate::types::LauncherConfig,
        will_sync: bool,
    ) -> Result<LaunchReadiness> {
        if !force_repair && SyncSafety::has_integrity_block(Path::new(&cfg.game_dir)) {
            bail!("Launch blocked by INTEGRITY hold; run Repair game files");
        }

        let readiness = self.check_game_ready().await;
        if !readiness.ready {
            if let Ok(mut g) = self.last_sync_progress.lock() {
                g.status = SyncStatus::Error;
            }
            return Ok(readiness);
        }
        if will_sync {
            self.sync_pack_inner(force_repair, true).await?;
        }
        let sess = self
            .session_manager
            .active_session()
            .ok_or_else(|| anyhow::anyhow!("No active session"))?;
        let user = sess
            .user
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Missing user profile"))?;

        let release_path = Path::new(&cfg.game_dir)
            .join(".lampas")
            .join("release.json");
        crate::mc_runtime::internal::check_physical_ancestry(
            Path::new(&cfg.game_dir),
            &release_path,
            true,
        )?;
        let release_meta = std::fs::symlink_metadata(&release_path)?;
        if crate::mc_runtime::internal::is_reparse_or_symlink(&release_meta)
            || !release_meta.is_file()
            || release_meta.len() > crate::mc_runtime::internal::JSON_LIMIT_BYTES as u64
        {
            bail!(
                "Your game files don't match the current pack. Use Repair game files in Settings."
            );
        }
        let release_raw = std::fs::read_to_string(&release_path)?;
        let release: crate::types::ReleaseDescriptor = serde_json::from_str(&release_raw)?;

        *self.game_started_at_ms.lock().unwrap() = None;
        let started_ref = Arc::clone(&self.game_started_at_ms);
        let watcher = Arc::new(GameStartWatcher::new(move || {
            *started_ref.lock().unwrap() = Some(current_unix_ms());
        }));
        let started_exit_ref = Arc::clone(&self.game_started_at_ms);
        let exit_ref = Arc::clone(&self.last_game_exit);
        let seq_ref = Arc::clone(&self.game_exit_seq);
        let game_dir_exit = PathBuf::from(&cfg.game_dir);
        let svc_weak_exit = Arc::clone(&self.self_weak);

        let progress_arc = Arc::clone(&self.last_sync_progress);
        let bootstrap_progress: Arc<dyn Fn(SyncProgress) + Send + Sync> = Arc::new(move |p| {
            if let Ok(mut g) = progress_arc.lock() {
                *g = p;
            }
        });

        let logs_ref = Arc::clone(&self.logs);
        let log_seq_ref = Arc::clone(&self.log_seq);
        let dropped_ref = Arc::clone(&self.dropped_logs);
        let req = GameLaunchRequest {
            user_data_dir: self.user_data_dir.clone(),
            game_dir: PathBuf::from(&cfg.game_dir),
            user,
            stored_mc_token: sess.minecraft_access_token.clone(),
            ram_gb: cfg.allocated_ram_gb,
            java_path: cfg.java_path.clone(),
            java_args: cfg.java_args.clone(),
            skip_auto_join: cfg.skip_auto_join.unwrap_or(false),
            separate_music_audio: cfg.separate_music_audio.unwrap_or(cfg!(windows)),
            release_override: Some(release),
            on_progress: Some(bootstrap_progress),
        };
        if let Err(err) = self
            .game_runner
            .launch_game(
                req,
                move |entry| {
                    watcher.on_entry(&entry);
                    push_log_entry(&logs_ref, &log_seq_ref, &dropped_ref, entry);
                },
                move |code| {
                    OperationCoordinator::set_game_running(false);
                    *started_exit_ref.lock().unwrap() = None;
                    cleanup_presence_file(&platform_win::resolve_store_game_dir(&game_dir_exit));
                    let seq = seq_ref.fetch_add(1, Ordering::SeqCst) + 1;
                    *exit_ref.lock().unwrap() = Some((seq, code));
                    if let Some(svc) = svc_weak_exit.get().and_then(|w| w.upgrade()) {
                        svc.refresh_discord_presence_inner(true);
                    }
                },
            )
            .await
        {
            OperationCoordinator::set_game_running(false);
            return Err(err.into());
        }
        if force_repair {
            SyncSafety::clear_block(Path::new(&cfg.game_dir))?;
        }
        OperationCoordinator::set_game_running(true);
        self.refresh_discord_presence_inner(true);
        if let Ok(mut g) = self.last_sync_progress.lock() {
            *g = SyncProgress {
                status: SyncStatus::Idle,
                message: "Minecraft is running".to_string(),
                current_file: None,
                files_completed: 0,
                total_files: 0,
                percent: 100.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            };
        }
        Ok(LaunchReadiness::ready())
    }

    pub fn log_seq(&self) -> u64 {
        self.log_seq.load(Ordering::Acquire)
    }

    pub fn snapshot_logs_since(&self, seen_seq: u64) -> (u64, Option<Vec<GameLogEntry>>) {
        let cur = self.log_seq.load(Ordering::Acquire);
        if cur == seen_seq {
            return (cur, None);
        }
        let guard = self.logs.lock().unwrap();
        let cur_locked = self.log_seq.load(Ordering::Acquire);
        let entries = guard.iter().cloned().collect();
        (cur_locked, Some(entries))
    }

    pub fn clear_logs(&self) {
        if let Ok(mut guard) = self.logs.lock() {
            guard.clear();
            self.log_seq.fetch_add(1, Ordering::Release);
        }
        if let Ok(mut dropped) = self.dropped_logs.lock() {
            *dropped = 0;
        }
    }

    pub fn is_operation_busy(&self) -> bool {
        OperationCoordinator::is_busy()
    }

    pub fn game_started_at_ms(&self) -> Option<u64> {
        *self.game_started_at_ms.lock().unwrap()
    }

    pub fn last_game_exit(&self) -> Option<(u64, Option<i32>)> {
        *self.last_game_exit.lock().unwrap()
    }

    pub async fn stop_game(&self) -> Result<()> {
        self.game_runner.kill_game(5000).await;
        OperationCoordinator::set_game_running(false);
        self.refresh_discord_presence_inner(true);
        Ok(())
    }

    pub fn shutdown(&self) {
        self.game_runner.release_for_shutdown();
        self.discord_presence.shutdown();
    }

    pub fn refresh_discord_presence(&self) {
        self.refresh_discord_presence_inner(false);
    }

    fn refresh_discord_presence_inner(&self, force: bool) {
        if !self.discord_presence.is_enabled() {
            return;
        }
        {
            let mut last_at = self.last_presence_refresh_at.lock().unwrap();
            if !force
                && last_at
                    .as_ref()
                    .is_some_and(|at| at.elapsed() < PRESENCE_REFRESH_THROTTLE)
            {
                return;
            }
            *last_at = Some(Instant::now());
        }
        let game_running = self.game_runner.is_process_running();
        let sync_status = self.last_sync_progress.lock().unwrap().status;
        let is_syncing = self.is_operation_busy()
            && matches!(
                sync_status,
                SyncStatus::Checking
                    | SyncStatus::Downloading
                    | SyncStatus::Verifying
                    | SyncStatus::Staging
                    | SyncStatus::Repairing
            );

        let session_info = if game_running {
            self.game_runner.active_session_info()
        } else {
            None
        };

        let in_game = if let Some(ref info) = session_info {
            let (should_read, cached_val) = {
                let cache = self.last_in_game_presence.lock().unwrap();
                match cache.as_ref() {
                    Some((at, v)) if at.elapsed() < Duration::from_millis(1500) => {
                        (false, v.clone())
                    }
                    _ => (true, None),
                }
            };
            if should_read {
                let val = read_valid_in_game_presence(
                    &info.game_dir,
                    &info.session_id,
                    current_unix_ms(),
                );
                let mut cache = self.last_in_game_presence.lock().unwrap();
                *cache = Some((Instant::now(), val.clone()));
                val
            } else {
                cached_val
            }
        } else {
            *self.last_in_game_presence.lock().unwrap() = None;
            None
        };

        let game_started_at_secs = if game_running {
            self.game_started_at_ms()
                .or_else(|| session_info.as_ref().and_then(|s| s.process_start_time_ms))
                .map(|ms| (ms / 1000) as i64)
        } else {
            None
        };

        let user_uuid = self
            .current_user()
            .and_then(|u| u.minecraft_uuid)
            .map(|u| u.replace('-', "").to_ascii_lowercase());

        let (server_online_count, player_on_lampas_server) = {
            let guard = self.last_server_status.lock().unwrap();
            if let Some(ref st) = *guard
                && st.server.state == MinecraftServerState::Online
                && st.presence.freshness != PresenceFreshness::Unavailable
            {
                let on_server = user_uuid.as_ref().is_some_and(|uuid| {
                    st.players
                        .list
                        .iter()
                        .any(|p| p.uuid.replace('-', "").eq_ignore_ascii_case(uuid))
                });
                (st.players.online, on_server)
            } else {
                (None, false)
            }
        };

        let ctx = PresenceContext {
            is_syncing,
            sync_status,
            installed_version: None,
            game_running,
            game_started_at_secs,
            active_session_id: session_info.map(|s| s.session_id),
            in_game,
            server_online_count,
            player_on_lampas_server,
        };
        self.discord_presence.update(build_activity(&ctx));
    }

    pub fn open_external_url(&self, url: &str) -> Result<()> {
        let safe = validate_web_url(url)?;
        #[cfg(windows)]
        {
            platform_win::shell_open_windows(&safe)?;
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open").arg(&safe).spawn();
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            let _ = std::process::Command::new("xdg-open").arg(&safe).spawn();
        }
        Ok(())
    }

    pub fn open_store_listing(&self) -> Result<()> {
        #[cfg(windows)]
        {
            platform_win::shell_open_windows(STORE_APP_URI)?;
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = STORE_APP_URI;
            bail!("Microsoft Store listing is only supported on Windows")
        }
    }

    pub fn open_known_location(&self, loc: KnownLocationId) -> Result<()> {
        let cfg = ConfigManager::get();
        let game_dir = PathBuf::from(&cfg.game_dir);
        let target = match loc {
            KnownLocationId::GameDir => {
                let _ = std::fs::create_dir_all(&game_dir);
                game_dir
            }
            KnownLocationId::ModsDir => {
                let d = game_dir.join("mods");
                let _ = std::fs::create_dir_all(&d);
                d
            }
            KnownLocationId::ResourcePacksDir => {
                let d = game_dir.join("resourcepacks");
                let _ = std::fs::create_dir_all(&d);
                d
            }
            KnownLocationId::LogsDir => {
                let d = self.user_data_dir.join("logs");
                let _ = std::fs::create_dir_all(&d);
                d
            }
            KnownLocationId::LauncherLog => self.user_data_dir.join("logs").join("launcher.log"),
            KnownLocationId::MinecraftLog => game_dir.join("logs").join("latest.log"),
        };
        let ext = to_external_path(&target);
        #[cfg(windows)]
        {
            platform_win::shell_open_windows(&ext.to_string_lossy())?;
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open").arg(&ext).spawn();
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            let _ = std::process::Command::new("xdg-open").arg(&ext).spawn();
        }
        Ok(())
    }

    // --- Diagnostics ---

    pub async fn export_diagnostic_bundle(
        &self,
        dest_path: PathBuf,
    ) -> Result<DiagnosticExportResult> {
        let cfg = ConfigManager::get();
        let bundle =
            crate::diagnostics::assemble_diagnostic_bundle(&self.user_data_dir, &cfg).await?;
        tokio::task::spawn_blocking(move || {
            crate::diagnostics::write_diagnostic_zip(&dest_path, &bundle)
        })
        .await
        .map_err(|e| anyhow::anyhow!("Diagnostic export worker failed: {e}"))?
    }

    pub async fn upload_diagnostic_bundle(&self) -> Result<DiagnosticUploadResult> {
        let cfg = ConfigManager::get();
        let canonical_portal = normalize_portal_url(&cfg.portal_url)?;
        let sess = self
            .session_manager
            .active_session()
            .filter(|s| is_same_origin(&canonical_portal, &s.portal_url))
            .ok_or_else(|| {
                anyhow::anyhow!("Sign in to Lampas Portal before sending diagnostics to staff.")
            })?;
        let bundle =
            crate::diagnostics::assemble_diagnostic_bundle(&self.user_data_dir, &cfg).await?;
        crate::diagnostics::upload_diagnostic_zip(&canonical_portal, &sess.token, &bundle).await
    }
}

fn build_catalog_for_config(
    cfg: &crate::types::LauncherConfig,
    manifest: Option<&ClientManifest>,
) -> Vec<ModCatalogEntry> {
    let disabled: HashSet<String> = cfg
        .disabled_client_mods
        .clone()
        .unwrap_or_default()
        .into_iter()
        .collect();
    let custom = cfg.custom_client_mods.clone().unwrap_or_default();
    if let Some(m) = manifest {
        build_mod_catalog(m, &disabled, &custom)
            .into_iter()
            .map(|i| i.entry)
            .collect()
    } else {
        custom
            .into_iter()
            .map(|cm| ModCatalogEntry {
                id: format!("custom:{}", cm.filename),
                name: Some(cm.filename.clone()),
                filename: Some(cm.filename),
                description: None,
                side: crate::types::ModSide::Client,
                categories: None,
                source: crate::types::ModSource::Custom,
                kind: Some(crate::types::ModKind::Mod),
                enabled: cm.enabled,
                can_disable: true,
                size: Some(cm.size),
                icon_url: None,
                source_url: None,
            })
            .collect()
    }
}

fn apply_mod_toggle(
    cfg: &mut crate::types::LauncherConfig,
    manifest: Option<&ClientManifest>,
    id_or_filename: &str,
    enabled: bool,
) -> Result<()> {
    if let Some(fname) = id_or_filename.strip_prefix("custom:") {
        ClientModManager::set_enabled(cfg, fname, enabled)?;
        return Ok(());
    }

    let catalog = build_catalog_for_config(cfg, manifest);
    match catalog.into_iter().find(|m| m.id == id_or_filename) {
        Some(m) if m.source == crate::types::ModSource::Custom => {
            let fname = m
                .filename
                .ok_or_else(|| anyhow::anyhow!("Custom mod '{}' is missing a filename.", m.id))?;
            ClientModManager::set_enabled(cfg, &fname, enabled)?;
        }
        Some(m) => {
            if !enabled && !m.can_disable {
                bail!("This mod is required and can't be turned off.");
            }
            ClientModManager::set_official_enabled(cfg, &m.id, enabled);
        }
        None => {
            if !enabled {
                bail!("Couldn't check the pack's mod list. Press Check files, then try again.");
            }
            ClientModManager::set_official_enabled(cfg, id_or_filename, enabled);
        }
    }
    Ok(())
}

fn validate_directory_for_config(
    cfg: &LauncherConfig,
    target: &str,
    is_store_build: bool,
) -> DirectoryValidationResult {
    let trimmed = target.trim();
    let current_source = cfg
        .game_dir_configured
        .unwrap_or(false)
        .then_some(Path::new(cfg.game_dir.as_str()));
    GameDirectoryManager::validate_target(Path::new(trimmed), current_source, is_store_build)
}

fn apply_initial_directory_config(
    cfg: &mut LauncherConfig,
    target: &str,
    is_store_build: bool,
) -> Result<()> {
    if cfg.game_dir_configured.unwrap_or(false) {
        bail!("Game directory is already configured; use Move Installation.");
    }
    let trimmed = target.trim();
    let val = GameDirectoryManager::validate_target(Path::new(trimmed), None, is_store_build);
    if !val.valid {
        bail!(
            "{}",
            val.reason
                .unwrap_or_else(|| "Invalid game directory".to_string())
        );
    }
    let target_path = Path::new(trimmed);
    let mut preexisting = Vec::new();
    if target_path.exists() {
        for entry in std::fs::read_dir(target_path)? {
            let entry = entry?;
            preexisting.push(entry.file_name().to_string_lossy().to_string());
        }
        preexisting.sort();
    } else {
        std::fs::create_dir_all(target_path)?;
    }
    cfg.game_dir = trimmed.to_string();
    cfg.game_dir_configured = Some(true);
    cfg.game_dir_preexisting_entries = if preexisting.is_empty() {
        None
    } else {
        Some(preexisting)
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::GameLogLevel;

    #[test]
    fn game_start_watcher_sets_and_clears_started_timestamp() {
        let started_at: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
        let started_ref = Arc::clone(&started_at);
        let watcher = GameStartWatcher::new(move || {
            *started_ref.lock().unwrap() = Some(current_unix_ms());
        });

        watcher.on_entry(&GameLogEntry {
            timestamp: "12:00:00".to_string(),
            level: GameLogLevel::Info,
            message: "[12:00:00] [Render thread/INFO]: Sound engine started".to_string(),
        });
        assert!(started_at.lock().unwrap().is_some());

        *started_at.lock().unwrap() = None;
        assert!(started_at.lock().unwrap().is_none());
    }

    #[test]
    fn launch_scope_rejects_concurrent_launch_and_sync() {
        OperationCoordinator::reset_for_testing();
        let scope = OperationCoordinator::acquire(
            LauncherOperationType::Launch,
            Some("Launching Minecraft".to_string()),
        )
        .unwrap();

        assert!(matches!(
            OperationCoordinator::acquire(LauncherOperationType::Launch, None),
            Err(crate::policy_config::OperationError::Busy { .. })
        ));
        assert!(matches!(
            OperationCoordinator::acquire(LauncherOperationType::Sync, None),
            Err(crate::policy_config::OperationError::Busy { .. })
        ));
        assert!(matches!(
            OperationCoordinator::acquire(LauncherOperationType::Repair, None),
            Err(crate::policy_config::OperationError::Busy { .. })
        ));

        drop(scope);
        assert!(!OperationCoordinator::is_busy());
        OperationCoordinator::reset_for_testing();
    }

    #[test]
    fn same_origin_checks_scheme_host_and_port() {
        assert!(is_same_origin(
            "https://portal.lampas.town",
            "https://portal.lampas.town/api/v1/channels/prod"
        ));
        assert!(is_same_origin(
            "https://portal.lampas.town:443",
            "https://portal.lampas.town/api/v1/releases/1.0.0"
        ));
        assert!(!is_same_origin(
            "https://portal.lampas.town",
            "https://cdn.lampas.town/manifest.json"
        ));
        assert!(!is_same_origin(
            "https://portal.lampas.town",
            "http://portal.lampas.town/manifest.json"
        ));
        assert!(!is_same_origin(
            "http://127.0.0.1:8080",
            "http://127.0.0.1:8081/manifest.json"
        ));
    }

    #[test]
    fn log_ring_buffer_caps_and_tracks_seq() {
        let logs = Mutex::new(VecDeque::new());
        let seq = AtomicU64::new(0);
        let dropped = Mutex::new(0u64);

        for i in 0..1005usize {
            push_log_entry(
                &logs,
                &seq,
                &dropped,
                GameLogEntry {
                    timestamp: "12:00:00".to_string(),
                    level: GameLogLevel::Info,
                    message: format!("line-{i}"),
                },
            );
        }

        let guard = logs.lock().unwrap();
        assert_eq!(guard.len(), LOG_RING_CAPACITY);
        assert_eq!(guard.front().unwrap().message, "line-5");
        assert_eq!(guard.back().unwrap().message, "line-1004");
        assert_eq!(seq.load(Ordering::Acquire), 1005);
        assert_eq!(*dropped.lock().unwrap(), 5);
    }

    #[test]
    fn apply_mod_toggle_handles_official_optional_required_and_custom_mods() {
        use crate::sync_storage::ManifestModEntry;
        use crate::types::{CustomClientMod, ModSide};

        let dir = tempfile::tempdir().unwrap();
        let mods_dir = dir.path().join("mods");
        std::fs::create_dir_all(&mods_dir).unwrap();
        let custom_jar = mods_dir.join("my-custom.jar");
        let custom_disabled = mods_dir.join("my-custom.jar.disabled");
        std::fs::write(&custom_jar, b"fake-jar").unwrap();

        let mut cfg = default_config();
        cfg.game_dir = dir.path().to_string_lossy().to_string();
        cfg.custom_client_mods = Some(vec![CustomClientMod {
            filename: "my-custom.jar".to_string(),
            enabled: true,
            added_at: "2026-12-18T00:00:00Z".to_string(),
            size: 8,
        }]);

        let manifest = ClientManifest {
            schema_version: Some(2),
            protocol: Some(3),
            pack: "Lampas 2".to_string(),
            version: "2.7.24".to_string(),
            minecraft: Some("26.2".to_string()),
            loader: None,
            files: Vec::new(),
            mods: vec![
                ManifestModEntry {
                    id: "emf".to_string(),
                    name: Some("EMF".to_string()),
                    filename: Some("entity-model-features-2.4.jar".to_string()),
                    description: None,
                    side: Some(ModSide::Client),
                    categories: None,
                    kind: None,
                    optional: None,
                    size: Some(1024),
                    icon_url: None,
                    source_url: None,
                },
                ManifestModEntry {
                    id: "iris".to_string(),
                    name: Some("Iris".to_string()),
                    filename: Some("iris-1.8.jar".to_string()),
                    description: None,
                    side: Some(ModSide::Client),
                    categories: None,
                    kind: None,
                    optional: Some(true),
                    size: Some(2048),
                    icon_url: None,
                    source_url: None,
                },
                ManifestModEntry {
                    id: "yggdrasil-client".to_string(),
                    name: Some("Yggdrasil Client".to_string()),
                    filename: Some("yggdrasil-client.jar".to_string()),
                    description: None,
                    side: Some(ModSide::Client),
                    categories: None,
                    kind: None,
                    optional: Some(false),
                    size: Some(4096),
                    icon_url: None,
                    source_url: None,
                },
                ManifestModEntry {
                    id: "alina".to_string(),
                    name: Some("Alina".to_string()),
                    filename: Some("alina.jar".to_string()),
                    description: None,
                    side: Some(ModSide::Both),
                    categories: None,
                    kind: None,
                    optional: None,
                    size: Some(4096),
                    icon_url: None,
                    source_url: None,
                },
            ],
            config_patches: Vec::new(),
        };

        // Disable and re-enable official optional mod (omitted optional + side=client)
        apply_mod_toggle(&mut cfg, Some(&manifest), "emf", false).unwrap();
        assert_eq!(
            cfg.disabled_client_mods.as_deref(),
            Some(&["emf".to_string()][..])
        );
        let cat = build_catalog_for_config(&cfg, Some(&manifest));
        assert!(!cat.iter().find(|m| m.id == "emf").unwrap().enabled);

        apply_mod_toggle(&mut cfg, Some(&manifest), "emf", true).unwrap();
        assert_eq!(cfg.disabled_client_mods.as_deref(), Some(&[][..]));

        // Explicit optional: true on client mod
        apply_mod_toggle(&mut cfg, Some(&manifest), "iris", false).unwrap();
        assert_eq!(
            cfg.disabled_client_mods.as_deref(),
            Some(&["iris".to_string()][..])
        );

        // Required official mods (side=both and side=client with optional=false) are rejected
        let err_both = apply_mod_toggle(&mut cfg, Some(&manifest), "alina", false).unwrap_err();
        assert!(err_both.to_string().contains("required"));
        let err_req_client =
            apply_mod_toggle(&mut cfg, Some(&manifest), "yggdrasil-client", false).unwrap_err();
        assert!(err_req_client.to_string().contains("required"));
        assert_eq!(
            cfg.disabled_client_mods.as_deref(),
            Some(&["iris".to_string()][..])
        );

        // Unknown official mod or uncached manifest cannot be disabled
        let err_unknown =
            apply_mod_toggle(&mut cfg, Some(&manifest), "does-not-exist", false).unwrap_err();
        assert!(err_unknown.to_string().contains("mod list"));
        let err_no_manifest = apply_mod_toggle(&mut cfg, None, "emf", false).unwrap_err();
        assert!(err_no_manifest.to_string().contains("mod list"));

        // Re-enabling a stale ID removes it cleanly
        cfg.disabled_client_mods = Some(vec!["stale-mod".to_string()]);
        apply_mod_toggle(&mut cfg, Some(&manifest), "stale-mod", true).unwrap();
        assert_eq!(cfg.disabled_client_mods.as_deref(), Some(&[][..]));

        // Custom mod toggles rename on disk and never touch disabled_client_mods
        apply_mod_toggle(&mut cfg, Some(&manifest), "custom:my-custom.jar", false).unwrap();
        assert!(!custom_jar.exists());
        assert!(custom_disabled.exists());
        assert!(!cfg.custom_client_mods.as_ref().unwrap()[0].enabled);
        assert_eq!(cfg.disabled_client_mods.as_deref(), Some(&[][..]));

        apply_mod_toggle(&mut cfg, Some(&manifest), "custom:my-custom.jar", true).unwrap();
        assert!(custom_jar.exists());
        assert!(!custom_disabled.exists());
        assert!(cfg.custom_client_mods.as_ref().unwrap()[0].enabled);
        assert_eq!(cfg.disabled_client_mods.as_deref(), Some(&[][..]));

        // Unknown custom mod returns error and does not fall through to set_official_enabled
        assert!(apply_mod_toggle(&mut cfg, Some(&manifest), "custom:missing.jar", false).is_err());
        assert_eq!(cfg.disabled_client_mods.as_deref(), Some(&[][..]));
    }

    #[test]
    fn initial_directory_validation_and_configuration_regression() {
        let root = tempfile::tempdir().unwrap();
        let default_dir = root.path().join(".minecraft-lampas");

        let mut cfg = default_config();
        cfg.game_dir = default_dir.to_string_lossy().into_owned();
        cfg.game_dir_configured = Some(false);

        // Fresh install: validating the pre-filled default path must succeed
        let val = validate_directory_for_config(&cfg, &cfg.game_dir, false);
        assert!(val.valid, "unexpected reason: {:?}", val.reason);

        // Applying initial config creates the folder and marks game_dir_configured = Some(true)
        apply_initial_directory_config(&mut cfg, &default_dir.to_string_lossy(), false).unwrap();
        assert!(default_dir.is_dir());
        assert_eq!(cfg.game_dir_configured, Some(true));
        assert_eq!(cfg.game_dir_preexisting_entries, None);

        // Second call to initial configuration is rejected
        let second =
            apply_initial_directory_config(&mut cfg, &default_dir.to_string_lossy(), false);
        assert!(
            second
                .unwrap_err()
                .to_string()
                .contains("already configured")
        );

        // Once configured, validating the active game folder for a move is rejected
        let after = validate_directory_for_config(&cfg, &cfg.game_dir, false);
        assert!(!after.valid);
        assert_eq!(
            after.reason.as_deref(),
            Some("Target folder is already the active game folder")
        );

        // Non-empty existing folder is accepted on first run and records preexisting entries
        let preexisting_dir = root.path().join("preexisting");
        std::fs::create_dir_all(&preexisting_dir).unwrap();
        std::fs::write(preexisting_dir.join("keep.txt"), b"hello").unwrap();
        let mut cfg2 = default_config();
        cfg2.game_dir = default_dir.to_string_lossy().into_owned();
        cfg2.game_dir_configured = Some(false);
        apply_initial_directory_config(&mut cfg2, &preexisting_dir.to_string_lossy(), false)
            .unwrap();
        assert_eq!(cfg2.game_dir_configured, Some(true));
        assert_eq!(
            cfg2.game_dir_preexisting_entries,
            Some(vec!["keep.txt".to_string()])
        );
    }
}
