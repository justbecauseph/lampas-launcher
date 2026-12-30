use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde_json::{Map, Value};
use thiserror::Error;

#[cfg(windows)]
use crate::platform_win;
use crate::types::{LauncherConfig, RendererSettingsDto, SelectedChannel, UpdateSettingsDto};

use super::portal_policy::{DEFAULT_PORTAL, PortalPolicyError, normalize_portal_url};

pub const SECRET_CONFIG_KEYS: &[&str] = &[
    "token",
    "refreshToken",
    "minecraftAccessToken",
    "sessionPortalUrl",
];

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Portal(#[from] PortalPolicyError),
}

pub fn get_user_data_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("LAMPAS_USER_DATA_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA")
            && !appdata.trim().is_empty()
        {
            return PathBuf::from(appdata).join("lampas-launcher");
        }
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(".lampas-launcher")
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("lampas-launcher");
        }
        return PathBuf::from(".lampas-launcher");
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg).join("lampas-launcher");
        }
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(".config").join("lampas-launcher");
        }
        PathBuf::from(".lampas-launcher")
    }
}

pub fn default_game_dir() -> PathBuf {
    #[cfg(windows)]
    {
        platform_win::get_default_game_dir()
    }
    #[cfg(not(windows))]
    {
        get_user_data_dir().join(".minecraft-lampas")
    }
}

pub fn resolve_store_game_dir(configured: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        platform_win::resolve_store_game_dir(configured)
    }
    #[cfg(not(windows))]
    {
        configured.to_path_buf()
    }
}

pub fn to_external_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        platform_win::to_external_path(path)
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

pub fn default_config() -> LauncherConfig {
    LauncherConfig {
        portal_url: DEFAULT_PORTAL.to_string(),
        selected_channel: SelectedChannel::Stable,
        allocated_ram_gb: 8.0,
        game_dir: default_game_dir().to_string_lossy().into_owned(),
        game_dir_configured: Some(false),
        game_dir_preexisting_entries: None,
        java_path: None,
        java_args: Some(String::new()),
        disabled_client_mods: Some(Vec::new()),
        custom_client_mods: Some(Vec::new()),
        custom_shader_packs: Some(Vec::new()),
        custom_resource_packs: Some(Vec::new()),
        no_sync: Some(false),
        external_images: Some(true),
        discord_presence: Some(false),
        close_on_game_start: Some(false),
        tray_on_game_start: Some(false),
        minimize_to_tray: Some(false),
        skip_auto_join: Some(false),
        separate_music_audio: Some(cfg!(windows)),
        token: None,
        refresh_token: None,
        minecraft_access_token: None,
        session_portal_url: None,
    }
}

static CONFIG_LOCK: LazyLock<Mutex<Option<LauncherConfig>>> = LazyLock::new(|| Mutex::new(None));

pub struct ConfigManager;

impl ConfigManager {
    pub fn config_path() -> PathBuf {
        get_user_data_dir().join("config.json")
    }

    pub fn load() -> LauncherConfig {
        let mut guard = CONFIG_LOCK.lock().expect("config lock poisoned");
        let path = Self::config_path();
        let mut cfg = default_config();

        if let Ok(raw) = fs::read_to_string(&path)
            && let Ok(mut parsed) = serde_json::from_str::<Value>(&raw)
            && let Some(obj) = parsed.as_object_mut()
        {
            let secret_set: HashSet<&str> = SECRET_CONFIG_KEYS.iter().copied().collect();
            obj.retain(|k, _| !secret_set.contains(k.as_str()));
            if let Ok(loaded) = serde_json::from_value::<LauncherConfig>(Value::Object(obj.clone()))
            {
                cfg = sanitize_loaded_config(loaded);
            }
        }

        if cfg.game_dir.trim().is_empty() {
            cfg.game_dir = default_game_dir().to_string_lossy().into_owned();
        } else {
            let resolved = resolve_store_game_dir(Path::new(&cfg.game_dir));
            cfg.game_dir = resolved.to_string_lossy().into_owned();
        }

        *guard = Some(cfg.clone());
        cfg
    }

    pub fn get() -> LauncherConfig {
        if let Ok(guard) = CONFIG_LOCK.lock()
            && let Some(cfg) = guard.as_ref()
        {
            return cfg.clone();
        }
        Self::load()
    }

