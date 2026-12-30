use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use lampas_launcher_core::types::*;

use crate::assets::decode_gpui_image;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

#[derive(Debug, Clone)]
pub struct InitialSnapshot {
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
    pub logs: Vec<GameLogEntry>,
    pub log_seq: u64,
    pub dropped_logs: u64,
    pub game_running: bool,
    #[allow(dead_code)]
    pub launch_readiness: LaunchReadiness,
}

#[derive(Debug, Clone)]
pub struct LiveTickSnapshot {
    pub sync_progress: SyncProgress,
    pub move_progress: Option<DirectoryMoveProgress>,
    pub log_seq: u64,
    pub logs: Option<Vec<GameLogEntry>>,
    pub dropped_logs: u64,
    pub game_running: bool,
    pub is_operation_busy: bool,
    pub game_started_at_ms: Option<u64>,
    pub last_game_exit: Option<(u64, Option<i32>)>,
}

pub trait LauncherBackend: Send + Sync + 'static {
    fn load_initial(&self) -> BoxFuture<'_, InitialSnapshot>;
    fn get_settings_sync(&self) -> RendererSettingsDto;
    fn poll_live_state(&self, last_log_seq: Option<u64>) -> BoxFuture<'_, LiveTickSnapshot>;
    fn clear_logs(&self) -> BoxFuture<'_, ()>;
    fn check_for_updates(&self) -> BoxFuture<'_, Option<LauncherUpdateInfo>>;
    fn poll_server_status(&self) -> BoxFuture<'_, ServerStatus>;
    fn refresh_local_content(
        &self,
    ) -> BoxFuture<
        '_,
        (
            Option<InstalledRuntimeInfo>,
            Vec<ModCatalogEntry>,
            ResourcePackListing,
        ),
    >;
    fn start_sync(&self, force_repair: bool) -> BoxFuture<'_, SyncResult>;
    fn launch_game(&self, force_repair: bool) -> BoxFuture<'_, LaunchReadiness>;
    fn stop_game(&self) -> BoxFuture<'_, ()>;
    fn sign_in(&self) -> BoxFuture<'_, Option<RendererUserProfile>>;
    fn sign_out(&self) -> BoxFuture<'_, ()>;
    fn update_settings(&self, patch: UpdateSettingsDto) -> BoxFuture<'_, RendererSettingsDto>;
    fn toggle_mod(
        &self,
        id_or_filename: String,
        enabled: bool,
    ) -> BoxFuture<'_, Vec<ModCatalogEntry>>;
    fn add_custom_mods(&self, paths: Vec<String>) -> BoxFuture<'_, Vec<ModCatalogEntry>>;
    fn remove_custom_mod(&self, filename: String) -> BoxFuture<'_, Vec<ModCatalogEntry>>;
    fn add_custom_shaders(&self, paths: Vec<String>) -> BoxFuture<'_, Vec<CustomShaderPack>>;
    fn remove_custom_shader(&self, filename: String) -> BoxFuture<'_, Vec<CustomShaderPack>>;
    fn toggle_resource_pack(
        &self,
        filename: String,
        enabled: bool,
    ) -> BoxFuture<'_, ResourcePackListing>;
    fn add_resource_packs(&self, paths: Vec<String>) -> BoxFuture<'_, ResourcePackListing>;
    fn remove_resource_pack(&self, filename: String) -> BoxFuture<'_, ResourcePackListing>;
    fn validate_directory(&self, target: String) -> BoxFuture<'_, DirectoryValidationResult>;
    fn configure_initial_directory(&self, target: String) -> BoxFuture<'_, RendererSettingsDto>;
    fn move_directory(&self, target: String) -> BoxFuture<'_, DirectoryMoveResult>;
    fn plan_remove_game_files(&self) -> BoxFuture<'_, GameFilesRemovalPlanDto>;
    fn remove_game_files(&self, reset_settings: bool) -> BoxFuture<'_, GameFilesRemovalResultDto>;
    fn scan_game_dir_storage(&self) -> BoxFuture<'_, GameDirStorageReport>;
    fn open_game_subfolder(&self, folder_name: String) -> BoxFuture<'_, ()>;
    fn open_location(&self, loc: KnownLocationId) -> BoxFuture<'_, ()>;
    fn get_avatar_image(&self) -> BoxFuture<'_, Option<Arc<gpui::Image>>>;
    fn get_mod_icon_image(&self, id: String) -> BoxFuture<'_, Option<Arc<gpui::Image>>>;
    fn open_external_url(&self, url: String) -> BoxFuture<'_, ()>;
    fn open_store_listing(&self) -> BoxFuture<'_, ()>;
    fn export_diagnostic_bundle(&self, dest_path: PathBuf)
    -> BoxFuture<'_, DiagnosticExportResult>;
    fn upload_diagnostic_bundle(&self) -> BoxFuture<'_, DiagnosticUploadResult>;
    fn shutdown(&self) {}
}

pub struct MockBackend {
    state: Arc<Mutex<InitialSnapshot>>,
    move_progress: Arc<Mutex<Option<DirectoryMoveProgress>>>,
    log_seq: Arc<AtomicU64>,
}

