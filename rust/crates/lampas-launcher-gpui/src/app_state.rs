use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext, ClipboardItem, Context, Entity, PathPromptOptions, Task, UniformListScrollHandle,
};
use lampas_launcher_core::types::*;

use crate::backend_bridge::LauncherBackend;
use crate::fonts::FontCheckResult;
use crate::gpui_tokio::Tokio;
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
pub enum ModsMode {
    Mods,
    Shaders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModsFilter {
    All,
    Optional,
    Required,
    Disabled,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFilter {
    All,
    Info,
    Warn,
    Error,
    Chat,
}

#[derive(Debug, Clone)]
pub enum ActiveModal {
    InitialDir {
        target: String,
        validation_error: Option<String>,
    },
    MoveDir {
        target: String,
        progress: Option<DirectoryMoveProgress>,
        error: Option<String>,
    },
    RemoveFilesConfirm,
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
    pub launch_error: Option<String>,
    pub launch_error_can_repair: bool,
    pub status_toast: Option<String>,

    // Mods view state
    pub mods_mode: ModsMode,
    pub mods_filter: ModsFilter,
    pub mods_category: Option<String>,
    pub mods_search_input: Entity<MarahaTextInput>,
    pub mods_search_query: String,
    pub mods_debounce_task: Option<Task<()>>,
    pub mods_scroll_handle: UniformListScrollHandle,

    // Console view state
    pub all_logs: Arc<Vec<GameLogEntry>>,
    pub dropped_logs: u64,
    pub filtered_log_indices: Vec<usize>,
    pub log_filter: LogFilter,
    pub autoscroll: bool,
    pub console_scroll_handle: UniformListScrollHandle,

    // Settings view inputs & errors
    pub portal_url_input: Entity<MarahaTextInput>,
    pub java_args_input: Entity<MarahaTextInput>,
    pub java_args_error: Option<String>,
    pub portal_toast: Option<String>,

    // Modals
    pub active_modal: Option<ActiveModal>,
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
        let mods_search_input = cx.new(|cx| {
            let view = cx.entity().clone();
            let _ = view;
            MarahaTextInput::new("Search mods by name, ID, or category...", cx)
        });
        let portal_url_input = cx.new(|cx| {
            MarahaTextInput::new("https://portal.lampas.town", cx)
                .with_value("https://portal.lampas.town")
        });
        let java_args_input = cx.new(|cx| {
            MarahaTextInput::new("-XX:+UseG1GC ...", cx)
                .with_value("-XX:+UseG1GC -XX:+ParallelRefProcEnabled")
        });

        let mut app = Self {
            started_at,
            first_frame_ms: None,
            backend: Arc::clone(&backend),
            active_view: initial_view,
            fonts,
            benchmark,
            benchmark_started: false,
            settings: RendererSettingsDto {
                portal_url: "https://portal.lampas.town".into(),
                selected_channel: SelectedChannel::Stable,
                allocated_ram_gb: 8.0,
                game_dir: r"C:\Users\markj\AppData\Roaming\.minecraft-lampas".into(),
                game_dir_configured: Some(true),
                java_path: None,
                java_args: None,
                disabled_client_mods: None,
                custom_client_mods: None,
                no_sync: Some(false),
                external_images: true,
                close_on_game_start: false,
                tray_on_game_start: false,
                minimize_to_tray: false,
                skip_auto_join: false,
            },
            directory_status: DirectoryStatus {
                game_dir: r"C:\Users\markj\AppData\Roaming\.minecraft-lampas".into(),
                is_configured: true,
                default_game_dir: r"C:\Users\markj\AppData\Roaming\.minecraft-lampas".into(),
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
            launch_error: None,
            launch_error_can_repair: false,
            status_toast: None,
            mods_mode: ModsMode::Mods,
            mods_filter: ModsFilter::All,
            mods_category: None,
            mods_search_input,
            mods_search_query: String::new(),
            mods_debounce_task: None,
            mods_scroll_handle: UniformListScrollHandle::new(),
            all_logs: Arc::new(Vec::new()),
            dropped_logs: 0,
            filtered_log_indices: Vec::new(),
            log_filter: LogFilter::All,
            autoscroll: true,
            console_scroll_handle: UniformListScrollHandle::new(),
            portal_url_input,
            java_args_input,
            java_args_error: None,
            portal_toast: None,
            active_modal: None,
        };

        // Wire 150ms debounced search on mods_search_input.
        let app_weak = cx.entity().downgrade();

        let search_entity = app.mods_search_input.clone();
        app.mods_search_input.update(cx, |input, cx| {
            let parent = cx.entity().downgrade();
            let _ = parent;
            let app_entity = app_weak.clone();
            *input = std::mem::replace(
                input,
                MarahaTextInput::new("Search mods by name, ID, or category...", cx),
            )
            .on_change(move |text, _window, cx| {
                let query = text.to_string();
                if let Some(app_entity) = app_entity.upgrade() {
                    let _ = app_entity.update(cx, |app, cx| {
                        app.schedule_mods_search_debounce(query.clone(), cx);
                    });
                }
            });
            let _ = search_entity;
        });

        app.load_initial_snapshot(cx);
        if app.benchmark.is_none() {
            app.start_live_polling(cx);
        }
        app
    }

    fn start_live_polling(&mut self, cx: &mut Context<Self>) {
        let backend_live = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let active = this
                    .read_with(cx, |app, _| {
                        !matches!(
                            app.sync_progress.status,
                            SyncStatus::Idle | SyncStatus::Complete | SyncStatus::Error
                        ) || app.game_running
                    })
                    .unwrap_or(false);
                if !active {
                    continue;
                }
                let b = Arc::clone(&backend_live);
                if let Ok(Ok(snap)) = Tokio::spawn(cx, async move { b.poll_live_state().await }).await {
                    let _ = this.update(cx, |app, cx| {
                        app.sync_progress = snap.sync_progress;
                        app.all_logs = Arc::new(snap.logs);
                        app.dropped_logs = snap.dropped_logs;
                        app.game_running = snap.game_running;
                        app.rebuild_log_filter();
                        cx.notify();
                    });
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
                let b = Arc::clone(&backend_srv);
                if let Ok(Ok(srv)) = Tokio::spawn(cx, async move { b.poll_server_status().await }).await {
                    let _ = this.update(cx, |app, cx| {
                        app.server_status = srv;
                        cx.notify();
                    });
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
                    this.directory_status = snap.directory_status;
                    this.user = snap.user;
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
                    if !snap.launch_readiness.ready {
                        this.launch_error = snap.launch_readiness.message;
                    }
                    let portal_url = snap.settings.portal_url.clone();
                    let java_args = snap.settings.java_args.clone().unwrap_or_default();
                    this.portal_url_input
                        .update(cx, |inp, cx| inp.set_value(portal_url, cx));
                    this.java_args_input
                        .update(cx, |inp, cx| inp.set_value(java_args, cx));
                    this.rebuild_log_filter();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn rebuild_log_filter(&mut self) {
        self.filtered_log_indices = self
            .all_logs
            .iter()
            .enumerate()
            .filter(|(_, entry)| match self.log_filter {
                LogFilter::All => true,
                LogFilter::Info => entry.level == GameLogLevel::Info,
                LogFilter::Warn => entry.level == GameLogLevel::Warn,
                LogFilter::Error => entry.level == GameLogLevel::Error,
                LogFilter::Chat => entry.level == GameLogLevel::Chat,
            })
            .map(|(idx, _)| idx)
            .collect();

        if self.autoscroll && !self.filtered_log_indices.is_empty() {
            let last = self.filtered_log_indices.len().saturating_sub(1);
            self.console_scroll_handle
                .scroll_to_item(last, gpui::ScrollStrategy::Bottom);
        }
    }

    pub fn filtered_mods(&self) -> Vec<&ModCatalogEntry> {
        let q = self.mods_search_query.trim().to_lowercase();
        self.mod_catalog
            .iter()
            .filter(|m| {
                let matches_filter = match self.mods_filter {
                    ModsFilter::All => true,
                    ModsFilter::Optional => m.can_disable && m.source == ModSource::Official,
                    ModsFilter::Required => !m.can_disable,
                    ModsFilter::Disabled => !m.enabled,
                    ModsFilter::Custom => m.source == ModSource::Custom,
                };
                if !matches_filter {
                    return false;
                }
                if let Some(cat) = &self.mods_category {
                    let has_cat = m
                        .categories
                        .as_ref()
                        .map(|cats| cats.iter().any(|c| c == cat))
                        .unwrap_or(false);
                    if !has_cat {
                        return false;
                    }
                }
                if q.is_empty() {
                    return true;
                }
                let in_name = m
                    .name
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&q);
                let in_id = m.id.to_lowercase().contains(&q);
                let in_file = m
                    .filename
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&q);
                let in_cat = m
                    .categories
                    .as_ref()
                    .map(|cats| cats.iter().any(|c| c.to_lowercase().contains(&q)))
                    .unwrap_or(false);
                in_name || in_id || in_file || in_cat
            })
            .collect()
    }

    pub fn all_mod_categories(&self) -> Vec<String> {
        let mut cats = Vec::new();
        for m in &self.mod_catalog {
            if let Some(list) = &m.categories {
                for c in list {
                    if !cats.contains(c) {
                        cats.push(c.clone());
                    }
                }
            }
        }
        cats.sort();
        cats
    }

    pub fn trigger_launch(&mut self, force_repair: bool, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        self.launch_error = None;
        self.launch_error_can_repair = false;
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.launch_game(force_repair).await }).await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(Ok(readiness)) if readiness.ready => {
                        this.game_running = true;
                        this.launch_error = None;
                    }
                    Ok(Ok(readiness)) => {
                        this.launch_error = readiness.message;
                        this.launch_error_can_repair = true;
                    }
                    Ok(Err(e)) => {
                        this.launch_error = Some(e.to_string());
                        this.launch_error_can_repair = true;
                    }
                    Err(e) => {
                        this.launch_error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_stop_game(&mut self, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let _ = Tokio::spawn(cx, async move { backend.stop_game().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.game_running = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_repair(&mut self, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        self.sync_progress.status = SyncStatus::Repairing;
        self.sync_progress.message = "Repairing game files...".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.start_sync(true).await }).await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Ok(r)) = res {
                    this.sync_progress.status = SyncStatus::Complete;
                    this.sync_progress.percent = 100.0;
                    this.sync_progress.message = r.message.unwrap_or_else(|| "Repair complete".into());
                    this.launch_error = None;
                    this.launch_error_can_repair = false;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_sign_in(&mut self, cx: &mut Context<Self>) {
        self.status_toast = Some("Complete sign-in in your browser...".into());
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.sign_in().await }).await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(Ok(Some(user))) => {
                        this.user = Some(user);
                        this.launch_error = None;
                        this.status_toast = Some("Signed in.".into());
                        this.load_initial_snapshot(cx);
                    }
                    Ok(Ok(None)) => {
                        this.status_toast = Some("Sign-in cancelled.".into());
                    }
                    Ok(Err(e)) => {
                        this.status_toast = Some(format!("Sign-in failed: {e}"));
                    }
                    Err(e) => {
                        this.status_toast = Some(format!("Sign-in failed: {e}"));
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
                cx.notify();
            });
        })
        .detach();
    }

