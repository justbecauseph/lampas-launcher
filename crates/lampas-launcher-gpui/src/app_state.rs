use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    AppContext, ClipboardItem, ClipboardKind, Context, Entity, Image, PathPromptOptions,
    ScrollHandle, Subscription, Task, UniformListScrollHandle,
};
use lampas_launcher_core::types::*;

use crate::action_guard::{ActionGuard, open_location_key, open_subfolder_key, open_url_key};
use crate::backend_bridge::LauncherBackend;
use crate::fonts::FontCheckResult;
use crate::gpui_tokio::Tokio;
use crate::utils::{format_friendly_error, format_utc_filename_timestamp, sanitize_ui_error};
use crate::widgets::slider::RamSlider;
use crate::widgets::text_input::MarahaTextInput;
use crate::win_metrics::{self, ProcessMemorySample};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveView {
    Play,
    Mods,
    ResourcePacks,
    Console,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModsFilter {
    All,
    MyMods,
    Shaders,
    Optional,
    Disabled,
    Required,
    Category(&'static str),
}

impl ModsFilter {
    pub fn matches(&self, m: &ModCatalogEntry) -> bool {
        match *self {
            ModsFilter::All => true,
            ModsFilter::MyMods => m.source == ModSource::Custom,
            ModsFilter::Shaders => false,
            ModsFilter::Optional => m.can_disable && m.source == ModSource::Official,
            ModsFilter::Disabled => !m.enabled,
            ModsFilter::Required => m.source == ModSource::Official && !m.can_disable,
            ModsFilter::Category(cat) => m
                .categories
                .as_ref()
                .map(|cats| cats.iter().any(|c| c.eq_ignore_ascii_case(cat)))
                .unwrap_or(false),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone)]
pub struct ToastItem {
    pub id: u64,
    pub message: String,
    pub kind: ToastKind,
}

#[derive(Debug, Clone)]
pub enum ActiveModal {
    InitialDir {
        #[allow(dead_code)]
        target: String,
        validation_error: Option<String>,
    },
    MoveDir {
        target: String,
        progress: Option<DirectoryMoveProgress>,
        error: Option<String>,
    },
    RemoveFilesConfirm {
        plan: GameFilesRemovalPlanDto,
        reset_settings: bool,
    },
    Diagnostics {
        consent_checked: bool,
        upload_result: Option<DiagnosticUploadResult>,
        error: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct BenchmarkConfig {
    pub report_path: PathBuf,
    pub screenshot_dir: PathBuf,
}

#[derive(Debug, serde::Serialize)]
pub struct SmokeBenchmarkReport {
    pub gpui_version: &'static str,
    pub renderer: &'static str,
    pub time_to_first_frame_ms: f64,
    pub views_rendered: Vec<&'static str>,
    pub console_total_lines: usize,
    pub console_filtered_lines: usize,
    pub mod_count: usize,
    pub resource_pack_count: usize,
    pub fonts: Vec<FontCheckResult>,
    pub memory: Option<ProcessMemorySample>,
    pub screenshots: Vec<(String, Option<(u32, u32)>)>,
}

pub struct LauncherApp {
    pub started_at: Instant,
    pub first_frame_ms: Option<f64>,
    pub backend: Arc<dyn LauncherBackend>,
    pub active_view: ActiveView,
    pub fonts: Vec<FontCheckResult>,
    pub benchmark: Option<BenchmarkConfig>,
    pub benchmark_started: bool,

    // Domain state
    pub settings: RendererSettingsDto,
    pub directory_status: DirectoryStatus,
    pub user: Option<RendererUserProfile>,
    pub auth_status: AuthStorageStatusDto,
    pub server_status: ServerStatus,
    pub update_info: Option<LauncherUpdateInfo>,
    pub installed_runtime: Option<InstalledRuntimeInfo>,
    pub mod_catalog: Vec<ModCatalogEntry>,
    pub custom_shaders: Vec<CustomShaderPack>,
    pub resource_packs: ResourcePackListing,
    pub sync_progress: SyncProgress,
    pub game_running: bool,
    pub is_operation_busy: bool,
    pub actions: ActionGuard,
    pub launch_error: Option<String>,
    pub launch_error_can_repair: bool,
    pub last_seen_exit_seq: u64,
    pub user_stopped_game: bool,
    pub window_visible: Arc<AtomicBool>,
    pub last_log_seq: Option<u64>,
    pub settings_seq: u64,
    pub mods_seq: u64,
    pub rp_seq: u64,
    pub shaders_seq: u64,
    pub _visibility_sub: Option<Subscription>,

    // Images & toasts
    pub avatar_image: Option<Arc<Image>>,
    pub mod_icons: HashMap<String, Arc<Image>>,
    pub mod_icons_in_flight: HashSet<String>,
    pub toasts: Vec<ToastItem>,
    pub next_toast_id: u64,
    pub saved_flash_until: Option<Instant>,

    // Mods view state
    pub mods_filter: ModsFilter,
    pub mods_search_input: Entity<MarahaTextInput>,
    pub mods_search_query: String,
    pub mods_debounce_task: Option<Task<()>>,
    pub mods_scroll_handle: UniformListScrollHandle,
    pub cached_filtered_mod_indices: Vec<usize>,
    pub cached_filtered_shader_indices: Vec<usize>,
    mod_search_haystacks: Vec<String>,
    shader_search_haystacks: Vec<String>,

    // Console view state
    pub all_logs: Arc<Vec<GameLogEntry>>,
    pub console_level_filter: Option<GameLogLevel>,
    pub console_filtered_indices: Vec<usize>,
    pub dropped_logs: u64,
    pub autoscroll: bool,
    pub console_scroll_handle: UniformListScrollHandle,

    // Settings & Resource Packs scroll handles
    pub settings_scroll_handle: ScrollHandle,
    pub rp_scroll_handle: ScrollHandle,
    pub ram_slider: Entity<RamSlider>,
    pub settings_advanced_open: bool,
    pub portal_url_input: Entity<MarahaTextInput>,
    pub java_args_input: Entity<MarahaTextInput>,
    pub java_args_error: Option<String>,
    pub storage_report: Option<GameDirStorageReport>,
    pub storage_scanning: bool,
    pub storage_error: Option<String>,
    pub storage_scan_seq: u64,

    // Modals
    pub active_modal: Option<ActiveModal>,
    pub initial_dir_input: Entity<MarahaTextInput>,
}

impl LauncherApp {
    pub fn new(
        started_at: Instant,
        backend: Arc<dyn LauncherBackend>,
        fonts: Vec<FontCheckResult>,
        benchmark: Option<BenchmarkConfig>,
        initial_view: ActiveView,
        window_visible: Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) -> Self {
        let app_weak = cx.entity().downgrade();
        let settings = backend.get_settings_sync();
        let initial_ram_gb = settings.allocated_ram_gb.round().clamp(2.0, 32.0) as i32;
        let initial_portal_url = settings.portal_url.clone();
        let initial_java_args = settings.java_args.clone();
        let initial_game_dir = settings.game_dir.clone();
        let initial_game_dir_configured = settings.game_dir_configured.unwrap_or(true);

        let mods_search_input = cx.new(|cx| {
            let app_entity = app_weak.clone();
            MarahaTextInput::new("Search mods, categories…", cx)
                .with_plain_sans()
                .on_change(move |text, _, cx| {
                    let q = text.to_string();
                    if let Some(app_entity) = app_entity.upgrade() {
                        app_entity.update(cx, |app, cx| {
                            app.schedule_mods_search_debounce(q.clone(), cx);
                        });
                    }
                })
        });

        let portal_url_input = cx.new(|cx| {
            MarahaTextInput::new("https://dev.lampas.town", cx).with_value(initial_portal_url)
        });
        let java_args_input = cx.new(|cx| {
            let input = MarahaTextInput::new("-Dexample=value -XX:+UseStringDeduplication", cx);
            if let Some(args) = initial_java_args {
                input.with_value(args)
            } else {
                input
            }
        });
        let initial_dir_input = cx.new(|cx| MarahaTextInput::new("", cx));

        let ram_slider = cx.new(|_cx| {
            let app_entity = app_weak.clone();
            RamSlider::new(initial_ram_gb, move |gb, _, cx| {
                if let Some(app_entity) = app_entity.upgrade() {
                    app_entity.update(cx, |app, cx| {
                        let current_gb = app.settings.allocated_ram_gb.round() as i32;
                        if app
                            .actions
                            .is_global_mutation_busy(app.game_running, app.is_operation_busy)
                        {
                            app.ram_slider
                                .update(cx, |s, cx| s.set_value(current_gb, cx));
                            return;
                        }
                        if current_gb == gb {
                            return;
                        }
                        app.apply_settings_patch(
                            UpdateSettingsDto {
                                allocated_ram_gb: Some(gb as f64),
                                ..Default::default()
                            },
                            cx,
                        );
                    });
                }
            })
        });
        cx.observe(&ram_slider, |_, _, cx| cx.notify()).detach();

        let mut app = Self {
            started_at,
            first_frame_ms: None,
            backend: Arc::clone(&backend),
            active_view: initial_view,
            fonts,
            benchmark,
            benchmark_started: false,
            settings,
            directory_status: DirectoryStatus {
                game_dir: initial_game_dir.clone(),
                is_configured: initial_game_dir_configured,
                default_game_dir: initial_game_dir,
                default_is_app_storage: false,
                exists: true,
                has_installation: true,
            },
            user: None,
            auth_status: AuthStorageStatusDto {
                backend: AuthStorageBackend::WindowsDpapi,
                session_only: false,
                persistence_available: true,
                session_persisted: Some(true),
                last_persistence_error: None,
                last_cleanup_error: None,
            },
            server_status: ServerStatus {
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
            },
            update_info: None,
            installed_runtime: None,
            mod_catalog: Vec::new(),
            custom_shaders: Vec::new(),
            resource_packs: ResourcePackListing {
                packs: Vec::new(),
                options_readable: true,
                game_options_exist: true,
                message: None,
            },
            sync_progress: SyncProgress {
                status: SyncStatus::Idle,
                message: "Ready".into(),
                current_file: None,
                files_completed: 0,
                total_files: 0,
                percent: 0.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            },
            game_running: false,
            is_operation_busy: false,
            actions: ActionGuard::default(),
            launch_error: None,
            launch_error_can_repair: false,
            last_seen_exit_seq: 0,
            user_stopped_game: false,
            window_visible,
            last_log_seq: None,
            settings_seq: 0,
            mods_seq: 0,
            rp_seq: 0,
            shaders_seq: 0,
            _visibility_sub: None,
            avatar_image: None,
            mod_icons: HashMap::new(),
            mod_icons_in_flight: HashSet::new(),
            toasts: Vec::new(),
            next_toast_id: 1,
            saved_flash_until: None,
            mods_filter: ModsFilter::All,
            mods_search_input,
            mods_search_query: String::new(),
            mods_debounce_task: None,
            mods_scroll_handle: UniformListScrollHandle::new(),
            cached_filtered_mod_indices: Vec::new(),
            cached_filtered_shader_indices: Vec::new(),
            mod_search_haystacks: Vec::new(),
            shader_search_haystacks: Vec::new(),
            all_logs: Arc::new(Vec::new()),
            console_level_filter: None,
            console_filtered_indices: Vec::new(),
            dropped_logs: 0,
            autoscroll: true,
            console_scroll_handle: UniformListScrollHandle::new(),
            settings_scroll_handle: ScrollHandle::new(),
            rp_scroll_handle: ScrollHandle::new(),
            ram_slider,
            settings_advanced_open: false,
            portal_url_input,
            java_args_input,
            java_args_error: None,
            storage_report: None,
            storage_scanning: false,
            storage_error: None,
            storage_scan_seq: 0,
            active_modal: None,
            initial_dir_input,
        };

        app.load_initial_snapshot(cx);
        if app.benchmark.is_none() {
            app.start_live_pollers(cx);
        }
        app
    }

    pub fn push_toast(
        &mut self,
        message: impl Into<String>,
        kind: ToastKind,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        let raw = message.into();
        let message = if kind == ToastKind::Error {
            crate::utils::sanitize_ui_error(&raw)
        } else {
            raw
        };
        self.toasts.push(ToastItem { id, message, kind });
        const MAX_TOASTS: usize = 6;
        if self.toasts.len() > MAX_TOASTS {
            let excess = self.toasts.len() - MAX_TOASTS;
            self.toasts.drain(..excess);
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(3500))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.toasts.retain(|t| t.id != id);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn flash_saved(&mut self, cx: &mut Context<Self>) {
        self.saved_flash_until = Some(Instant::now() + Duration::from_millis(1800));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1850))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .saved_flash_until
                    .is_some_and(|until| Instant::now() >= until)
                {
                    this.saved_flash_until = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn is_window_visible(&self) -> bool {
        self.window_visible.load(Ordering::Acquire)
    }

    pub fn visible_log_count(&self) -> usize {
        if self.console_level_filter.is_some() {
            self.console_filtered_indices.len()
        } else {
            self.all_logs.len()
        }
    }

    pub fn visible_log_at(&self, ix: usize) -> Option<&GameLogEntry> {
        if self.console_level_filter.is_some() {
            self.console_filtered_indices
                .get(ix)
                .and_then(|&real_ix| self.all_logs.get(real_ix))
        } else {
            self.all_logs.get(ix)
        }
    }

    pub fn set_console_level_filter(
        &mut self,
        filter: Option<GameLogLevel>,
        cx: &mut Context<Self>,
    ) {
        if self.console_level_filter == filter {
            return;
        }
        self.console_level_filter = filter;
        self.rebuild_console_filtered_indices();
        let vis = self.visible_log_count();
        if self.autoscroll && vis > 0 {
            self.console_scroll_handle
                .scroll_to_item(vis.saturating_sub(1), gpui::ScrollStrategy::Bottom);
        } else if vis > 0 {
            self.console_scroll_handle
                .scroll_to_item(0, gpui::ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn rebuild_console_filtered_indices(&mut self) {
        let Some(filter) = self.console_level_filter else {
            self.console_filtered_indices.clear();
            return;
        };
        self.console_filtered_indices = self
            .all_logs
            .iter()
            .enumerate()
            .filter_map(|(ix, entry)| {
                let matches = match filter {
                    GameLogLevel::Info => {
                        matches!(entry.level, GameLogLevel::Info | GameLogLevel::Chat)
                    }
                    other => entry.level == other,
                };
                matches.then_some(ix)
            })
            .collect();
    }

    pub fn set_mods_filter(&mut self, filter: ModsFilter, cx: &mut Context<Self>) {
        if self.mods_filter == filter {
            return;
        }
        self.mods_filter = filter;
        self.rebuild_filtered_mods_cache();
        self.mods_scroll_handle
            .scroll_to_item(0, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    fn rebuild_mod_search_haystacks(&mut self) {
        self.mod_search_haystacks = self
            .mod_catalog
            .iter()
            .map(|m| {
                let mut hay = String::new();
                if let Some(name) = &m.name {
                    hay.push_str(name);
                    hay.push('\0');
                }
                hay.push_str(&m.id);
                hay.push('\0');
                if let Some(file) = &m.filename {
                    hay.push_str(file);
                    hay.push('\0');
                }
                if let Some(desc) = &m.description {
                    hay.push_str(desc);
                    hay.push('\0');
                }
                if let Some(cats) = &m.categories {
                    for c in cats {
                        hay.push_str(c);
                        hay.push('\0');
                    }
                }
                hay.to_lowercase()
            })
            .collect();
    }

    fn rebuild_shader_search_haystacks(&mut self) {
        self.shader_search_haystacks = self
            .custom_shaders
            .iter()
            .map(|s| s.filename.to_lowercase())
            .collect();
    }

    fn rebuild_filtered_mods_cache(&mut self) {
        let q = self.mods_search_query.trim().to_lowercase();
        if self.mods_filter == ModsFilter::Shaders {
            self.cached_filtered_mod_indices.clear();
            self.cached_filtered_shader_indices = self
                .custom_shaders
                .iter()
                .enumerate()
                .filter_map(|(i, _)| {
                    if q.is_empty()
                        || self
                            .shader_search_haystacks
                            .get(i)
                            .is_some_and(|h| h.contains(&q))
                    {
                        Some(i)
                    } else {
                        None
                    }
                })
                .collect();
        } else {
            self.cached_filtered_shader_indices.clear();
            self.cached_filtered_mod_indices = self
                .mod_catalog
                .iter()
                .enumerate()
                .filter_map(|(i, m)| {
                    if !self.mods_filter.matches(m) {
                        return None;
                    }
                    if q.is_empty()
                        || self
                            .mod_search_haystacks
                            .get(i)
                            .is_some_and(|h| h.contains(&q))
                    {
                        Some(i)
                    } else {
                        None
                    }
                })
                .collect();
        }
    }

    fn start_live_pollers(&self, cx: &mut Context<Self>) {
        let backend_live = Arc::clone(&self.backend);
        let window_visible = Arc::clone(&self.window_visible);
        cx.spawn(async move |this, cx| {
            loop {
                let interval_ms = if window_visible.load(Ordering::Acquire) {
                    120
                } else {
                    1000
                };
                cx.background_executor()
                    .timer(Duration::from_millis(interval_ms))
                    .await;
                let last_log_seq = this.read_with(cx, |a, _| a.last_log_seq).ok().flatten();
                let backend = Arc::clone(&backend_live);
                let res = Tokio::spawn(
                    cx,
                    async move { backend.poll_live_state(last_log_seq).await },
                )
                .await;
                if let Ok(Ok(snap)) = res {
                    let ok = this.update(cx, |this, cx| {
                        let mut need_notify = false;
                        this.last_log_seq = Some(snap.log_seq);

                        let accept_sync = this
                            .actions
                            .should_accept_polled_sync(snap.sync_progress.status);
                        let sync_changed = accept_sync && this.sync_progress != snap.sync_progress;
                        let run_changed = this.game_running != snap.game_running;
                        if run_changed && !snap.game_running {
                            this.actions.stopping_game = false;
                        }
                        if let Some(ActiveModal::MoveDir { progress, .. }) = &mut this.active_modal
                            && snap.move_progress.is_some()
                            && *progress != snap.move_progress
                        {
                            *progress = snap.move_progress;
                            need_notify = true;
                        }

                        if let Some((seq, code)) = snap.last_game_exit
                            && seq > this.last_seen_exit_seq
                        {
                            this.last_seen_exit_seq = seq;
                            let user_stopped = std::mem::take(&mut this.user_stopped_game);
                            if code == Some(0) {
                                this.push_toast("Minecraft closed.", ToastKind::Info, cx);
                            } else if !user_stopped {
                                this.launch_error = Some(match code {
                                    Some(c) => {
                                        format!("Minecraft exited unexpectedly (exit code {c}).")
                                    }
                                    None => "Minecraft exited unexpectedly.".into(),
                                });
                                this.launch_error_can_repair = true;
                                need_notify = true;
                            }
                        }

                        let logs_updated = if let Some(logs) = snap.logs {
                            let prev_len = this.all_logs.len();
                            this.all_logs = Arc::new(logs);
                            this.rebuild_console_filtered_indices();
                            let vis_len = this.visible_log_count();
                            if this.autoscroll && this.all_logs.len() != prev_len && vis_len > 0 {
                                this.console_scroll_handle.scroll_to_item(
                                    vis_len.saturating_sub(1),
                                    gpui::ScrollStrategy::Bottom,
                                );
                            }
                            true
                        } else {
                            false
                        };

                        if logs_updated
                            || sync_changed
                            || run_changed
                            || this.dropped_logs != snap.dropped_logs
                            || this.is_operation_busy != snap.is_operation_busy
                        {
                            if accept_sync {
                                this.sync_progress = snap.sync_progress;
                            }
                            this.dropped_logs = snap.dropped_logs;
                            this.game_running = snap.game_running;
                            this.is_operation_busy = snap.is_operation_busy;
                            need_notify = true;
                        }

                        if need_notify {
                            cx.notify();
                        }
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            }
        })
        .detach();

        let backend_srv = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(15))
                    .await;
                let backend = Arc::clone(&backend_srv);
                let res = Tokio::spawn(cx, async move { backend.poll_server_status().await }).await;
                if let Ok(Ok(st)) = res {
                    let ok = this.update(cx, |this, cx| {
                        if this.server_status != st {
                            this.server_status = st;
                            cx.notify();
                        }
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            }
        })
        .detach();

        let backend_upd = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(3600))
                    .await;
                let backend = Arc::clone(&backend_upd);
                let res = Tokio::spawn(cx, async move { backend.check_for_updates().await }).await;
                if let Ok(Ok(upd)) = res {
                    let ok = this.update(cx, |this, cx| {
                        if this.update_info != upd {
                            this.update_info = upd;
                            cx.notify();
                        }
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            }
        })
        .detach();
    }

    pub fn schedule_mods_search_debounce(&mut self, query: String, cx: &mut Context<Self>) {
        self.mods_debounce_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.mods_search_query != query {
                    this.mods_search_query = query;
                    this.rebuild_filtered_mods_cache();
                    this.mods_scroll_handle
                        .scroll_to_item(0, gpui::ScrollStrategy::Top);
                    cx.notify();
                }
            });
        }));
    }

    pub fn load_initial_snapshot(&mut self, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.load_initial().await }).await;
            if let Ok(Ok(snap)) = res {
                let _ = this.update(cx, |this, cx| {
                    if this.settings_seq == 0 {
                        this.settings = snap.settings.clone();
                        let portal_url = snap.settings.portal_url.clone();
                        let java_args = snap.settings.java_args.clone().unwrap_or_default();
                        let ram = snap.settings.allocated_ram_gb.round() as i32;
                        this.ram_slider.update(cx, |s, cx| s.set_value(ram, cx));
                        this.portal_url_input
                            .update(cx, |inp, cx| inp.set_value(portal_url, cx));
                        this.java_args_input
                            .update(cx, |inp, cx| inp.set_value(java_args, cx));
                    }
                    if !this.directory_status.is_configured || this.settings_seq == 0 {
                        this.directory_status = snap.directory_status.clone();
                    }
                    if this.user.is_none() {
                        this.user = snap.user.clone();
                    }
                    this.auth_status = snap.auth_status;
                    this.server_status = snap.server_status;
                    this.update_info = snap.update_info;
                    this.installed_runtime = snap.installed_runtime;
                    if this.mods_seq == 0 {
                        this.mod_catalog = snap.mod_catalog;
                        this.rebuild_mod_search_haystacks();
                    }
                    if this.shaders_seq == 0 {
                        this.custom_shaders = snap.custom_shaders;
                        this.rebuild_shader_search_haystacks();
                    }
                    this.rebuild_filtered_mods_cache();
                    if this.rp_seq == 0 {
                        this.resource_packs = snap.resource_packs;
                    }
                    if !this.actions.is_sync_or_launch_active() {
                        this.sync_progress = snap.sync_progress;
                    }
                    this.all_logs = Arc::new(snap.logs);
                    this.last_log_seq = Some(snap.log_seq);
                    this.rebuild_console_filtered_indices();
                    this.dropped_logs = snap.dropped_logs;
                    this.game_running = snap.game_running;

                    let default_dir = snap.directory_status.default_game_dir.clone();
                    if this.active_modal.is_none() {
                        this.initial_dir_input
                            .update(cx, |inp, cx| inp.set_value(default_dir.clone(), cx));
                        if this.benchmark.is_none() && !snap.directory_status.is_configured {
                            this.active_modal = Some(ActiveModal::InitialDir {
                                target: default_dir,
                                validation_error: None,
                            });
                        }
                    }

                    if this.settings.external_images {
                        if this.user.is_some() && this.avatar_image.is_none() {
                            this.fetch_avatar_async(cx);
                        }
                        this.fetch_mod_icons_async(cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn fetch_avatar_async(&mut self, cx: &mut Context<Self>) {
        if !self.settings.external_images {
            self.avatar_image = None;
            return;
        }
        let Some(expected_user_id) = self.user.as_ref().map(|u| u.id.clone()) else {
            self.avatar_image = None;
            return;
        };
        let expected_mc_uuid = self.user.as_ref().and_then(|u| u.minecraft_uuid.clone());
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.get_avatar_image().await }).await;
            if let Ok(Ok(Some(img))) = res {
                let _ = this.update(cx, |this, cx| {
                    let same_user = this.user.as_ref().is_some_and(|u| {
                        u.id == expected_user_id && u.minecraft_uuid == expected_mc_uuid
                    });
                    if this.settings.external_images && same_user {
                        this.avatar_image = Some(img);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub fn fetch_mod_icons_async(&mut self, cx: &mut Context<Self>) {
        if !self.settings.external_images {
            return;
        }
        let mut to_fetch = Vec::new();
        for m in &self.mod_catalog {
            if m.icon_url.is_some()
                && !self.mod_icons.contains_key(&m.id)
                && !self.mod_icons_in_flight.contains(&m.id)
            {
                self.mod_icons_in_flight.insert(m.id.clone());
                to_fetch.push(m.id.clone());
            }
        }
        if to_fetch.is_empty() {
            return;
        }

        for chunk in to_fetch.chunks(4) {
            for id in chunk {
                let backend = Arc::clone(&self.backend);
                let mod_id = id.clone();
                cx.spawn(async move |this, cx| {
                    let id_req = mod_id.clone();
                    let res =
                        Tokio::spawn(cx, async move { backend.get_mod_icon_image(id_req).await })
                            .await;
                    let _ = this.update(cx, |this, cx| {
                        this.mod_icons_in_flight.remove(&mod_id);
                        if !this.settings.external_images {
                            return;
                        }
                        if let Ok(Ok(Some(img))) = res {
                            this.mod_icons.insert(mod_id, img);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }

    pub fn trigger_launch(&mut self, force_repair: bool, cx: &mut Context<Self>) {
        if self.user.is_none() {
            self.trigger_sign_in(cx);
            return;
        }
        if !self
            .actions
            .try_begin_launch(self.game_running, self.is_operation_busy)
        {
            return;
        }
        let backend = Arc::clone(&self.backend);
        self.launch_error = None;
        self.launch_error_can_repair = false;
        self.sync_progress = if force_repair {
            SyncProgress {
                status: SyncStatus::Repairing,
                message: "Checking every game file…".into(),
                current_file: None,
                files_completed: 0,
                total_files: 0,
                percent: 0.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            }
        } else if self.settings.no_sync == Some(true) {
            SyncProgress {
                status: SyncStatus::Staging,
                message: "Starting Minecraft…".into(),
                current_file: None,
                files_completed: 0,
                total_files: 0,
                percent: 2.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            }
        } else {
            SyncProgress {
                status: SyncStatus::Checking,
                message: "Checking for pack updates…".into(),
                current_file: None,
                files_completed: 0,
                total_files: 0,
                percent: 0.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            }
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res =
                Tokio::spawn(cx, async move { backend.launch_game(force_repair).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.actions.finish_launch();
                match res {
                    Ok(Ok(readiness)) if readiness.ready => {
                        this.game_running = true;
                        this.launch_error = None;
                        this.sync_progress.status = SyncStatus::Idle;
                        this.refresh_content_after_sync(cx);
                    }
                    Ok(Ok(readiness)) => {
                        this.sync_progress.status = SyncStatus::Error;
                        this.launch_error = readiness.message.map(|m| format_friendly_error(&m));
                        this.launch_error_can_repair = true;
                    }
                    Ok(Err(e)) => {
                        this.sync_progress.status = SyncStatus::Error;
                        let msg = format_friendly_error(&e.to_string());
                        this.launch_error = Some(msg.clone());
                        this.launch_error_can_repair = true;
                        this.push_toast(msg, ToastKind::Error, cx);
                    }
                    Err(e) => {
                        this.sync_progress.status = SyncStatus::Error;
                        this.launch_error = Some(format_friendly_error(&e.to_string()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_stop_game(&mut self, cx: &mut Context<Self>) {
        if !self.actions.try_begin_stop_game(self.game_running) {
            return;
        }
        self.user_stopped_game = true;
        let backend = Arc::clone(&self.backend);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.stop_game().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.actions.stopping_game = false;
                match res {
                    Ok(Ok(())) => {
                        this.game_running = false;
                        this.push_toast("Minecraft stopped.", ToastKind::Info, cx);
                    }
                    Ok(Err(e)) => {
                        this.user_stopped_game = false;
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        this.user_stopped_game = false;
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_sync_check(&mut self, force_repair: bool, cx: &mut Context<Self>) {
        if !self
            .actions
            .try_begin_sync(force_repair, self.game_running, self.is_operation_busy)
        {
            return;
        }
        let backend = Arc::clone(&self.backend);
        self.launch_error = None;
        self.launch_error_can_repair = false;
        self.sync_progress = SyncProgress {
            status: if force_repair {
                SyncStatus::Repairing
            } else {
                SyncStatus::Checking
            },
            message: if force_repair {
                "Repairing game files…".into()
            } else {
                "Checking files…".into()
            },
            current_file: None,
            files_completed: 0,
            total_files: 0,
            percent: 0.0,
            bytes_downloaded: 0,
            total_bytes: 0,
        };
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.start_sync(force_repair).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.actions.finish_sync();
                match res {
                    Ok(Ok(r)) => {
                        this.sync_progress.status = SyncStatus::Idle;
                        this.sync_progress.percent = 100.0;
                        this.launch_error = None;
                        this.launch_error_can_repair = false;
                        this.refresh_content_after_sync(cx);
                        this.push_toast(
                            r.message
                                .unwrap_or_else(|| "All game files verified.".into()),
                            ToastKind::Success,
                            cx,
                        );
                    }
                    Ok(Err(e)) => {
                        this.sync_progress.status = SyncStatus::Error;
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        this.sync_progress.status = SyncStatus::Error;
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_content_after_sync(&mut self, cx: &mut Context<Self>) {
        self.invalidate_storage_report();
        self.mods_seq += 1;
        let mods_seq = self.mods_seq;
        self.rp_seq += 1;
        let rp_seq = self.rp_seq;
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.refresh_local_content().await }).await;
            if let Ok(Ok((runtime, mods, packs))) = res {
                let _ = this.update(cx, |this, cx| {
                    this.installed_runtime = runtime;
                    if this.mods_seq == mods_seq {
                        this.mod_catalog = mods;
                        this.rebuild_mod_search_haystacks();
                        this.rebuild_filtered_mods_cache();
                    }
                    if this.rp_seq == rp_seq {
                        this.resource_packs = packs;
                    }
                    if this.settings.external_images {
                        this.fetch_mod_icons_async(cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn trigger_sign_in(&mut self, cx: &mut Context<Self>) {
        if !self.actions.try_begin_sign_in() {
            return;
        }
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.sign_in().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.actions.signing_in = false;
                match res {
                    Ok(Ok(Some(u))) => {
                        this.user = Some(u);
                        this.fetch_avatar_async(cx);
                        this.push_toast("Signed in.", ToastKind::Success, cx);
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(e)) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_sign_out(&mut self, cx: &mut Context<Self>) {
        if !self.actions.try_begin_sign_out() {
            return;
        }
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.sign_out().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.actions.signing_out = false;
                match res {
                    Ok(Ok(())) => {
                        this.user = None;
                        this.avatar_image = None;
                        this.push_toast("Signed out.", ToastKind::Info, cx);
                    }
                    Ok(Err(e)) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn apply_settings_patch(&mut self, patch: UpdateSettingsDto, cx: &mut Context<Self>) {
        self.apply_settings_patch_inner(None, patch, cx);
    }

    pub fn apply_settings_patch_keyed(
        &mut self,
        key: &'static str,
        patch: UpdateSettingsDto,
        cx: &mut Context<Self>,
    ) {
        if !self.actions.try_begin_setting(key) {
            return;
        }
        cx.notify();
        self.apply_settings_patch_inner(Some(key), patch, cx);
    }

    fn apply_settings_patch_inner(
        &mut self,
        key: Option<&'static str>,
        patch: UpdateSettingsDto,
        cx: &mut Context<Self>,
    ) {
        self.settings_seq += 1;
        let seq = self.settings_seq;
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.update_settings(patch).await }).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(k) = key {
                    this.actions.finish_setting(k);
                }
                if this.settings_seq != seq {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(Ok(updated)) => {
                        let portal_changed = this.settings.portal_url != updated.portal_url;
                        let ext = updated.external_images;
                        let ram = updated.allocated_ram_gb.round() as i32;
                        this.settings = updated;
                        if portal_changed {
                            this.user = None;
                            this.avatar_image = None;
                        }
                        this.ram_slider.update(cx, |s, cx| s.set_value(ram, cx));
                        if !ext {
                            this.avatar_image = None;
                            this.mod_icons.clear();
                        } else {
                            if this.user.is_some() && this.avatar_image.is_none() {
                                this.fetch_avatar_async(cx);
                            }
                            this.fetch_mod_icons_async(cx);
                        }
                        this.flash_saved(cx);
                    }
                    Ok(Err(e)) => {
                        let ram = this.settings.allocated_ram_gb.round() as i32;
                        this.ram_slider.update(cx, |s, cx| s.set_value(ram, cx));
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        let ram = this.settings.allocated_ram_gb.round() as i32;
                        this.ram_slider.update(cx, |s, cx| s.set_value(ram, cx));
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_mod(&mut self, id_or_filename: String, enabled: bool, cx: &mut Context<Self>) {
        if self
            .actions
            .is_global_mutation_busy(self.game_running, self.is_operation_busy)
            || !self.actions.try_begin_mod_toggle(id_or_filename.clone())
        {
            return;
        }
        self.mods_seq += 1;
        let seq = self.mods_seq;
        for m in &mut self.mod_catalog {
            if m.id == id_or_filename {
                m.enabled = enabled;
            }
        }
        self.rebuild_filtered_mods_cache();
        cx.notify();

        let backend = Arc::clone(&self.backend);
        let key_done = id_or_filename.clone();
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move {
                backend.toggle_mod(id_or_filename, enabled).await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.actions.finish_mod_toggle(&key_done);
                if this.mods_seq != seq {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(Ok(catalog)) => {
                        this.mod_catalog = catalog;
                        this.rebuild_mod_search_haystacks();
                        this.rebuild_filtered_mods_cache();
                    }
                    Ok(Err(e)) => {
                        for m in &mut this.mod_catalog {
                            if m.id == key_done {
                                m.enabled = !enabled;
                            }
                        }
                        this.rebuild_filtered_mods_cache();
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        for m in &mut this.mod_catalog {
                            if m.id == key_done {
                                m.enabled = !enabled;
                            }
                        }
                        this.rebuild_filtered_mods_cache();
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn add_mod_paths(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if self
            .actions
            .is_global_mutation_busy(self.game_running, self.is_operation_busy)
            || self.actions.adding_mods
        {
            return;
        }
        self.actions.adding_mods = true;
        cx.notify();
        self.add_mod_paths_inner(paths, cx);
    }

    fn add_mod_paths_inner(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        let is_shaders = self.mods_filter == ModsFilter::Shaders;
        cx.spawn(async move |this, cx| {
            if is_shaders {
                let shaders_seq = match this.update(cx, |this, _| {
                    this.shaders_seq += 1;
                    this.shaders_seq
                }) {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let res =
                    Tokio::spawn(cx, async move { backend.add_custom_shaders(paths).await }).await;
                let _ = this.update(cx, |this, cx| {
                    this.actions.adding_mods = false;
                    if this.shaders_seq != shaders_seq {
                        cx.notify();
                        return;
                    }
                    match res {
                        Ok(Ok(shaders)) => {
                            this.custom_shaders = shaders;
                            this.rebuild_shader_search_haystacks();
                            this.rebuild_filtered_mods_cache();
                            this.invalidate_storage_report();
                            this.push_toast("Shader pack added.", ToastKind::Success, cx);
                        }
                        Ok(Err(e)) => this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        ),
                        Err(e) => this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        ),
                    }
                    cx.notify();
                });
            } else {
                let seq = match this.update(cx, |this, _| {
                    this.mods_seq += 1;
                    this.mods_seq
                }) {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let res =
                    Tokio::spawn(cx, async move { backend.add_custom_mods(paths).await }).await;
                let _ = this.update(cx, |this, cx| {
                    this.actions.adding_mods = false;
                    if this.mods_seq != seq {
                        cx.notify();
                        return;
                    }
                    match res {
                        Ok(Ok(catalog)) => {
                            this.mod_catalog = catalog;
                            this.rebuild_mod_search_haystacks();
                            this.rebuild_filtered_mods_cache();
                            this.invalidate_storage_report();
                            this.push_toast("Mod added.", ToastKind::Success, cx);
                        }
                        Ok(Err(e)) => this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        ),
                        Err(e) => this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        ),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn prompt_add_mod_files(&mut self, cx: &mut Context<Self>) {
        if self
            .actions
            .is_global_mutation_busy(self.game_running, self.is_operation_busy)
            || self.actions.adding_mods
        {
            return;
        }
        self.actions.adding_mods = true;
        cx.notify();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Select mod .jar or shader .zip files".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = receiver.await;
            let strs: Vec<String> = match paths {
                Ok(Ok(Some(paths))) => paths
                    .into_iter()
                    .filter_map(|p| p.to_str().map(str::to_string))
                    .collect(),
                _ => Vec::new(),
            };
            let _ = this.update(cx, |this, cx| {
                if strs.is_empty() {
                    this.actions.adding_mods = false;
                    cx.notify();
                } else {
                    this.add_mod_paths_inner(strs, cx);
                }
            });
        })
        .detach();
    }

    pub fn remove_custom_mod(&mut self, filename: String, cx: &mut Context<Self>) {
        if self
            .actions
            .is_global_mutation_busy(self.game_running, self.is_operation_busy)
            || !self.actions.try_begin_mod_remove(filename.clone())
        {
            return;
        }
        self.mods_seq += 1;
        let seq = self.mods_seq;
        cx.notify();
        let backend = Arc::clone(&self.backend);
        let key_done = filename.clone();
        cx.spawn(async move |this, cx| {
            let res =
                Tokio::spawn(cx, async move { backend.remove_custom_mod(filename).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.actions.finish_mod_remove(&key_done);
                match res {
                    Ok(Ok(catalog)) => {
                        if this.mods_seq == seq {
                            this.mod_catalog = catalog;
                            this.rebuild_mod_search_haystacks();
                            this.rebuild_filtered_mods_cache();
                            this.invalidate_storage_report();
                            this.push_toast("Mod removed.", ToastKind::Info, cx);
                        } else if this.mods_seq > seq
                            && this.actions.pending_mod_removals.is_empty()
                            && this.actions.pending_mod_toggles.is_empty()
                            && !this.actions.adding_mods
                        {
                            this.refresh_content_after_sync(cx);
                        }
                    }
                    Ok(Err(e)) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn remove_custom_shader(&mut self, filename: String, cx: &mut Context<Self>) {
        if self
            .actions
            .is_global_mutation_busy(self.game_running, self.is_operation_busy)
            || !self.actions.try_begin_shader_remove(filename.clone())
        {
            return;
        }
        self.shaders_seq += 1;
        let seq = self.shaders_seq;
        cx.notify();
        let backend = Arc::clone(&self.backend);
        let key_done = filename.clone();
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(
                cx,
                async move { backend.remove_custom_shader(filename).await },
            )
            .await;
            let _ = this.update(cx, |this, cx| {
                this.actions.finish_shader_remove(&key_done);
                match res {
                    Ok(Ok(shaders)) => {
                        if this.shaders_seq == seq {
                            this.custom_shaders = shaders;
                            this.rebuild_shader_search_haystacks();
                            this.rebuild_filtered_mods_cache();
                            this.invalidate_storage_report();
                            this.push_toast("Shader pack removed.", ToastKind::Info, cx);
                        } else if this.shaders_seq > seq {
                            this.custom_shaders.retain(|s| s.filename != key_done);
                            this.rebuild_shader_search_haystacks();
                            this.rebuild_filtered_mods_cache();
                        }
                    }
                    Ok(Err(e)) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_resource_pack(
        &mut self,
        filename: String,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self
            .actions
            .is_global_mutation_busy(self.game_running, self.is_operation_busy)
            || !self.actions.try_begin_rp_toggle(filename.clone())
        {
            return;
        }
        self.rp_seq += 1;
        let seq = self.rp_seq;
        for p in &mut self.resource_packs.packs {
            if p.filename == filename {
                p.enabled = enabled;
            }
        }
        cx.notify();

        let backend = Arc::clone(&self.backend);
        let key_done = filename.clone();
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move {
                backend.toggle_resource_pack(filename, enabled).await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.actions.finish_rp_toggle(&key_done);
                if this.rp_seq != seq {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(Ok(listing)) => {
                        this.resource_packs = listing;
                    }
                    Ok(Err(e)) => {
                        for p in &mut this.resource_packs.packs {
                            if p.filename == key_done {
                                p.enabled = !enabled;
                            }
                        }
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        for p in &mut this.resource_packs.packs {
                            if p.filename == key_done {
                                p.enabled = !enabled;
                            }
                        }
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn add_resource_pack_paths(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if self
            .actions
            .is_global_mutation_busy(self.game_running, self.is_operation_busy)
            || self.actions.adding_resource_packs
        {
            return;
        }
        self.actions.adding_resource_packs = true;
        cx.notify();
        self.add_resource_pack_paths_inner(paths, cx);
    }

    fn add_resource_pack_paths_inner(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        self.rp_seq += 1;
        let seq = self.rp_seq;
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res =
                Tokio::spawn(cx, async move { backend.add_resource_packs(paths).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.actions.adding_resource_packs = false;
                if this.rp_seq != seq {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(Ok(listing)) => {
                        this.resource_packs = listing;
                        this.invalidate_storage_report();
                        this.push_toast("Resource pack added.", ToastKind::Success, cx);
                    }
                    Ok(Err(e)) => {
                        this.push_toast(format_friendly_error(&e.to_string()), ToastKind::Error, cx)
                    }
                    Err(e) => {
                        this.push_toast(format_friendly_error(&e.to_string()), ToastKind::Error, cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn prompt_add_resource_packs(&mut self, cx: &mut Context<Self>) {
        if self
            .actions
            .is_global_mutation_busy(self.game_running, self.is_operation_busy)
            || self.actions.adding_resource_packs
        {
            return;
        }
        self.actions.adding_resource_packs = true;
        cx.notify();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Select resource pack .zip files".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = receiver.await;
            let strs: Vec<String> = match paths {
                Ok(Ok(Some(paths))) => paths
                    .into_iter()
                    .filter_map(|p| p.to_str().map(str::to_string))
                    .collect(),
                _ => Vec::new(),
            };
            let _ = this.update(cx, |this, cx| {
                if strs.is_empty() {
                    this.actions.adding_resource_packs = false;
                    cx.notify();
                } else {
                    this.add_resource_pack_paths_inner(strs, cx);
                }
            });
        })
        .detach();
    }

    pub fn remove_resource_pack(&mut self, filename: String, cx: &mut Context<Self>) {
        if self
            .actions
            .is_global_mutation_busy(self.game_running, self.is_operation_busy)
            || !self.actions.try_begin_rp_remove(filename.clone())
        {
            return;
        }
        self.rp_seq += 1;
        let seq = self.rp_seq;
        cx.notify();
        let backend = Arc::clone(&self.backend);
        let key_done = filename.clone();
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(
                cx,
                async move { backend.remove_resource_pack(filename).await },
            )
            .await;
            let _ = this.update(cx, |this, cx| {
                this.actions.finish_rp_remove(&key_done);
                match res {
                    Ok(Ok(listing)) => {
                        if this.rp_seq == seq {
                            this.resource_packs = listing;
                            this.invalidate_storage_report();
                            this.push_toast("Resource pack removed.", ToastKind::Info, cx);
                        } else if this.rp_seq > seq
                            && this.actions.pending_rp_removals.is_empty()
                            && this.actions.pending_rp_toggles.is_empty()
                            && !this.actions.adding_resource_packs
                        {
                            this.refresh_content_after_sync(cx);
                        }
                    }
                    Ok(Err(e)) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn copy_all_logs(&mut self, cx: &mut Context<Self>) {
        if self.all_logs.is_empty() || self.actions.logs_copied {
            return;
        }
        let mut out = String::new();
        for entry in self.all_logs.iter() {
            let _ = writeln!(out, "[{}] {}", entry.timestamp, entry.message);
        }
        cx.write_clipboard(ClipboardKind::Standard, ClipboardItem::new_string(out));
        self.actions.logs_copied = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.actions.logs_copied = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn clear_logs(&mut self, cx: &mut Context<Self>) {
        if self.all_logs.is_empty() && self.dropped_logs == 0 {
            return;
        }
        self.all_logs = Arc::new(Vec::new());
        self.console_filtered_indices.clear();
        self.dropped_logs = 0;
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |_, cx| {
            let _ = Tokio::spawn(cx, async move { backend.clear_logs().await }).await;
        })
        .detach();
    }

    pub fn invalidate_storage_report(&mut self) {
        self.storage_scan_seq += 1;
        self.storage_report = None;
        self.storage_error = None;
        self.storage_scanning = false;
    }

    pub fn refresh_storage_report(&mut self, cx: &mut Context<Self>) {
        self.storage_scan_seq += 1;
        let seq = self.storage_scan_seq;
        self.storage_scanning = true;
        self.storage_error = None;
        cx.notify();

        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.scan_game_dir_storage().await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.storage_scan_seq != seq {
                    return;
                }
                this.storage_scanning = false;
                match res {
                    Ok(Ok(report)) => {
                        this.storage_report = Some(report);
                        this.storage_error = None;
                    }
                    Ok(Err(e)) => {
                        this.storage_error = Some(format_friendly_error(&e.to_string()));
                    }
                    Err(e) => {
                        this.storage_error = Some(format_friendly_error(&e.to_string()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_game_subfolder(&mut self, folder_name: String, cx: &mut Context<Self>) {
        let key = open_subfolder_key(&folder_name);
        if !self.actions.try_begin_open(key.clone()) {
            return;
        }
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let res = Tokio::spawn(
                cx,
                async move { backend.open_game_subfolder(folder_name).await },
            )
            .await;
            if let Some(remaining) = Duration::from_millis(800).checked_sub(started.elapsed()) {
                cx.background_executor().timer(remaining).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.actions.finish_open(&key);
                match res {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_known_location(&mut self, loc: KnownLocationId, cx: &mut Context<Self>) {
        let key = open_location_key(loc).to_string();
        if !self.actions.try_begin_open(key.clone()) {
            return;
        }
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let res = Tokio::spawn(cx, async move { backend.open_location(loc).await }).await;
            if let Some(remaining) = Duration::from_millis(800).checked_sub(started.elapsed()) {
                cx.background_executor().timer(remaining).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.actions.finish_open(&key);
                match res {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_external_url(&mut self, url: impl Into<String>, cx: &mut Context<Self>) {
        let url = url.into();
        if !crate::utils::is_allowed_external_url(&url) {
            self.push_toast("Blocked unapproved external URL.", ToastKind::Error, cx);
            return;
        }
        let key = open_url_key(&url);
        if !self.actions.try_begin_open(key.clone()) {
            return;
        }
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let res = Tokio::spawn(cx, async move { backend.open_external_url(url).await }).await;
            if let Some(remaining) = Duration::from_millis(800).checked_sub(started.elapsed()) {
                cx.background_executor().timer(remaining).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.actions.finish_open(&key);
                match res {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_store_listing(&mut self, cx: &mut Context<Self>) {
        let key = "store-listing".to_string();
        if !self.actions.try_begin_open(key.clone()) {
            return;
        }
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let res = Tokio::spawn(cx, async move { backend.open_store_listing().await }).await;
            if let Some(remaining) = Duration::from_millis(800).checked_sub(started.elapsed()) {
                cx.background_executor().timer(remaining).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.actions.finish_open(&key);
                match res {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn prompt_initial_directory(&mut self, cx: &mut Context<Self>) {
        if self.actions.picking_initial_dir || self.actions.confirming_initial_dir {
            return;
        }
        self.actions.picking_initial_dir = true;
        cx.notify();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose where to install Minecraft".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = receiver.await;
            let picked = match paths {
                Ok(Ok(Some(paths))) => paths
                    .into_iter()
                    .next()
                    .and_then(|p| p.to_str().map(str::to_string)),
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                this.actions.picking_initial_dir = false;
                if let Some(p) = picked {
                    this.initial_dir_input
                        .update(cx, |inp, cx| inp.set_value(p.clone(), cx));
                    this.active_modal = Some(ActiveModal::InitialDir {
                        target: p,
                        validation_error: None,
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn confirm_initial_directory(&mut self, cx: &mut Context<Self>) {
        if self.actions.confirming_initial_dir || self.actions.picking_initial_dir {
            return;
        }
        self.actions.confirming_initial_dir = true;
        cx.notify();
        let target = self.initial_dir_input.read(cx).value().trim().to_string();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let check_target = target.clone();
            let v = Tokio::spawn(
                cx,
                async move { backend.validate_directory(check_target).await },
            )
            .await;
            match v {
                Ok(Ok(res)) if res.valid => {
                    let backend2 = this.read_with(cx, |a, _| Arc::clone(&a.backend)).ok();
                    if let Some(backend2) = backend2 {
                        let set_target = target.clone();
                        let set_res = Tokio::spawn(cx, async move {
                            backend2.configure_initial_directory(set_target).await
                        })
                        .await;
                        let _ = this.update(cx, |this, cx| {
                            this.actions.confirming_initial_dir = false;
                            match set_res {
                                Ok(Ok(updated)) => {
                                    this.settings = updated;
                                    this.directory_status.game_dir = this.settings.game_dir.clone();
                                    this.directory_status.is_configured = true;
                                    this.active_modal = None;
                                    this.invalidate_storage_report();
                                }
                                Ok(Err(e)) => {
                                    let msg = format_friendly_error(&e.to_string());
                                    this.active_modal = Some(ActiveModal::InitialDir {
                                        target,
                                        validation_error: Some(msg.clone()),
                                    });
                                    this.push_toast(msg, ToastKind::Error, cx);
                                }
                                Err(e) => {
                                    let msg = format_friendly_error(&e.to_string());
                                    this.active_modal = Some(ActiveModal::InitialDir {
                                        target,
                                        validation_error: Some(msg.clone()),
                                    });
                                    this.push_toast(msg, ToastKind::Error, cx);
                                }
                            }
                            cx.notify();
                        });
                    } else {
                        let _ = this.update(cx, |this, cx| {
                            this.actions.confirming_initial_dir = false;
                            cx.notify();
                        });
                    }
                }
                Ok(Ok(res)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.actions.confirming_initial_dir = false;
                        this.active_modal = Some(ActiveModal::InitialDir {
                            target,
                            validation_error: res.reason,
                        });
                        cx.notify();
                    });
                }
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.actions.confirming_initial_dir = false;
                        let msg = format_friendly_error(&e.to_string());
                        this.active_modal = Some(ActiveModal::InitialDir {
                            target,
                            validation_error: Some(msg.clone()),
                        });
                        this.push_toast(msg, ToastKind::Error, cx);
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        this.actions.confirming_initial_dir = false;
                        let msg = format_friendly_error(&e.to_string());
                        this.active_modal = Some(ActiveModal::InitialDir {
                            target,
                            validation_error: Some(msg.clone()),
                        });
                        this.push_toast(msg, ToastKind::Error, cx);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub fn prompt_move_directory(&mut self, cx: &mut Context<Self>) {
        if self
            .actions
            .is_global_mutation_busy(self.game_running, self.is_operation_busy)
            || self.actions.picking_move_dir
            || self.active_modal.is_some()
        {
            return;
        }
        self.actions.picking_move_dir = true;
        cx.notify();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose new Lampas game folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = receiver.await;
            let picked = match paths {
                Ok(Ok(Some(paths))) => paths
                    .into_iter()
                    .next()
                    .and_then(|p| p.to_str().map(str::to_string)),
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                this.actions.picking_move_dir = false;
                if let Some(p) = picked {
                    this.active_modal = Some(ActiveModal::MoveDir {
                        target: p,
                        progress: None,
                        error: None,
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn confirm_move_directory(&mut self, target: String, cx: &mut Context<Self>) {
        if self
            .actions
            .is_global_mutation_busy(self.game_running, self.is_operation_busy)
        {
            return;
        }
        self.actions.moving_dir = true;
        let backend = Arc::clone(&self.backend);
        self.active_modal = Some(ActiveModal::MoveDir {
            target: target.clone(),
            progress: Some(DirectoryMoveProgress {
                phase: DirectoryMovePhase::Preparing,
                files_completed: 0,
                total_files: 0,
                bytes_completed: 0,
                total_bytes: 0,
                current_file: None,
                percent: 0.0,
            }),
            error: None,
        });
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.move_directory(target).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.actions.moving_dir = false;
                match res {
                    Ok(Ok(r)) if r.success => {
                        this.settings.game_dir = r.game_dir.clone();
                        this.directory_status.game_dir = r.game_dir;
                        this.active_modal = None;
                        this.invalidate_storage_report();
                        this.push_toast("Game folder moved.", ToastKind::Success, cx);
                    }
                    Ok(Ok(r)) => {
                        this.active_modal = Some(ActiveModal::MoveDir {
                            target: r.game_dir,
                            progress: None,
                            error: r.error,
                        });
                    }
                    Ok(Err(e)) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                        this.active_modal = None;
                    }
                    Err(e) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                        this.active_modal = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_remove_files_modal(&mut self, cx: &mut Context<Self>) {
        if self
            .actions
            .is_global_mutation_busy(self.game_running, self.is_operation_busy)
            || self.active_modal.is_some()
        {
            return;
        }
        self.actions.planning_remove_files = true;
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.plan_remove_game_files().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.actions.planning_remove_files = false;
                match res {
                    Ok(Ok(plan)) => {
                        this.active_modal = Some(ActiveModal::RemoveFilesConfirm {
                            plan,
                            reset_settings: false,
                        });
                    }
                    Ok(Err(e)) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn confirm_remove_game_files(&mut self, reset_settings: bool, cx: &mut Context<Self>) {
        if self.actions.removing_files
            || self
                .actions
                .is_global_mutation_busy(self.game_running, self.is_operation_busy)
            || !matches!(
                self.active_modal,
                Some(ActiveModal::RemoveFilesConfirm { .. })
            )
        {
            return;
        }
        self.actions.removing_files = true;
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move {
                backend.remove_game_files(reset_settings).await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.actions.removing_files = false;
                this.active_modal = None;
                match res {
                    Ok(Ok(r)) => {
                        if r.settings_reset {
                            this.user = None;
                            this.avatar_image = None;
                            this.settings_seq = 0;
                            this.mods_seq = 0;
                            this.rp_seq = 0;
                            this.shaders_seq = 0;
                            this.invalidate_storage_report();
                            this.load_initial_snapshot(cx);
                        } else {
                            this.refresh_content_after_sync(cx);
                        }
                        if !r.failed_entries.is_empty() {
                            this.push_toast(
                                format!(
                                    "Removed {} entries ({} failed).",
                                    r.removed_entries,
                                    r.failed_entries.len()
                                ),
                                ToastKind::Error,
                                cx,
                            );
                        } else {
                            this.push_toast(
                                format!("Removed {} entries.", r.removed_entries),
                                ToastKind::Success,
                                cx,
                            );
                        }
                        if let Some(warn) = r.sign_out_warning {
                            this.push_toast(warn, ToastKind::Info, cx);
                        }
                    }
                    Ok(Err(e)) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                    Err(e) => {
                        this.push_toast(
                            format_friendly_error(&e.to_string()),
                            ToastKind::Error,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_diagnostics_modal(&mut self, cx: &mut Context<Self>) {
        if self.active_modal.is_some() {
            return;
        }
        self.actions.diagnostics_id_copied = false;
        self.active_modal = Some(ActiveModal::Diagnostics {
            consent_checked: false,
            upload_result: None,
            error: None,
        });
        cx.notify();
    }

    pub fn close_diagnostics_modal(&mut self, cx: &mut Context<Self>) {
        if self.actions.is_diagnostics_busy() {
            return;
        }
        if matches!(self.active_modal, Some(ActiveModal::Diagnostics { .. })) {
            self.actions.diagnostics_id_copied = false;
            self.active_modal = None;
            cx.notify();
        }
    }

    pub fn toggle_diagnostics_consent(&mut self, cx: &mut Context<Self>) {
        if self.actions.is_diagnostics_busy() {
            return;
        }
        if let Some(ActiveModal::Diagnostics {
            consent_checked, ..
        }) = &mut self.active_modal
        {
            *consent_checked = !*consent_checked;
            cx.notify();
        }
    }

    pub fn copy_diagnostic_reference_id(&mut self, id: String, cx: &mut Context<Self>) {
        cx.write_clipboard(ClipboardKind::Standard, ClipboardItem::new_string(id));
        self.actions.diagnostics_id_copied = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1800))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.actions.diagnostics_id_copied = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn upload_diagnostic_bundle(&mut self, cx: &mut Context<Self>) {
        let consent_ok = matches!(
            self.active_modal,
            Some(ActiveModal::Diagnostics {
                consent_checked: true,
                upload_result: None,
                ..
            })
        );
        if !consent_ok || self.user.is_none() {
            return;
        }
        if !self.actions.try_begin_diagnostics_upload() {
            return;
        }
        if let Some(ActiveModal::Diagnostics { error, .. }) = &mut self.active_modal {
            *error = None;
        }
        cx.notify();

        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res =
                Tokio::spawn(cx, async move { backend.upload_diagnostic_bundle().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.actions.finish_diagnostics_upload();
                match res {
                    Ok(Ok(uploaded)) => {
                        cx.write_clipboard(
                            ClipboardKind::Standard,
                            ClipboardItem::new_string(uploaded.id.clone()),
                        );
                        if let Some(ActiveModal::Diagnostics {
                            upload_result,
                            error,
                            ..
                        }) = &mut this.active_modal
                        {
                            *upload_result = Some(uploaded);
                            *error = None;
                        }
                    }
                    Ok(Err(e)) => {
                        let msg = sanitize_ui_error(&e.to_string());
                        if let Some(ActiveModal::Diagnostics { error, .. }) = &mut this.active_modal
                        {
                            *error = Some(msg);
                        }
                    }
                    Err(e) => {
                        let msg = sanitize_ui_error(&e.to_string());
                        if let Some(ActiveModal::Diagnostics { error, .. }) = &mut this.active_modal
                        {
                            *error = Some(msg);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn export_diagnostic_bundle(&mut self, cx: &mut Context<Self>) {
        if !self.actions.try_begin_diagnostics_export() {
            return;
        }
        if let Some(ActiveModal::Diagnostics { error, .. }) = &mut self.active_modal {
            *error = None;
        }
        cx.notify();

        let save_dir = default_diagnostics_save_dir(&self.settings.game_dir);
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let suggested_name = format!(
            "lampas-diagnostics-{}.zip",
            format_utc_filename_timestamp(now_secs)
        );

        let receiver = cx.prompt_for_new_path(&save_dir, Some(&suggested_name));
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let picked = receiver.await;
            let dest_path = match picked {
                Ok(Ok(Some(mut path))) => {
                    if path.extension().is_none() {
                        path.set_extension("zip");
                    }
                    path
                }
                Ok(Ok(None)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.actions.finish_diagnostics_export();
                        cx.notify();
                    });
                    return;
                }
                Ok(Err(e)) => {
                    let msg = sanitize_ui_error(&e.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.actions.finish_diagnostics_export();
                        if let Some(ActiveModal::Diagnostics { error, .. }) = &mut this.active_modal
                        {
                            *error = Some(msg);
                        }
                        cx.notify();
                    });
                    return;
                }
                Err(e) => {
                    let msg = sanitize_ui_error(&e.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.actions.finish_diagnostics_export();
                        if let Some(ActiveModal::Diagnostics { error, .. }) = &mut this.active_modal
                        {
                            *error = Some(msg);
                        }
                        cx.notify();
                    });
                    return;
                }
            };

            let res = Tokio::spawn(cx, async move {
                backend.export_diagnostic_bundle(dest_path).await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.actions.finish_diagnostics_export();
                match res {
                    Ok(Ok(exported)) => {
                        if let Some(ActiveModal::Diagnostics { error, .. }) = &mut this.active_modal
                        {
                            *error = None;
                        }
                        this.push_toast(
                            format!("Diagnostics saved to {}", exported.path),
                            ToastKind::Success,
                            cx,
                        );
                    }
                    Ok(Err(e)) => {
                        let msg = sanitize_ui_error(&e.to_string());
                        if let Some(ActiveModal::Diagnostics { error, .. }) = &mut this.active_modal
                        {
                            *error = Some(msg);
                        }
                    }
                    Err(e) => {
                        let msg = sanitize_ui_error(&e.to_string());
                        if let Some(ActiveModal::Diagnostics { error, .. }) = &mut this.active_modal
                        {
                            *error = Some(msg);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn maybe_run_benchmark(&mut self, cx: &mut Context<Self>) {
        if self.benchmark_started {
            return;
        }
        let Some(cfg) = self.benchmark.clone() else {
            return;
        };
        if self.all_logs.is_empty() || self.mod_catalog.is_empty() {
            return;
        }
        self.benchmark_started = true;

        cx.spawn(async move |this, cx| {
            let sequence = [
                (ActiveView::Play, "gpui_maraha_play.png"),
                (ActiveView::Mods, "gpui_maraha_mods.png"),
                (ActiveView::ResourcePacks, "gpui_maraha_resource_packs.png"),
                (ActiveView::Console, "gpui_maraha_console.png"),
                (ActiveView::Settings, "gpui_maraha_settings.png"),
            ];

            let mut screenshots = Vec::new();
            for (view, filename) in sequence {
                let _ = this.update(cx, |this, cx| {
                    this.active_view = view;
                    if view == ActiveView::Console && this.autoscroll && !this.all_logs.is_empty() {
                        let last = this.all_logs.len().saturating_sub(1);
                        this.console_scroll_handle
                            .scroll_to_item(last, gpui::ScrollStrategy::Bottom);
                    }
                    cx.notify();
                });
                cx.background_executor()
                    .timer(Duration::from_millis(260))
                    .await;
                let out_path = cfg.screenshot_dir.join(filename);
                let dims = win_metrics::capture_process_window_png(&out_path).ok();
                screenshots.push((out_path.display().to_string(), dims));
            }

            let _ = this.update(cx, |this, cx| {
                this.refresh_storage_report(cx);
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            let _ = this.update(cx, |this, cx| {
                let max_y = f32::from(this.settings_scroll_handle.max_offset().y);
                let target_y = (max_y * 0.55).clamp(0.0, max_y.max(0.0));
                this.settings_scroll_handle
                    .set_offset(gpui::point(gpui::px(0.0), gpui::px(-target_y)));
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            let storage_path = cfg.screenshot_dir.join("gpui_maraha_settings_storage.png");
            let storage_dims = win_metrics::capture_process_window_png(&storage_path).ok();
            screenshots.push((storage_path.display().to_string(), storage_dims));

            let _ = this.update(cx, |this, cx| {
                this.settings_scroll_handle.scroll_to_bottom();
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            let bottom_path = cfg.screenshot_dir.join("gpui_maraha_settings_bottom.png");
            let bottom_dims = win_metrics::capture_process_window_png(&bottom_path).ok();
            screenshots.push((bottom_path.display().to_string(), bottom_dims));

            let _ = this.update(cx, |this, cx| {
                this.active_view = ActiveView::Play;
                this.game_running = true;
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let running_path = cfg.screenshot_dir.join("gpui_maraha_play_running.png");
            let running_dims = win_metrics::capture_process_window_png(&running_path).ok();
            screenshots.push((running_path.display().to_string(), running_dims));
            let _ = this.update(cx, |this, cx| {
                this.game_running = false;
                this.sync_progress = lampas_launcher_core::types::SyncProgress {
                    status: lampas_launcher_core::types::SyncStatus::Downloading,
                    message: "Downloading mods…".into(),
                    current_file: None,
                    files_completed: 4,
                    total_files: 12,
                    percent: 35.0,
                    bytes_downloaded: 42 * 1024 * 1024,
                    total_bytes: 120 * 1024 * 1024,
                };
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let syncing_path = cfg.screenshot_dir.join("gpui_maraha_play_syncing.png");
            let syncing_dims = win_metrics::capture_process_window_png(&syncing_path).ok();
            screenshots.push((syncing_path.display().to_string(), syncing_dims));
            let _ = this.update(cx, |this, cx| {
                this.sync_progress = lampas_launcher_core::types::SyncProgress {
                    status: lampas_launcher_core::types::SyncStatus::Idle,
                    message: "Ready to play".into(),
                    current_file: None,
                    files_completed: 0,
                    total_files: 0,
                    percent: 0.0,
                    bytes_downloaded: 0,
                    total_bytes: 0,
                };
                cx.notify();
            });

            let memory = win_metrics::sample_process_memory().ok();
            let _ = this.update(cx, |this, cx| {
                let report = SmokeBenchmarkReport {
                    gpui_version: "0.3.0",
                    renderer: if cfg!(windows) { "D3D11" } else { "wgpu" },
                    time_to_first_frame_ms: this.first_frame_ms.unwrap_or(0.0),
                    views_rendered: vec!["Play", "Mods", "ResourcePacks", "Console", "Settings"],
                    console_total_lines: this.all_logs.len(),
                    console_filtered_lines: this.all_logs.len(),
                    mod_count: this.mod_catalog.len(),
                    resource_pack_count: this.resource_packs.packs.len(),
                    fonts: this.fonts.clone(),
                    memory,
                    screenshots,
                };
                if let Some(parent) = cfg.report_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Ok(json) = serde_json::to_string_pretty(&report) {
                    let _ = std::fs::write(&cfg.report_path, json);
                }
                cx.quit();
            });
        })
        .detach();
    }
}

fn default_diagnostics_save_dir(game_dir: &str) -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    if let Some(home_dir) = home {
        let desktop = home_dir.join("Desktop");
        if desktop.is_dir() {
            return desktop;
        }
        let downloads = home_dir.join("Downloads");
        if downloads.is_dir() {
            return downloads;
        }
        if home_dir.is_dir() {
            return home_dir;
        }
    }
    let fallback = PathBuf::from(game_dir);
    if fallback.is_dir() {
        return fallback;
    }
    PathBuf::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_entry(
        id: &str,
        source: ModSource,
        kind: Option<ModKind>,
        can_disable: bool,
        enabled: bool,
        categories: Option<Vec<&str>>,
    ) -> ModCatalogEntry {
        ModCatalogEntry {
            id: id.to_string(),
            name: Some(id.to_string()),
            filename: Some(format!("{id}.jar")),
            description: None,
            side: if can_disable || source == ModSource::Custom {
                ModSide::Client
            } else {
                ModSide::Both
            },
            categories: categories.map(|v| v.into_iter().map(String::from).collect()),
            source,
            kind,
            enabled,
            can_disable,
            size: Some(1024),
            icon_url: None,
            source_url: None,
        }
    }

    #[test]
    fn mods_filter_matches_optional_required_disabled_and_excludes_custom_shaders_from_required() {
        let opt_on = make_entry(
            "emf",
            ModSource::Official,
            Some(ModKind::Mod),
            true,
            true,
            Some(vec!["Decoration"]),
        );
        let opt_off = make_entry(
            "iris",
            ModSource::Official,
            Some(ModKind::Mod),
            true,
            false,
            Some(vec!["Optimization"]),
        );
        let req_official = make_entry(
            "alina",
            ModSource::Official,
            Some(ModKind::Mod),
            false,
            true,
            Some(vec!["Adventure"]),
        );
        let custom_mod = make_entry(
            "custom:my-mod.jar",
            ModSource::Custom,
            Some(ModKind::Mod),
            true,
            true,
            None,
        );
        let custom_mod_off = make_entry(
            "custom:off-mod.jar",
            ModSource::Custom,
            Some(ModKind::Mod),
            true,
            false,
            None,
        );
        let custom_shader = make_entry(
            "shader:Complementary.zip",
            ModSource::Custom,
            Some(ModKind::Shaderpack),
            false,
            true,
            None,
        );

        assert!(ModsFilter::Optional.matches(&opt_on));
        assert!(ModsFilter::Optional.matches(&opt_off));
        assert!(!ModsFilter::Optional.matches(&req_official));
        assert!(!ModsFilter::Optional.matches(&custom_mod));
        assert!(!ModsFilter::Optional.matches(&custom_shader));

        assert!(ModsFilter::Required.matches(&req_official));
        assert!(!ModsFilter::Required.matches(&opt_on));
        assert!(!ModsFilter::Required.matches(&opt_off));
        assert!(!ModsFilter::Required.matches(&custom_mod));
        assert!(!ModsFilter::Required.matches(&custom_shader));

        assert!(!ModsFilter::Disabled.matches(&opt_on));
        assert!(ModsFilter::Disabled.matches(&opt_off));
        assert!(!ModsFilter::Disabled.matches(&req_official));
        assert!(ModsFilter::Disabled.matches(&custom_mod_off));

        assert!(ModsFilter::MyMods.matches(&custom_mod));
        assert!(!ModsFilter::MyMods.matches(&opt_on));

        assert!(ModsFilter::Category("decoration").matches(&opt_on));
        assert!(!ModsFilter::Category("decoration").matches(&req_official));
    }
}