impl MockBackend {
    pub fn new() -> Self {
        let mut logs = Vec::with_capacity(10_000);
        for i in 0..10_000usize {
            let (level, msg) = match i % 29 {
                0 => (
                    GameLogLevel::Error,
                    format!(
                        "[Render thread/ERROR]: #{i:05} Shader uniform fallback applied for maraha:mist_pass"
                    ),
                ),
                5 | 17 => (
                    GameLogLevel::Warn,
                    format!(
                        "[Worker-Main-4/WARN]: #{i:05} Chunk mesh rebuild exceeded 4.2ms budget near (-128, 192)"
                    ),
                ),
                11 => (
                    GameLogLevel::Chat,
                    format!(
                        "[Render thread/INFO]: [CHAT] <Viora> Welcome to Maraha, Sky City of Elandria (#{i:05})"
                    ),
                ),
                _ => (
                    GameLogLevel::Info,
                    format!(
                        "[Server thread/INFO]: #{i:05} Loaded Lampas 2 pack asset batch & verified Fabric 0.20.1 registry"
                    ),
                ),
            };
            let sec = (i / 100) % 60;
            let min = (i / 6000) % 60;
            logs.push(GameLogEntry {
                timestamp: format!("12:{min:02}:{sec:02}"),
                level,
                message: msg,
            });
        }

        let mod_catalog = vec![
            ModCatalogEntry {
                id: "emf".into(),
                name: Some("[EMF] Entity Model Features".into()),
                filename: Some("entity_model_features_fabric_1.21-2.4.1.jar".into()),
                description: Some("EMF is an OptiFine-compatible custom entity model replacement for Fabric with full CEM animation support across modded mobs.".into()),
                side: ModSide::Client,
                categories: Some(vec!["Decoration".into(), "Utility".into()]),
                source: ModSource::Official,
                kind: Some(ModKind::Mod),
                enabled: true,
                can_disable: true,
                size: Some(920_000),
                icon_url: None,
                source_url: Some("https://modrinth.com/mod/entity-model-features".into()),
            },
            ModCatalogEntry {
                id: "etf".into(),
                name: Some("[ETF] Entity Texture Features".into()),
                filename: Some("entity_texture_features_fabric_1.21-6.2.10.jar".into()),
                description: Some("Adds support for OptiFine random entity textures, emissive overlays, and blinking animations on villagers and mobs.".into()),
                side: ModSide::Client,
                categories: Some(vec!["Decoration".into(), "Optimization".into()]),
                source: ModSource::Official,
                kind: Some(ModKind::Mod),
                enabled: true,
                can_disable: true,
                size: Some(740_000),
                icon_url: None,
                source_url: Some("https://modrinth.com/mod/entitytexturefeatures".into()),
            },
            ModCatalogEntry {
                id: "2d-projectiles".into(),
                name: Some("2D Projectiles".into()),
                filename: Some("2d-projectiles-1.0.4.jar".into()),
                description: Some("Renders arrows and thrown items crisply in 2D.".into()),
                side: ModSide::Client,
                categories: Some(vec!["Decoration".into()]),
                source: ModSource::Official,
                kind: Some(ModKind::Mod),
                enabled: true,
                can_disable: true,
                size: Some(64_000),
                icon_url: None,
                source_url: Some("https://modrinth.com/mod/2d-projectiles".into()),
            },
            ModCatalogEntry {
                id: "3d-skin-layers".into(),
                name: Some("3D Skin Layers".into()),
                filename: Some("skinlayers3d-fabric-1.7.4-mc1.21.4.jar".into()),
                description: Some("Extrudes outer player skin layers into true 3D voxels.".into()),
                side: ModSide::Client,
                categories: Some(vec!["Decoration".into(), "Utility".into()]),
                source: ModSource::Official,
                kind: Some(ModKind::Mod),
                enabled: true,
                can_disable: true,
                size: Some(218_000),
                icon_url: None,
                source_url: Some("https://modrinth.com/mod/3dskinlayers".into()),
            },
            ModCatalogEntry {
                id: "additional-lanterns".into(),
                name: Some("Additional Lanterns".into()),
                filename: Some("additionallanterns-1.1.1a-fabric-mc26.2.jar".into()),
                description: Some("Adds dozens of decorative lanterns in colored metals and woods that can be hung or placed along Maraha bridges.".into()),
                side: ModSide::Both,
                categories: Some(vec!["Decoration".into(), "World gen".into()]),
                source: ModSource::Official,
                kind: Some(ModKind::Mod),
                enabled: true,
                can_disable: false,
                size: Some(530_000),
                icon_url: None,
                source_url: Some("https://modrinth.com/mod/additional-lanterns".into()),
            },
            ModCatalogEntry {
                id: "alina".into(),
                name: Some("Alina".into()),
                filename: Some("alina-2.6.92.jar".into()),
                description: None,
                side: ModSide::Both,
                categories: Some(vec!["Adventure".into(), "Utility".into()]),
                source: ModSource::Official,
                kind: Some(ModKind::Mod),
                enabled: true,
                can_disable: false,
                size: Some(1_180_000),
                icon_url: None,
                source_url: None,
            },
            ModCatalogEntry {
                id: "animatica".into(),
                name: Some("Animatica Refabricated".into()),
                filename: Some("animatica-0.6.1+1.21.jar".into()),
                description: Some("Implements OptiFine MCPatcher animated resource pack textures for skies, GUIs, and custom world elements.".into()),
                side: ModSide::Client,
                categories: Some(vec!["Optimization".into(), "Decoration".into()]),
                source: ModSource::Official,
                kind: Some(ModKind::Mod),
                enabled: true,
                can_disable: true,
                size: Some(184_000),
                icon_url: None,
                source_url: Some("https://modrinth.com/mod/animatica".into()),
            },
            ModCatalogEntry {
                id: "iris".into(),
                name: Some("Iris Shaders".into()),
                filename: Some("iris-fabric-1.8.8+mc26.2.jar".into()),
                description: Some("Modern shaders mod for Fabric compatible with OptiFine shader packs, PBR normals, and volumetric sky fog.".into()),
                side: ModSide::Client,
                categories: Some(vec!["Optimization".into()]),
                source: ModSource::Official,
                kind: Some(ModKind::Mod),
                enabled: true,
                can_disable: true,
                size: Some(2_850_000),
                icon_url: None,
                source_url: Some("https://modrinth.com/mod/iris".into()),
            },
            ModCatalogEntry {
                id: "distant-decorations".into(),
                name: Some("Distant Decorations".into()),
                filename: Some("distant-decorations-1.2.0.jar".into()),
                description: Some("First-party Maraha architectural detail blocks.".into()),
                side: ModSide::Both,
                categories: Some(vec!["Decoration".into(), "World gen".into()]),
                source: ModSource::Official,
                kind: Some(ModKind::Mod),
                enabled: false,
                can_disable: true,
                size: Some(680_000),
                icon_url: None,
                source_url: None,
            },
            ModCatalogEntry {
                id: "custom-hud-tweak".into(),
                name: Some("Custom HUD Tweak".into()),
                filename: Some("custom-hud-tweak-1.0.0.jar".into()),
                description: Some("User-added client mod.".into()),
                side: ModSide::Client,
                categories: Some(vec!["Utility".into()]),
                source: ModSource::Custom,
                kind: Some(ModKind::Mod),
                enabled: true,
                can_disable: true,
                size: Some(145_000),
                icon_url: None,
                source_url: None,
            },
        ];

        let snapshot = InitialSnapshot {
            settings: RendererSettingsDto {
                portal_url: "https://portal.lampas.town".into(),
                selected_channel: SelectedChannel::Stable,
                allocated_ram_gb: 8.0,
                game_dir: r"C:\Users\player\AppData\Local\Packages\59450PUPProgGuild.LampasLauncher_bdagfy06snw12\LocalCache\.minecraft-lampas".into(),
                game_dir_configured: Some(true),
                java_path: None,
                java_args: Some("-XX:+UseG1GC -XX:+ParallelRefProcEnabled".into()),
                disabled_client_mods: Some(vec!["distant-decorations".into()]),
                custom_client_mods: None,
                no_sync: Some(false),
                external_images: true,
                discord_presence: false,
                close_on_game_start: false,
                tray_on_game_start: false,
                minimize_to_tray: false,
                skip_auto_join: false,
                separate_music_audio: cfg!(windows),
            },
            directory_status: DirectoryStatus {
                game_dir: r"C:\Users\player\AppData\Local\Packages\59450PUPProgGuild.LampasLauncher_bdagfy06snw12\LocalCache\.minecraft-lampas".into(),
                is_configured: true,
                default_game_dir: r"C:\Users\player\AppData\Roaming\.minecraft-lampas".into(),
                default_is_app_storage: false,
                exists: true,
                has_installation: true,
            },
            user: Some(RendererUserProfile {
                id: "usr_mark".into(),
                name: "Mark".into(),
                discord_id: Some("123456789".into()),
                discord_tag: Some("booba".into()),
                minecraft_uuid: Some("00000000-0000-0000-0000-000000000001".into()),
                minecraft_username: Some("booba".into()),
                is_admin: true,
                is_tech: true,
                roles: vec!["Admin".into(), "Tech".into()],
                allowed_channels: vec!["stable".into(), "beta".into(), "dev".into()],
            }),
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
                    state: MinecraftServerState::Online,
                    management_connected: true,
                },
                players: ServerPlayersInfo {
                    online: Some(11),
                    list: vec![
                        OnlineMinecraftPlayer { uuid: "1".into(), username: "Viora".into() },
                        OnlineMinecraftPlayer { uuid: "2".into(), username: "Amane".into() },
                        OnlineMinecraftPlayer { uuid: "3".into(), username: "Mark".into() },
                        OnlineMinecraftPlayer { uuid: "4".into(), username: "Gideon".into() },
                        OnlineMinecraftPlayer { uuid: "5".into(), username: "Haruhi".into() },
                        OnlineMinecraftPlayer { uuid: "6".into(), username: "Alina".into() },
                        OnlineMinecraftPlayer { uuid: "7".into(), username: "Aria".into() },
                        OnlineMinecraftPlayer { uuid: "8".into(), username: "Yggdrasil".into() },
                        OnlineMinecraftPlayer { uuid: "9".into(), username: "Elandria".into() },
                        OnlineMinecraftPlayer { uuid: "10".into(), username: "Maraha".into() },
                        OnlineMinecraftPlayer { uuid: "11".into(), username: "Skyfall".into() },
                    ],
                },
                presence: ServerPresenceInfo {
                    freshness: PresenceFreshness::Live,
                    updated_at: Some("2026-12-15T12:00:00Z".into()),
                },
            },
            update_info: Some(LauncherUpdateInfo {
                version: "1.13.0".into(),
                release_url: Some("https://github.com/justbecauseph/lampas-launcher/releases/latest".into()),
                download_url: None,
                source: UpdateSource::Store,
            }),
            installed_runtime: Some(InstalledRuntimeInfo {
                version: Some("2.6.92".into()),
                minecraft: "26.2".into(),
                loader: LoaderSpec {
                    loader_type: "fabric".into(),
                    version: "0.20.1".into(),
                },
                launch: None,
            }),
            mod_catalog,
            custom_shaders: vec![CustomShaderPack {
                filename: "ComplementaryReimagined_r5.4.zip".into(),
                added_at: "2026-12-10T10:00:00Z".into(),
                size: 482_000,
            }],
            resource_packs: ResourcePackListing {
                packs: vec![
                    ResourcePackEntry {
                        filename: "lampas2-resource-pack-2.6.92.zip".into(),
                        source: ResourcePackSource::Pack,
                        id: Some("lampas2-resource-pack".into()),
                        enabled: true,
                        installed: true,
                        size: Some(18_400_000),
                        compatibility: Some(ResourcePackCompatibility::Compatible),
                    },
                    ResourcePackEntry {
                        filename: "maraha-skybox-custom.zip".into(),
                        source: ResourcePackSource::Custom,
                        id: None,
                        enabled: true,
                        installed: true,
                        size: Some(3_120_000),
                        compatibility: Some(ResourcePackCompatibility::Compatible),
                    },
                    ResourcePackEntry {
                        filename: "legacy-faithful-1.20.zip".into(),
                        source: ResourcePackSource::Custom,
                        id: None,
                        enabled: false,
                        installed: true,
                        size: Some(5_400_000),
                        compatibility: Some(ResourcePackCompatibility::Old),
                    },
                ],
                options_readable: true,
                game_options_exist: true,
                message: None,
            },
            sync_progress: SyncProgress {
                status: SyncStatus::Idle,
                message: "Ready".into(),
                current_file: None,
                files_completed: 220,
                total_files: 220,
                percent: 100.0,
                bytes_downloaded: 0,
                total_bytes: 0,
            },
            logs,
            log_seq: 1,
            dropped_logs: 0,
            game_running: false,
            launch_readiness: LaunchReadiness::ready(),
        };

        Self {
            state: Arc::new(Mutex::new(snapshot)),
            move_progress: Arc::new(Mutex::new(None)),
            log_seq: Arc::new(AtomicU64::new(1)),
        }
    }
}

