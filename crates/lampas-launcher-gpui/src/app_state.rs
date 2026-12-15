use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext, ClipboardItem, Context, Entity, Image, PathPromptOptions, ScrollHandle,
    Subscription, Task, UniformListScrollHandle,
};
use lampas_launcher_core::types::*;

use crate::backend_bridge::LauncherBackend;
use crate::fonts::FontCheckResult;
use crate::gpui_tokio::Tokio;
use crate::utils::format_friendly_error;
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
    pub signing_in: bool,
    pub stopping_game: bool,
    pub launch_error: Option<String>,
    pub launch_error_can_repair: bool,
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

    // Console view state
    pub all_logs: Arc<Vec<GameLogEntry>>,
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
            signing_in: false,
            stopping_game: false,
            launch_error: None,
            launch_error_can_repair: false,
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
            all_logs: Arc::new(Vec::new()),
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

    fn start_live_pollers(&self, cx: &mut Context<Self>) {
        let backend_live = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let backend = Arc::clone(&backend_live);
                let res = Tokio::spawn(cx, async move { backend.poll_live_state().await }).await;
                if let Ok(Ok(snap)) = res {
                    let ok = this.update(cx, |this, cx| {
                        let log_len_changed = this.all_logs.len() != snap.logs.len();
                        let sync_changed = this.sync_progress != snap.sync_progress;
                        let run_changed = this.game_running != snap.game_running;
                        if run_changed && !snap.game_running {
                            this.stopping_game = false;
                        }
                        if let Some(ActiveModal::MoveDir { progress, .. }) = &mut this.active_modal
                            && let Some(mp) = snap.move_progress
                        {
                            *progress = Some(mp);
                            cx.notify();
                        }
                        if log_len_changed
                            || sync_changed
                            || run_changed
                            || this.is_operation_busy != snap.is_operation_busy
                        {
                            this.sync_progress = snap.sync_progress;
                            this.all_logs = Arc::new(snap.logs);
                            this.dropped_logs = snap.dropped_logs;
                            this.game_running = snap.game_running;
                            this.is_operation_busy = snap.is_operation_busy;
                            if this.autoscroll && log_len_changed && !this.all_logs.is_empty() {
                                let last = this.all_logs.len().saturating_sub(1);
                                this.console_scroll_handle
                                    .scroll_to_item(last, gpui::ScrollStrategy::Bottom);
                            }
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
    }

    pub fn schedule_mods_search_debounce(&mut self, query: String, cx: &mut Context<Self>) {
        self.mods_debounce_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.mods_search_query = query;
                cx.notify();
            });
        }));
    }

    pub fn load_initial_snapshot(&mut self, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.load_initial().await }).await;
            if let Ok(Ok(snap)) = res {
                let _ = this.update(cx, |this, cx| {
                    this.settings = snap.settings.clone();
                    this.directory_status = snap.directory_status.clone();
                    this.user = snap.user.clone();
                    this.auth_status = snap.auth_status;
                    this.server_status = snap.server_status;
                    this.update_info = snap.update_info;
                    this.installed_runtime = snap.installed_runtime;
                    this.mod_catalog = snap.mod_catalog;
                    this.custom_shaders = snap.custom_shaders;
                    this.resource_packs = snap.resource_packs;
                    this.sync_progress = snap.sync_progress;
                    this.all_logs = Arc::new(snap.logs);
                    this.dropped_logs = snap.dropped_logs;
                    this.game_running = snap.game_running;

                    let portal_url = snap.settings.portal_url.clone();
                    let java_args = snap.settings.java_args.clone().unwrap_or_default();
                    let default_dir = snap.directory_status.default_game_dir.clone();
                    let ram = snap.settings.allocated_ram_gb.round() as i32;
                    this.ram_slider.update(cx, |s, cx| s.set_value(ram, cx));
                    this.portal_url_input
                        .update(cx, |inp, cx| inp.set_value(portal_url, cx));
                    this.java_args_input
                        .update(cx, |inp, cx| inp.set_value(java_args, cx));
                    this.initial_dir_input
                        .update(cx, |inp, cx| inp.set_value(default_dir.clone(), cx));

                    if this.benchmark.is_none() && !snap.directory_status.is_configured {
                        this.active_modal = Some(ActiveModal::InitialDir {
                            target: default_dir,
                            validation_error: None,
                        });
                    }

                    if this.settings.external_images {
                        if this.user.is_some() {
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
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.get_avatar_image().await }).await;
            if let Ok(Ok(Some(img))) = res {
                let _ = this.update(cx, |this, cx| {
                    this.avatar_image = Some(img);
                    cx.notify();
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

    pub fn filtered_mods(&self) -> Vec<&ModCatalogEntry> {
        let q = self.mods_search_query.trim().to_lowercase();
        self.mod_catalog
            .iter()
            .filter(|m| {
                let matches_filter = match self.mods_filter {
                    ModsFilter::All => true,
                    ModsFilter::MyMods => m.source == ModSource::Custom,
                    ModsFilter::Shaders => false,
                    ModsFilter::Optional => m.can_disable && m.source == ModSource::Official,
                    ModsFilter::Disabled => !m.enabled,
                    ModsFilter::Required => !m.can_disable,
                    ModsFilter::Category(cat) => m
                        .categories
                        .as_ref()
                        .map(|cats| cats.iter().any(|c| c.eq_ignore_ascii_case(cat)))
                        .unwrap_or(false),
                };
                if !matches_filter {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                let in_name = m.name.as_deref().unwrap_or("").to_lowercase().contains(&q);
                let in_id = m.id.to_lowercase().contains(&q);
                let in_file = m
                    .filename
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&q);
                let in_desc = m
                    .description
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&q);
                let in_cat = m
                    .categories
                    .as_ref()
                    .map(|cats| cats.iter().any(|c| c.to_lowercase().contains(&q)))
                    .unwrap_or(false);
                in_name || in_id || in_file || in_desc || in_cat
            })
            .collect()
    }

    pub fn trigger_launch(&mut self, force_repair: bool, cx: &mut Context<Self>) {
        if self.user.is_none() {
            self.trigger_sign_in(cx);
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
                "Checking every game file…".into()
            } else {
                "Checking for pack updates…".into()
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
            let res =
                Tokio::spawn(cx, async move { backend.launch_game(force_repair).await }).await;
            let _ = this.update(cx, |this, cx| {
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
        let backend = Arc::clone(&self.backend);
        self.stopping_game = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let _ = Tokio::spawn(cx, async move { backend.stop_game().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.game_running = false;
                this.stopping_game = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_sync_check(&mut self, force_repair: bool, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        self.launch_error = None;
        self.launch_error_can_repair = false;
        self.sync_progress.status = if force_repair {
            SyncStatus::Repairing
        } else {
            SyncStatus::Checking
        };
        self.sync_progress.message = if force_repair {
            "Repairing game files…".into()
        } else {
            "Checking files…".into()
        };
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.start_sync(force_repair).await }).await;
            let _ = this.update(cx, |this, cx| {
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
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.refresh_local_content().await }).await;
            if let Ok(Ok((runtime, mods, packs))) = res {
                let _ = this.update(cx, |this, cx| {
                    this.installed_runtime = runtime;
                    this.mod_catalog = mods;
                    this.resource_packs = packs;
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
        if self.signing_in {
            return;
        }
        self.signing_in = true;
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.sign_in().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.signing_in = false;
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
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let _ = Tokio::spawn(cx, async move { backend.sign_out().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.user = None;
                this.avatar_image = None;
                this.push_toast("Signed out.", ToastKind::Info, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn apply_settings_patch(&mut self, patch: UpdateSettingsDto, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.update_settings(patch).await }).await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(Ok(updated)) => {
                        let ext = updated.external_images;
                        let ram = updated.allocated_ram_gb.round() as i32;
                        this.settings = updated;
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

    pub fn toggle_mod(&mut self, id_or_filename: String, enabled: bool, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move {
                backend.toggle_mod(id_or_filename, enabled).await
            })
            .await;
            if let Ok(Ok(catalog)) = res {
                let _ = this.update(cx, |this, cx| {
                    this.mod_catalog = catalog;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn add_mod_paths(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        let is_shaders = self.mods_filter == ModsFilter::Shaders;
        cx.spawn(async move |this, cx| {
            if is_shaders {
                let res =
                    Tokio::spawn(cx, async move { backend.add_custom_shaders(paths).await }).await;
                let _ = this.update(cx, |this, cx| {
                    match res {
                        Ok(Ok(shaders)) => {
                            this.custom_shaders = shaders;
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
                let res =
                    Tokio::spawn(cx, async move { backend.add_custom_mods(paths).await }).await;
                let _ = this.update(cx, |this, cx| {
                    match res {
                        Ok(Ok(catalog)) => {
                            this.mod_catalog = catalog;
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
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Select mod .jar or shader .zip files".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                let strs: Vec<String> = paths
                    .into_iter()
                    .filter_map(|p| p.to_str().map(str::to_string))
                    .collect();
                if !strs.is_empty() {
                    let _ = this.update(cx, |this, cx| {
                        this.add_mod_paths(strs, cx);
                    });
                }
            }
        })
        .detach();
    }

    pub fn remove_custom_mod(&mut self, filename: String, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res =
                Tokio::spawn(cx, async move { backend.remove_custom_mod(filename).await }).await;
            if let Ok(Ok(catalog)) = res {
                let _ = this.update(cx, |this, cx| {
                    this.mod_catalog = catalog;
                    this.push_toast("Mod removed.", ToastKind::Info, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn remove_custom_shader(&mut self, filename: String, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(
                cx,
                async move { backend.remove_custom_shader(filename).await },
            )
            .await;
            if let Ok(Ok(shaders)) = res {
                let _ = this.update(cx, |this, cx| {
                    this.custom_shaders = shaders;
                    this.push_toast("Shader pack removed.", ToastKind::Info, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn toggle_resource_pack(
        &mut self,
        filename: String,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move {
                backend.toggle_resource_pack(filename, enabled).await
            })
            .await;
            if let Ok(Ok(listing)) = res {
                let _ = this.update(cx, |this, cx| {
                    this.resource_packs = listing;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn add_resource_pack_paths(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res =
                Tokio::spawn(cx, async move { backend.add_resource_packs(paths).await }).await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(Ok(listing)) => {
                        this.resource_packs = listing;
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
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Select resource pack .zip files".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                let strs: Vec<String> = paths
                    .into_iter()
                    .filter_map(|p| p.to_str().map(str::to_string))
                    .collect();
                if !strs.is_empty() {
                    let _ = this.update(cx, |this, cx| {
                        this.add_resource_pack_paths(strs, cx);
                    });
                }
            }
        })
        .detach();
    }

    pub fn remove_resource_pack(&mut self, filename: String, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(
                cx,
                async move { backend.remove_resource_pack(filename).await },
            )
            .await;
            if let Ok(Ok(listing)) = res {
                let _ = this.update(cx, |this, cx| {
                    this.resource_packs = listing;
                    this.push_toast("Resource pack removed.", ToastKind::Info, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn copy_all_logs(&self, cx: &mut Context<Self>) {
        let mut out = String::new();
        for entry in self.all_logs.iter() {
            out.push_str(&format!("[{}] {}\n", entry.timestamp, entry.message));
        }
        cx.write_to_clipboard(ClipboardItem::new_string(out));
    }

    pub fn clear_logs(&mut self, cx: &mut Context<Self>) {
        self.all_logs = Arc::new(Vec::new());
        cx.notify();
    }

    pub fn open_known_location(&self, loc: KnownLocationId, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |_, cx| {
            let _ = Tokio::spawn(cx, async move { backend.open_location(loc).await }).await;
        })
        .detach();
    }

    pub fn open_external_url(&mut self, url: impl Into<String>, cx: &mut Context<Self>) {
        let url = url.into();
        if !crate::utils::is_allowed_external_url(&url) {
            self.push_toast("Blocked unapproved external URL.", ToastKind::Error, cx);
            return;
        }
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |_, cx| {
            let _ = Tokio::spawn(cx, async move { backend.open_external_url(url).await }).await;
        })
        .detach();
    }

    pub fn open_store_listing(&self, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |_, cx| {
            let _ = Tokio::spawn(cx, async move { backend.open_store_listing().await }).await;
        })
        .detach();
    }

    pub fn prompt_initial_directory(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose where to install Minecraft".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(p) = paths
                    .into_iter()
                    .next()
                    .and_then(|p| p.to_str().map(str::to_string))
            {
                let _ = this.update(cx, |this, cx| {
                    this.initial_dir_input
                        .update(cx, |inp, cx| inp.set_value(p.clone(), cx));
                    this.active_modal = Some(ActiveModal::InitialDir {
                        target: p,
                        validation_error: None,
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn confirm_initial_directory(&mut self, cx: &mut Context<Self>) {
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
                        let set_res = Tokio::spawn(cx, async move {
                            backend2.configure_initial_directory(target).await
                        })
                        .await;
                        let _ = this.update(cx, |this, cx| {
                            if let Ok(Ok(updated)) = set_res {
                                this.settings = updated;
                                this.directory_status.game_dir = this.settings.game_dir.clone();
                                this.directory_status.is_configured = true;
                                this.active_modal = None;
                            }
                            cx.notify();
                        });
                    }
                }
                Ok(Ok(res)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.active_modal = Some(ActiveModal::InitialDir {
                            target,
                            validation_error: res.reason,
                        });
                        cx.notify();
                    });
                }
                _ => {}
            }
        })
        .detach();
    }

    pub fn prompt_move_directory(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose new Lampas game folder".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(p) = paths
                    .into_iter()
                    .next()
                    .and_then(|p| p.to_str().map(str::to_string))
            {
                let _ = this.update(cx, |this, cx| {
                    this.active_modal = Some(ActiveModal::MoveDir {
                        target: p,
                        progress: None,
                        error: None,
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn confirm_move_directory(&mut self, target: String, cx: &mut Context<Self>) {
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
                match res {
                    Ok(Ok(r)) if r.success => {
                        this.settings.game_dir = r.game_dir.clone();
                        this.directory_status.game_dir = r.game_dir;
                        this.active_modal = None;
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
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.plan_remove_game_files().await }).await;
            let _ = this.update(cx, |this, cx| {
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
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move {
                backend.remove_game_files(reset_settings).await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.active_modal = None;
                match res {
                    Ok(Ok(r)) => {
                        if r.settings_reset {
                            this.user = None;
                            this.avatar_image = None;
                        }
                        this.push_toast(
                            format!("Removed {} entries.", r.removed_entries),
                            ToastKind::Success,
                            cx,
                        );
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