    pub fn apply_settings_patch(&mut self, patch: UpdateSettingsDto, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.update_settings(patch).await }).await;
            if let Ok(Ok(updated)) = res {
                let _ = this.update(cx, |this, cx| {
                    this.settings = updated;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn toggle_mod(&mut self, id_or_filename: String, enabled: bool, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res =
                Tokio::spawn(cx, async move { backend.toggle_mod(id_or_filename, enabled).await })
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
        let is_shaders = self.mods_mode == ModsMode::Shaders;
        cx.spawn(async move |this, cx| {
            if is_shaders {
                let res =
                    Tokio::spawn(cx, async move { backend.add_custom_shaders(paths).await }).await;
                if let Ok(Ok(shaders)) = res {
                    let _ = this.update(cx, |this, cx| {
                        this.custom_shaders = shaders;
                        cx.notify();
                    });
                }
            } else {
                let res =
                    Tokio::spawn(cx, async move { backend.add_custom_mods(paths).await }).await;
                if let Ok(Ok(catalog)) = res {
                    let _ = this.update(cx, |this, cx| {
                        this.mod_catalog = catalog;
                        cx.notify();
                    });
                }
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
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn remove_custom_shader(&mut self, filename: String, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res =
                Tokio::spawn(cx, async move { backend.remove_custom_shader(filename).await })
                    .await;
            if let Ok(Ok(shaders)) = res {
                let _ = this.update(cx, |this, cx| {
                    this.custom_shaders = shaders;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn toggle_resource_pack(&mut self, filename: String, enabled: bool, cx: &mut Context<Self>) {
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
            if let Ok(Ok(listing)) = res {
                let _ = this.update(cx, |this, cx| {
                    this.resource_packs = listing;
                    cx.notify();
                });
            }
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
            let res =
                Tokio::spawn(cx, async move { backend.remove_resource_pack(filename).await }).await;
            if let Ok(Ok(listing)) = res {
                let _ = this.update(cx, |this, cx| {
                    this.resource_packs = listing;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn copy_filtered_logs(&self, cx: &mut Context<Self>) {
        let mut out = String::new();
        for &idx in &self.filtered_log_indices {
            if let Some(entry) = self.all_logs.get(idx) {
                out.push_str(&format!("[{}] {}\n", entry.timestamp, entry.message));
            }
        }
        cx.write_to_clipboard(ClipboardItem::new_string(out));
    }

    pub fn clear_logs(&mut self, cx: &mut Context<Self>) {
        self.all_logs = Arc::new(Vec::new());
        self.filtered_log_indices.clear();
        cx.notify();
    }

    pub fn open_known_location(&self, loc: KnownLocationId, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |_, cx| {
            let _ = Tokio::spawn(cx, async move { backend.open_location(loc).await }).await;
        })
        .detach();
    }

    pub fn prompt_java_executable(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select javaw.exe / java binary".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(p) = paths.into_iter().next().and_then(|p| p.to_str().map(str::to_string))
            {
                let _ = this.update(cx, |this, cx| {
                    this.apply_settings_patch(
                        UpdateSettingsDto {
                            java_path: Some(p),
                            ..Default::default()
                        },
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    pub fn prompt_move_directory(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose new Lampas game directory".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(p) = paths.into_iter().next().and_then(|p| p.to_str().map(str::to_string))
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
                phase: DirectoryMovePhase::Moving,
                files_completed: 64,
                total_files: 120,
                bytes_completed: 128 * 1024 * 1024,
                total_bytes: 256 * 1024 * 1024,
                current_file: Some("mods/lampas-yggdrasil.jar".into()),
                percent: 53.0,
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
                    }
                    Ok(Ok(r)) => {
                        this.active_modal = Some(ActiveModal::MoveDir {
                            target: r.game_dir,
                            progress: None,
                            error: r.error,
                        });
                    }
                    Ok(Err(e)) => {
                        this.status_toast = Some(e.to_string());
                        this.active_modal = None;
                    }
                    Err(e) => {
                        this.status_toast = Some(e.to_string());
                        this.active_modal = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn confirm_remove_game_files(&mut self, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = Tokio::spawn(cx, async move { backend.remove_game_files().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.active_modal = None;
                if let Ok(Ok(r)) = res {
                    this.status_toast = Some(format!(
                        "Removed {} entries ({:.1} MB freed)",
                        r.removed_entries,
                        (r.freed_bytes as f64) / (1024.0 * 1024.0)
                    ));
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
                    if view == ActiveView::Console {
                        this.rebuild_log_filter();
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

            let memory = win_metrics::sample_process_memory().ok();
            let _ = this.update(cx, |this, cx| {
                let report = SmokeBenchmarkReport {
                    gpui_version: "0.3.0",
                    renderer: if cfg!(windows) { "D3D11" } else { "wgpu" },
                    time_to_first_frame_ms: this.first_frame_ms.unwrap_or(0.0),
                    views_rendered: vec!["Play", "Mods", "ResourcePacks", "Console", "Settings"],
                    console_total_lines: this.all_logs.len(),
                    console_filtered_lines: this.filtered_log_indices.len(),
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