impl LauncherBackend for MockBackend {
    fn load_initial(&self) -> BoxFuture<'_, InitialSnapshot> {
        let state = self.state.lock().unwrap().clone();
        Box::pin(async move { Ok(state) })
    }

    fn start_sync(&self, _force_repair: bool) -> BoxFuture<'_, SyncResult> {
        Box::pin(async move {
            Ok(SyncResult {
                success: true,
                version: "2.6.92".into(),
                pack_name: "lampas2".into(),
                message: Some("Pack 2.6.92 verified".into()),
                release: None,
                runtime: None,
            })
        })
    }

    fn launch_game(&self, _force_repair: bool) -> BoxFuture<'_, LaunchReadiness> {
        let mut s = self.state.lock().unwrap();
        s.game_running = true;
        Box::pin(async move { Ok(LaunchReadiness::ready()) })
    }

    fn stop_game(&self) -> BoxFuture<'_, ()> {
        let mut s = self.state.lock().unwrap();
        s.game_running = false;
        Box::pin(async move { Ok(()) })
    }

    fn sign_in(&self) -> BoxFuture<'_, Option<RendererUserProfile>> {
        let user = self.state.lock().unwrap().user.clone();
        Box::pin(async move { Ok(user) })
    }

    fn sign_out(&self) -> BoxFuture<'_, ()> {
        let mut s = self.state.lock().unwrap();
        s.user = None;
        Box::pin(async move { Ok(()) })
    }

    fn update_settings(&self, patch: UpdateSettingsDto) -> BoxFuture<'_, RendererSettingsDto> {
        let mut s = self.state.lock().unwrap();
        if let Some(v) = patch.portal_url {
            s.settings.portal_url = v;
        }
        if let Some(v) = patch.selected_channel {
            s.settings.selected_channel = v;
        }
        if let Some(v) = patch.allocated_ram_gb {
            s.settings.allocated_ram_gb = v;
        }
        if let Some(v) = patch.no_sync {
            s.settings.no_sync = Some(v);
        }
        if let Some(v) = patch.java_path {
            s.settings.java_path = if v.is_empty() { None } else { Some(v) };
        }
        if let Some(v) = patch.java_args {
            s.settings.java_args = if v.is_empty() { None } else { Some(v) };
        }
        if let Some(v) = patch.external_images {
            s.settings.external_images = v;
        }
        if let Some(v) = patch.discord_presence {
            s.settings.discord_presence = v;
        }
        if let Some(v) = patch.close_on_game_start {
            s.settings.close_on_game_start = v;
        }
        if let Some(v) = patch.tray_on_game_start {
            s.settings.tray_on_game_start = v;
            if v {
                s.settings.close_on_game_start = false;
            }
        }
        if let Some(v) = patch.minimize_to_tray {
            s.settings.minimize_to_tray = v;
        }
        if let Some(v) = patch.skip_auto_join {
            s.settings.skip_auto_join = v;
        }
        if let Some(v) = patch.separate_music_audio {
            s.settings.separate_music_audio = v;
        }
        let res = s.settings.clone();
        Box::pin(async move { Ok(res) })
    }

    fn toggle_mod(
        &self,
        id_or_filename: String,
        enabled: bool,
    ) -> BoxFuture<'_, Vec<ModCatalogEntry>> {
        let mut s = self.state.lock().unwrap();
        for m in &mut s.mod_catalog {
            if m.id == id_or_filename || m.filename.as_deref() == Some(&id_or_filename) {
                m.enabled = enabled;
            }
        }
        let res = s.mod_catalog.clone();
        Box::pin(async move { Ok(res) })
    }

    fn add_custom_mods(&self, paths: Vec<String>) -> BoxFuture<'_, Vec<ModCatalogEntry>> {
        let mut s = self.state.lock().unwrap();
        for p in paths {
            let name = std::path::Path::new(&p)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("custom.jar")
                .to_string();
            s.mod_catalog.push(ModCatalogEntry {
                id: name.clone(),
                name: Some(name.clone()),
                filename: Some(name),
                description: Some("Added custom mod".into()),
                side: ModSide::Client,
                categories: Some(vec!["Custom".into()]),
                source: ModSource::Custom,
                kind: Some(ModKind::Mod),
                enabled: true,
                can_disable: true,
                size: Some(64_000),
                icon_url: None,
                source_url: None,
            });
        }
        let res = s.mod_catalog.clone();
        Box::pin(async move { Ok(res) })
    }

    fn remove_custom_mod(&self, filename: String) -> BoxFuture<'_, Vec<ModCatalogEntry>> {
        let mut s = self.state.lock().unwrap();
        s.mod_catalog.retain(|m| {
            !(m.source == ModSource::Custom && m.filename.as_deref() == Some(&filename))
        });
        let res = s.mod_catalog.clone();
        Box::pin(async move { Ok(res) })
    }

    fn add_custom_shaders(&self, paths: Vec<String>) -> BoxFuture<'_, Vec<CustomShaderPack>> {
        let mut s = self.state.lock().unwrap();
        for p in paths {
            let name = std::path::Path::new(&p)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("shader.zip")
                .to_string();
            s.custom_shaders.push(CustomShaderPack {
                filename: name,
                added_at: "2026-12-15T12:00:00Z".into(),
                size: 512_000,
            });
        }
        let res = s.custom_shaders.clone();
        Box::pin(async move { Ok(res) })
    }

    fn remove_custom_shader(&self, filename: String) -> BoxFuture<'_, Vec<CustomShaderPack>> {
        let mut s = self.state.lock().unwrap();
        s.custom_shaders.retain(|sh| sh.filename != filename);
        let res = s.custom_shaders.clone();
        Box::pin(async move { Ok(res) })
    }

    fn toggle_resource_pack(
        &self,
        filename: String,
        enabled: bool,
    ) -> BoxFuture<'_, ResourcePackListing> {
        let mut s = self.state.lock().unwrap();
        for p in &mut s.resource_packs.packs {
            if p.filename == filename {
                p.enabled = enabled;
            }
        }
        let res = s.resource_packs.clone();
        Box::pin(async move { Ok(res) })
    }

    fn add_resource_packs(&self, paths: Vec<String>) -> BoxFuture<'_, ResourcePackListing> {
        let mut s = self.state.lock().unwrap();
        for p in paths {
            let name = std::path::Path::new(&p)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("pack.zip")
                .to_string();
            s.resource_packs.packs.push(ResourcePackEntry {
                filename: name,
                source: ResourcePackSource::Custom,
                id: None,
                enabled: true,
                installed: true,
                size: Some(256_000),
                compatibility: Some(ResourcePackCompatibility::Compatible),
            });
        }
        let res = s.resource_packs.clone();
        Box::pin(async move { Ok(res) })
    }

    fn remove_resource_pack(&self, filename: String) -> BoxFuture<'_, ResourcePackListing> {
        let mut s = self.state.lock().unwrap();
        s.resource_packs
            .packs
            .retain(|p| !(p.source == ResourcePackSource::Custom && p.filename == filename));
        let res = s.resource_packs.clone();
        Box::pin(async move { Ok(res) })
    }

    fn validate_directory(&self, target: String) -> BoxFuture<'_, DirectoryValidationResult> {
        let valid = !target.trim().is_empty();
        Box::pin(async move {
            Ok(DirectoryValidationResult {
                valid,
                reason: if valid {
                    None
                } else {
                    Some("Directory path cannot be empty".into())
                },
            })
        })
    }

    fn configure_initial_directory(&self, target: String) -> BoxFuture<'_, RendererSettingsDto> {
        let mut s = self.state.lock().unwrap();
        s.settings.game_dir = target.clone();
        s.settings.game_dir_configured = Some(true);
        s.directory_status.game_dir = target;
        s.directory_status.is_configured = true;
        let res = s.settings.clone();
        Box::pin(async move { Ok(res) })
    }

    fn move_directory(&self, target: String) -> BoxFuture<'_, DirectoryMoveResult> {
        let state = Arc::clone(&self.state);
        let move_progress = Arc::clone(&self.move_progress);
        Box::pin(async move {
            let total_files = 420u64;
            let total_bytes = 612 * 1024 * 1024u64;
            let steps = [
                (
                    DirectoryMovePhase::Preparing,
                    0u64,
                    0u64,
                    0u64,
                    0u64,
                    None,
                    0.0,
                    700u64,
                ),
                (
                    DirectoryMovePhase::Preparing,
                    0,
                    total_files,
                    0,
                    total_bytes,
                    None,
                    0.0,
                    1050,
                ),
                (
                    DirectoryMovePhase::Moving,
                    76,
                    total_files,
                    110 * 1024 * 1024,
                    total_bytes,
                    Some("mods/sodium-fabric-0.6.13+mc26.2.jar"),
                    18.0,
                    550,
                ),
                (
                    DirectoryMovePhase::Moving,
                    198,
                    total_files,
                    285 * 1024 * 1024,
                    total_bytes,
                    Some("assets/objects/7b/7b42e10c9d3a8a04"),
                    46.5,
                    550,
                ),
                (
                    DirectoryMovePhase::Moving,
                    322,
                    total_files,
                    458 * 1024 * 1024,
                    total_bytes,
                    Some("resourcepacks/lampas2-resource-pack-2.6.92.zip"),
                    74.8,
                    550,
                ),
                (
                    DirectoryMovePhase::Verifying,
                    380,
                    total_files,
                    total_bytes,
                    total_bytes,
                    Some("mods/iris-fabric-1.8.8+mc26.2.jar"),
                    90.0,
                    550,
                ),
                (
                    DirectoryMovePhase::Cleaning,
                    total_files,
                    total_files,
                    total_bytes,
                    total_bytes,
                    None,
                    99.0,
                    950,
                ),
                (
                    DirectoryMovePhase::Complete,
                    total_files,
                    total_files,
                    total_bytes,
                    total_bytes,
                    None,
                    100.0,
                    200,
                ),
            ];
            for (phase, files_done, tot_files, bytes_done, tot_bytes, file, pct, wait_ms) in steps {
                *move_progress.lock().unwrap() = Some(DirectoryMoveProgress {
                    phase,
                    files_completed: files_done,
                    total_files: tot_files,
                    bytes_completed: bytes_done,
                    total_bytes: tot_bytes,
                    current_file: file.map(str::to_string),
                    percent: pct,
                });
                tokio::time::sleep(std::time::Duration::from_millis(wait_ms)).await;
            }
            *move_progress.lock().unwrap() = None;

            let mut s = state.lock().unwrap();
            let prev = s.settings.game_dir.clone();
            s.settings.game_dir = target.clone();
            s.directory_status.game_dir = target.clone();
            Ok(DirectoryMoveResult {
                success: true,
                game_dir: target,
                previous_game_dir: prev,
                error: None,
            })
        })
    }

    fn plan_remove_game_files(&self) -> BoxFuture<'_, GameFilesRemovalPlanDto> {
        let s = self.state.lock().unwrap();
        let game_dir = s.settings.game_dir.clone();
        Box::pin(async move {
            Ok(GameFilesRemovalPlanDto {
                game_dir,
                total_bytes: 512 * 1024 * 1024,
                is_default_folder: true,
                entries: vec![
                    "mods".into(),
                    "libraries".into(),
                    "assets".into(),
                    "runtime".into(),
                ],
                leftover_entries: Vec::new(),
            })
        })
    }

    fn remove_game_files(&self, reset_settings: bool) -> BoxFuture<'_, GameFilesRemovalResultDto> {
        let mut s = self.state.lock().unwrap();
        let game_dir = s.settings.game_dir.clone();
        if reset_settings {
            s.user = None;
        }
        Box::pin(async move {
            Ok(GameFilesRemovalResultDto {
                cancelled: false,
                game_dir,
                freed_bytes: 512 * 1024 * 1024,
                removed_entries: 180,
                failed_entries: Vec::new(),
                leftover_entries: 0,
                folder_removed: false,
                settings_reset: reset_settings,
                settings_reset_skipped: None,
                sign_out_warning: None,
                no_sync_turned_off: Some(true),
            })
        })
    }

    fn scan_game_dir_storage(&self) -> BoxFuture<'_, GameDirStorageReport> {
        let game_dir = self.state.lock().unwrap().settings.game_dir.clone();
        Box::pin(async move {
            let top_folders = vec![
                FolderStorageEntry {
                    name: "replay_recordings".into(),
                    bytes: 9_234_179_686,
                },
                FolderStorageEntry {
                    name: ".voxy".into(),
                    bytes: 4_617_089_843,
                },
                FolderStorageEntry {
                    name: "chunksmith".into(),
                    bytes: 2_040_109_465,
                },
                FolderStorageEntry {
                    name: "runtime".into(),
                    bytes: 641_728_512,
                },
                FolderStorageEntry {
                    name: "assets".into(),
                    bytes: 566_231_040,
                },
            ];
            let other_bytes = 1_033_895_936u64;
            let top_sum: u64 = top_folders.iter().map(|f| f.bytes).sum();
            Ok(GameDirStorageReport {
                game_dir,
                exists: true,
                total_bytes: top_sum + other_bytes,
                top_folders,
                other_bytes,
                other_folder_count: 9,
                root_files_bytes: 184_320,
            })
        })
    }

    fn open_game_subfolder(&self, _folder_name: String) -> BoxFuture<'_, ()> {
        Box::pin(async move { Ok(()) })
    }

    fn open_location(&self, _loc: KnownLocationId) -> BoxFuture<'_, ()> {
        Box::pin(async move { Ok(()) })
    }

    fn get_avatar_image(&self) -> BoxFuture<'_, Option<Arc<gpui::Image>>> {
        Box::pin(async move { Ok(None) })
    }

    fn get_mod_icon_image(&self, _id: String) -> BoxFuture<'_, Option<Arc<gpui::Image>>> {
        Box::pin(async move { Ok(None) })
    }

    fn open_external_url(&self, _url: String) -> BoxFuture<'_, ()> {
        Box::pin(async move { Ok(()) })
    }

    fn open_store_listing(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move { Ok(()) })
    }

    fn export_diagnostic_bundle(
        &self,
        dest_path: PathBuf,
    ) -> BoxFuture<'_, DiagnosticExportResult> {
        Box::pin(async move {
            tokio::time::sleep(std::time::Duration::from_millis(350)).await;
            Ok(DiagnosticExportResult {
                path: dest_path.display().to_string(),
                size_bytes: 184_320,
                file_count: 5,
            })
        })
    }

    fn upload_diagnostic_bundle(&self) -> BoxFuture<'_, DiagnosticUploadResult> {
        let signed_in = self.state.lock().unwrap().user.is_some();
        Box::pin(async move {
            tokio::time::sleep(std::time::Duration::from_millis(550)).await;
            if !signed_in {
                return Err(anyhow::anyhow!(
                    "Sign in to send to staff, or save a .zip locally."
                ));
            }
            Ok(DiagnosticUploadResult {
                id: "DIAG-MOCK01".into(),
                expires_at: "2027-01-01T00:00:00Z".into(),
                size_bytes: 184_320,
                file_count: 5,
            })
        })
    }

    fn get_settings_sync(&self) -> RendererSettingsDto {
        self.state.lock().unwrap().settings.clone()
    }

    fn poll_live_state(&self, last_log_seq: Option<u64>) -> BoxFuture<'_, LiveTickSnapshot> {
        let log_seq = self.log_seq.load(Ordering::Acquire);
        let need_logs = last_log_seq != Some(log_seq);
        let (sync_progress, logs, dropped_logs, game_running) = {
            let s = self.state.lock().unwrap();
            (
                s.sync_progress.clone(),
                if need_logs {
                    Some(s.logs.clone())
                } else {
                    None
                },
                s.dropped_logs,
                s.game_running,
            )
        };
        let move_progress = self.move_progress.lock().unwrap().clone();
        Box::pin(async move {
            Ok(LiveTickSnapshot {
                sync_progress,
                move_progress,
                log_seq,
                logs,
                dropped_logs,
                game_running,
                is_operation_busy: false,
                game_started_at_ms: None,
                last_game_exit: None,
            })
        })
    }

    fn clear_logs(&self) -> BoxFuture<'_, ()> {
        let mut s = self.state.lock().unwrap();
        s.logs.clear();
        s.dropped_logs = 0;
        self.log_seq.fetch_add(1, Ordering::Release);
        Box::pin(async move { Ok(()) })
    }

    fn check_for_updates(&self) -> BoxFuture<'_, Option<LauncherUpdateInfo>> {
        let upd = self.state.lock().unwrap().update_info.clone();
        Box::pin(async move { Ok(upd) })
    }

    fn poll_server_status(&self) -> BoxFuture<'_, ServerStatus> {
        let st = self.state.lock().unwrap().server_status.clone();
        Box::pin(async move { Ok(st) })
    }

    fn refresh_local_content(
        &self,
    ) -> BoxFuture<
        '_,
        (
            Option<InstalledRuntimeInfo>,
            Vec<ModCatalogEntry>,
            ResourcePackListing,
        ),
    > {
        let s = self.state.lock().unwrap().clone();
        Box::pin(async move { Ok((s.installed_runtime, s.mod_catalog, s.resource_packs)) })
    }
}