    pub fn set(update: UpdateSettingsDto) -> Result<LauncherConfig, ConfigError> {
        let mut guard = CONFIG_LOCK.lock().expect("config lock poisoned");
        let mut cfg = guard.clone().unwrap_or_else(Self::load_unlocked);

        if let Some(portal) = update.portal_url {
            cfg.portal_url = normalize_portal_url(Some(&portal))?;
        }
        if let Some(ch) = update.selected_channel {
            cfg.selected_channel = ch;
        }
        if let Some(ram) = update.allocated_ram_gb {
            cfg.allocated_ram_gb = ram.clamp(1.0, 64.0);
        }
        if let Some(no_sync) = update.no_sync {
            cfg.no_sync = Some(no_sync);
        }
        if let Some(java_path) = update.java_path {
            cfg.java_path = if java_path.trim().is_empty() {
                None
            } else {
                Some(java_path)
            };
        }
        if let Some(java_args) = update.java_args {
            cfg.java_args = Some(java_args);
        }
        if let Some(ext) = update.external_images {
            cfg.external_images = Some(ext);
        }
        if let Some(dp) = update.discord_presence {
            cfg.discord_presence = Some(dp);
        }
        if let Some(close) = update.close_on_game_start {
            cfg.close_on_game_start = Some(close);
            if close {
                cfg.tray_on_game_start = Some(false);
            }
        }
        if let Some(tray) = update.tray_on_game_start {
            cfg.tray_on_game_start = Some(tray);
            if tray {
                cfg.close_on_game_start = Some(false);
            }
        }
        if let Some(min) = update.minimize_to_tray {
            cfg.minimize_to_tray = Some(min);
        }
        if let Some(skip) = update.skip_auto_join {
            cfg.skip_auto_join = Some(skip);
        }
        if let Some(sep) = update.separate_music_audio {
            cfg.separate_music_audio = Some(sep);
        }

        Self::save_unlocked(&cfg)?;
        *guard = Some(cfg.clone());
        Ok(cfg)
    }

    pub fn save(cfg: &LauncherConfig) -> Result<(), ConfigError> {
        let mut guard = CONFIG_LOCK.lock().expect("config lock poisoned");
        let sanitized = sanitize_loaded_config(cfg.clone());
        Self::save_unlocked(&sanitized)?;
        *guard = Some(sanitized);
        Ok(())
    }

    pub fn to_renderer_dto(cfg: &LauncherConfig) -> RendererSettingsDto {
        RendererSettingsDto {
            portal_url: cfg.portal_url.clone(),
            selected_channel: cfg.selected_channel,
            allocated_ram_gb: cfg.allocated_ram_gb,
            game_dir: cfg.game_dir.clone(),
            game_dir_configured: cfg.game_dir_configured,
            java_path: cfg.java_path.clone(),
            java_args: cfg.java_args.clone(),
            disabled_client_mods: cfg.disabled_client_mods.clone(),
            custom_client_mods: cfg.custom_client_mods.clone(),
            no_sync: cfg.no_sync,
            external_images: cfg.external_images.unwrap_or(true),
            discord_presence: cfg.discord_presence.unwrap_or(false),
            close_on_game_start: cfg.close_on_game_start.unwrap_or(false),
            tray_on_game_start: cfg.tray_on_game_start.unwrap_or(false)
                && !cfg.close_on_game_start.unwrap_or(false),
            minimize_to_tray: cfg.minimize_to_tray.unwrap_or(false),
            skip_auto_join: cfg.skip_auto_join.unwrap_or(false),
            separate_music_audio: cfg.separate_music_audio.unwrap_or(cfg!(windows)),
        }
    }

    pub fn reset_for_testing() {
        if let Ok(mut guard) = CONFIG_LOCK.lock() {
            *guard = None;
        }
    }

    fn load_unlocked() -> LauncherConfig {
        let path = Self::config_path();
        if let Ok(raw) = fs::read_to_string(&path)
            && let Ok(loaded) = serde_json::from_str::<LauncherConfig>(&raw)
        {
            return sanitize_loaded_config(loaded);
        }
        default_config()
    }

    fn save_unlocked(cfg: &LauncherConfig) -> Result<(), ConfigError> {
        use std::io::Write;
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        if let Ok(meta) = fs::symlink_metadata(&path)
            && (meta.file_type().is_symlink() || !meta.is_file())
        {
            return Err(ConfigError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Refusing to overwrite symlink or non-file config.json",
            )));
        }
        let mut value = serde_json::to_value(cfg)?;
        if let Some(obj) = value.as_object_mut() {
            strip_secrets(obj);
        }
        let json = serde_json::to_string_pretty(&value)?;
        let suffix: u64 = rand::random();
        let tmp = path.with_file_name(format!(
            "config.json.tmp.{}.{suffix:016x}",
            std::process::id()
        ));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        let write_res = (|| -> std::io::Result<()> {
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        drop(file);
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(ConfigError::Io(e));
        }
        if let Err(e) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(ConfigError::Io(e));
        }
        Ok(())
    }
}

fn strip_secrets(obj: &mut Map<String, Value>) {
    for key in SECRET_CONFIG_KEYS {
        obj.remove(*key);
    }
}

fn sanitize_loaded_config(mut cfg: LauncherConfig) -> LauncherConfig {
    cfg.token = None;
    cfg.refresh_token = None;
    cfg.minecraft_access_token = None;
    cfg.session_portal_url = None;
    cfg.portal_url =
        normalize_portal_url(Some(&cfg.portal_url)).unwrap_or_else(|_| DEFAULT_PORTAL.to_string());
    if !cfg.allocated_ram_gb.is_finite() {
        cfg.allocated_ram_gb = 8.0;
    } else {
        cfg.allocated_ram_gb = cfg.allocated_ram_gb.clamp(1.0, 64.0);
    }
    let close = cfg.close_on_game_start.unwrap_or(false);
    cfg.close_on_game_start = Some(close);
    cfg.tray_on_game_start = Some(cfg.tray_on_game_start.unwrap_or(false) && !close);
    cfg
}