pub struct LiveBackend {
    service: Arc<lampas_launcher_core::facade::LauncherService>,
}

impl LiveBackend {
    pub async fn initialize() -> Result<Self> {
        let service = lampas_launcher_core::facade::LauncherService::initialize().await?;
        Ok(Self { service })
    }
}

impl LauncherBackend for LiveBackend {
    fn load_initial(&self) -> BoxFuture<'_, InitialSnapshot> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            let _ = svc.verify_or_refresh_session().await;
            let (server_status, update_info, mod_catalog, launch_readiness) = tokio::join!(
                svc.get_server_status(),
                svc.check_for_updates(),
                svc.fetch_mod_catalog(),
                svc.check_game_ready(),
            );
            let svc_local = Arc::clone(&svc);
            let (
                settings,
                directory_status,
                user,
                auth_status,
                installed_runtime,
                custom_shaders,
                resource_packs,
                sync_progress,
                logs,
                log_seq,
                dropped_logs,
                game_running,
            ) = tokio::task::spawn_blocking(move || {
                (
                    svc_local.get_settings(),
                    svc_local.get_directory_status(),
                    svc_local.current_user(),
                    svc_local.get_auth_storage_status(),
                    svc_local.get_installed_runtime(),
                    svc_local.list_custom_shaders(),
                    svc_local.list_resource_packs(),
                    svc_local.last_sync_progress.lock().unwrap().clone(),
                    svc_local.logs.lock().unwrap().iter().cloned().collect(),
                    svc_local.log_seq(),
                    *svc_local.dropped_logs.lock().unwrap(),
                    svc_local.game_runner.is_process_running(),
                )
            })
            .await
            .map_err(|e| anyhow::anyhow!("task join error: {e}"))?;

            Ok(InitialSnapshot {
                settings,
                directory_status,
                user,
                auth_status,
                server_status,
                update_info,
                installed_runtime,
                mod_catalog,
                custom_shaders,
                resource_packs,
                sync_progress,
                logs,
                log_seq,
                dropped_logs,
                game_running,
                launch_readiness,
            })
        })
    }

    fn get_settings_sync(&self) -> RendererSettingsDto {
        self.service.get_settings()
    }

    fn poll_live_state(&self, last_log_seq: Option<u64>) -> BoxFuture<'_, LiveTickSnapshot> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            svc.refresh_discord_presence();
            let seen_seq = last_log_seq.unwrap_or_else(|| svc.log_seq().wrapping_sub(1));
            let (log_seq, logs) = svc.snapshot_logs_since(seen_seq);
            Ok(LiveTickSnapshot {
                sync_progress: svc.last_sync_progress.lock().unwrap().clone(),
                move_progress: svc.last_move_progress.lock().unwrap().clone(),
                log_seq,
                logs,
                dropped_logs: *svc.dropped_logs.lock().unwrap(),
                game_running: svc.game_runner.is_process_running(),
                is_operation_busy: svc.is_operation_busy(),
                game_started_at_ms: svc.game_started_at_ms(),
                last_game_exit: svc.last_game_exit(),
            })
        })
    }

    fn clear_logs(&self) -> BoxFuture<'_, ()> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            svc.clear_logs();
            Ok(())
        })
    }

    fn check_for_updates(&self) -> BoxFuture<'_, Option<LauncherUpdateInfo>> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move { Ok(svc.check_for_updates().await) })
    }

    fn poll_server_status(&self) -> BoxFuture<'_, ServerStatus> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move { Ok(svc.get_server_status().await) })
    }

    fn refresh_local_content(
        &self,
    ) -> BoxFuture<
        '_,
        (
            Option<InstalledRuntimeInfo>,
            Vec<ModCatalogEntry>,
            ResourcePackListing,
        ),
    > {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                (
                    svc.get_installed_runtime(),
                    svc.get_mod_catalog(),
                    svc.list_resource_packs(),
                )
            })
            .await
            .map_err(|e| anyhow::anyhow!("task join error: {e}"))
        })
    }

    fn start_sync(&self, force_repair: bool) -> BoxFuture<'_, SyncResult> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move { svc.sync_pack(force_repair).await })
    }

    fn launch_game(&self, force_repair: bool) -> BoxFuture<'_, LaunchReadiness> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move { svc.launch_game(force_repair).await })
    }

    fn stop_game(&self) -> BoxFuture<'_, ()> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move { svc.stop_game().await })
    }

    fn sign_in(&self) -> BoxFuture<'_, Option<RendererUserProfile>> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move { svc.login().await })
    }

    fn sign_out(&self) -> BoxFuture<'_, ()> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move { svc.logout().await })
    }

    fn update_settings(&self, patch: UpdateSettingsDto) -> BoxFuture<'_, RendererSettingsDto> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || svc.update_settings(patch))
                .await
                .map_err(|e| anyhow::anyhow!("task join error: {e}"))?
        })
    }

    fn toggle_mod(
        &self,
        id_or_filename: String,
        enabled: bool,
    ) -> BoxFuture<'_, Vec<ModCatalogEntry>> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || svc.toggle_mod(&id_or_filename, enabled))
                .await
                .map_err(|e| anyhow::anyhow!("task join error: {e}"))?
        })
    }

    fn add_custom_mods(&self, paths: Vec<String>) -> BoxFuture<'_, Vec<ModCatalogEntry>> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let bufs: Vec<std::path::PathBuf> = paths.into_iter().map(Into::into).collect();
                svc.add_custom_mods(&bufs)
            })
            .await
            .map_err(|e| anyhow::anyhow!("task join error: {e}"))?
        })
    }

    fn remove_custom_mod(&self, filename: String) -> BoxFuture<'_, Vec<ModCatalogEntry>> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || svc.remove_custom_mod(&filename))
                .await
                .map_err(|e| anyhow::anyhow!("task join error: {e}"))?
        })
    }

    fn add_custom_shaders(&self, paths: Vec<String>) -> BoxFuture<'_, Vec<CustomShaderPack>> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let bufs: Vec<std::path::PathBuf> = paths.into_iter().map(Into::into).collect();
                svc.add_custom_shaders(&bufs)
            })
            .await
            .map_err(|e| anyhow::anyhow!("task join error: {e}"))?
        })
    }

    fn remove_custom_shader(&self, filename: String) -> BoxFuture<'_, Vec<CustomShaderPack>> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || svc.remove_custom_shader(&filename))
                .await
                .map_err(|e| anyhow::anyhow!("task join error: {e}"))?
        })
    }

    fn toggle_resource_pack(
        &self,
        filename: String,
        enabled: bool,
    ) -> BoxFuture<'_, ResourcePackListing> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || svc.toggle_resource_pack(&filename, enabled))
                .await
                .map_err(|e| anyhow::anyhow!("task join error: {e}"))?
        })
    }

    fn add_resource_packs(&self, paths: Vec<String>) -> BoxFuture<'_, ResourcePackListing> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let bufs: Vec<std::path::PathBuf> = paths.into_iter().map(Into::into).collect();
                svc.add_resource_packs(&bufs)
            })
            .await
            .map_err(|e| anyhow::anyhow!("task join error: {e}"))?
        })
    }

    fn remove_resource_pack(&self, filename: String) -> BoxFuture<'_, ResourcePackListing> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || svc.remove_resource_pack(&filename))
                .await
                .map_err(|e| anyhow::anyhow!("task join error: {e}"))?
        })
    }

    fn validate_directory(&self, target: String) -> BoxFuture<'_, DirectoryValidationResult> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || svc.validate_directory(&target))
                .await
                .map_err(|e| anyhow::anyhow!("task join error: {e}"))
        })
    }

    fn configure_initial_directory(&self, target: String) -> BoxFuture<'_, RendererSettingsDto> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || svc.configure_initial_directory(&target))
                .await
                .map_err(|e| anyhow::anyhow!("task join error: {e}"))?
        })
    }

    fn move_directory(&self, target: String) -> BoxFuture<'_, DirectoryMoveResult> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move { svc.move_directory(&target).await })
    }

    fn plan_remove_game_files(&self) -> BoxFuture<'_, GameFilesRemovalPlanDto> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || svc.plan_remove_game_files())
                .await
                .map_err(|e| anyhow::anyhow!("task join error: {e}"))?
        })
    }

    fn remove_game_files(&self, reset_settings: bool) -> BoxFuture<'_, GameFilesRemovalResultDto> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move { svc.remove_game_files(reset_settings).await })
    }

    fn scan_game_dir_storage(&self) -> BoxFuture<'_, GameDirStorageReport> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || svc.scan_game_dir_storage())
                .await
                .map_err(|e| anyhow::anyhow!("task join error: {e}"))?
        })
    }

    fn open_game_subfolder(&self, folder_name: String) -> BoxFuture<'_, ()> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || svc.open_game_subfolder(&folder_name))
                .await
                .map_err(|e| anyhow::anyhow!("task join error: {e}"))?
        })
    }

    fn open_location(&self, loc: KnownLocationId) -> BoxFuture<'_, ()> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            let settings = svc.get_settings();
            let game_dir = std::path::PathBuf::from(&settings.game_dir);
            let (target_path, is_log) = match loc {
                KnownLocationId::GameDir => (game_dir, false),
                KnownLocationId::ModsDir => (game_dir.join("mods"), false),
                KnownLocationId::ResourcePacksDir => (game_dir.join("resourcepacks"), false),
                KnownLocationId::LogsDir => (game_dir.join("logs"), false),
                KnownLocationId::MinecraftLog => (game_dir.join("logs").join("latest.log"), true),
                KnownLocationId::LauncherLog => {
                    return svc.open_known_location(loc);
                }
            };
            if !crate::utils::is_safe_open_target(&target_path, is_log) {
                return Err(anyhow::anyhow!(
                    "Refused to open unsafe or symlinked location"
                ));
            }
            svc.open_known_location(loc)
        })
    }

    fn get_avatar_image(&self) -> BoxFuture<'_, Option<Arc<gpui::Image>>> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            Ok(svc
                .get_avatar_bytes()
                .await
                .and_then(|(mime, bytes)| decode_gpui_image(&mime, &bytes)))
        })
    }

    fn get_mod_icon_image(&self, id: String) -> BoxFuture<'_, Option<Arc<gpui::Image>>> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            Ok(svc
                .get_mod_icon_bytes(&id)
                .await
                .and_then(|(mime, bytes)| decode_gpui_image(&mime, &bytes)))
        })
    }

    fn open_external_url(&self, url: String) -> BoxFuture<'_, ()> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move {
            if !crate::utils::is_allowed_external_url(&url) {
                return Err(anyhow::anyhow!("Blocked unapproved external URL"));
            }
            svc.open_external_url(&url)
        })
    }

    fn open_store_listing(&self) -> BoxFuture<'_, ()> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move { svc.open_store_listing() })
    }

    fn export_diagnostic_bundle(
        &self,
        dest_path: PathBuf,
    ) -> BoxFuture<'_, DiagnosticExportResult> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move { svc.export_diagnostic_bundle(dest_path).await })
    }

    fn upload_diagnostic_bundle(&self) -> BoxFuture<'_, DiagnosticUploadResult> {
        let svc = Arc::clone(&self.service);
        Box::pin(async move { svc.upload_diagnostic_bundle().await })
    }

    fn shutdown(&self) {
        self.service.shutdown();
    }
}
