use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const LAUNCHER_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discord_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discord_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minecraft_uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minecraft_username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minecraft_access_token: Option<String>,
    pub is_admin: bool,
    pub is_tech: bool,
    pub roles: Vec<String>,
    pub allowed_channels: Vec<String>,
}

fn redacted(v: &Option<String>) -> Option<&'static str> {
    v.as_ref().map(|_| "[REDACTED]")
}

impl std::fmt::Debug for UserProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserProfile")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("discord_id", &self.discord_id)
            .field("discord_tag", &self.discord_tag)
            .field("minecraft_uuid", &self.minecraft_uuid)
            .field("minecraft_username", &self.minecraft_username)
            .field(
                "minecraft_access_token",
                &redacted(&self.minecraft_access_token),
            )
            .field("is_admin", &self.is_admin)
            .field("is_tech", &self.is_tech)
            .field("roles", &self.roles)
            .field("allowed_channels", &self.allowed_channels)
            .finish()
    }
}

impl std::fmt::Debug for LauncherConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LauncherConfig")
            .field("portal_url", &self.portal_url)
            .field("selected_channel", &self.selected_channel)
            .field("allocated_ram_gb", &self.allocated_ram_gb)
            .field("game_dir", &self.game_dir)
            .field("game_dir_configured", &self.game_dir_configured)
            .field(
                "game_dir_preexisting_entries",
                &self.game_dir_preexisting_entries,
            )
            .field("java_path", &self.java_path)
            .field("java_args", &self.java_args)
            .field("disabled_client_mods", &self.disabled_client_mods)
            .field("custom_client_mods", &self.custom_client_mods)
            .field("custom_shader_packs", &self.custom_shader_packs)
            .field("custom_resource_packs", &self.custom_resource_packs)
            .field("no_sync", &self.no_sync)
            .field("external_images", &self.external_images)
            .field("discord_presence", &self.discord_presence)
            .field("close_on_game_start", &self.close_on_game_start)
            .field("tray_on_game_start", &self.tray_on_game_start)
            .field("minimize_to_tray", &self.minimize_to_tray)
            .field("skip_auto_join", &self.skip_auto_join)
            .field("separate_music_audio", &self.separate_music_audio)
            .field("token", &redacted(&self.token))
            .field("refresh_token", &redacted(&self.refresh_token))
            .field(
                "minecraft_access_token",
                &redacted(&self.minecraft_access_token),
            )
            .field("session_portal_url", &self.session_portal_url)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RendererUserProfile {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discord_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discord_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minecraft_uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minecraft_username: Option<String>,
    pub is_admin: bool,
    pub is_tech: bool,
    pub roles: Vec<String>,
    pub allowed_channels: Vec<String>,
}

impl From<&UserProfile> for RendererUserProfile {
    fn from(u: &UserProfile) -> Self {
        Self {
            id: u.id.clone(),
            name: u.name.clone(),
            discord_id: u.discord_id.clone(),
            discord_tag: u.discord_tag.clone(),
            minecraft_uuid: u.minecraft_uuid.clone(),
            minecraft_username: u.minecraft_username.clone(),
            is_admin: u.is_admin,
            is_tech: u.is_tech,
            roles: u.roles.clone(),
            allowed_channels: u.allowed_channels.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OnlineMinecraftPlayer {
    pub uuid: String,
    pub username: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum MinecraftServerState {
    Starting,
    Online,
    Stopping,
    Offline,
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PresenceFreshness {
    Live,
    Stale,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ServerStateInfo {
    pub state: MinecraftServerState,
    pub management_connected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ServerPlayersInfo {
    pub online: Option<u32>,
    pub list: Vec<OnlineMinecraftPlayer>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ServerPresenceInfo {
    pub freshness: PresenceFreshness,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    pub server: ServerStateInfo,
    pub players: ServerPlayersInfo,
    pub presence: ServerPresenceInfo,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SelectedChannel {
    Stable,
    Beta,
    Dev,
}

impl SelectedChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
            Self::Dev => "dev",
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LauncherConfig {
    pub portal_url: String,
    pub selected_channel: SelectedChannel,
    pub allocated_ram_gb: f64,
    pub game_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_dir_configured: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_dir_preexisting_entries: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub java_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub java_args: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_client_mods: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_client_mods: Option<Vec<CustomClientMod>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_shader_packs: Option<Vec<CustomShaderPack>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_resource_packs: Option<Vec<CustomResourcePack>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_sync: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_images: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discord_presence: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_on_game_start: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tray_on_game_start: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimize_to_tray: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_auto_join: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separate_music_audio: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minecraft_access_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_portal_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RendererSettingsDto {
    pub portal_url: String,
    pub selected_channel: SelectedChannel,
    pub allocated_ram_gb: f64,
    pub game_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_dir_configured: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub java_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub java_args: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_client_mods: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_client_mods: Option<Vec<CustomClientMod>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_sync: Option<bool>,
    pub external_images: bool,
    pub discord_presence: bool,
    pub close_on_game_start: bool,
    pub tray_on_game_start: bool,
    pub minimize_to_tray: bool,
    pub skip_auto_join: bool,
    pub separate_music_audio: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSettingsDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portal_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_channel: Option<SelectedChannel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allocated_ram_gb: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_sync: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub java_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub java_args: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_images: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discord_presence: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_on_game_start: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tray_on_game_start: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimize_to_tray: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_auto_join: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separate_music_audio: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryStatus {
    pub game_dir: String,
    pub is_configured: bool,
    pub default_game_dir: String,
    pub default_is_app_storage: bool,
    pub exists: bool,
    pub has_installation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryValidationResult {
    pub valid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DirectoryMovePhase {
    Preparing,
    Moving,
    Verifying,
    Cleaning,
    Complete,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryMoveProgress {
    pub phase: DirectoryMovePhase,
    pub files_completed: u64,
    pub total_files: u64,
    pub bytes_completed: u64,
    pub total_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_file: Option<String>,
    pub percent: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryMoveResult {
    pub success: bool,
    pub game_dir: String,
    pub previous_game_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GameFilesRemovalPlanDto {
    pub game_dir: String,
    pub total_bytes: u64,
    pub is_default_folder: bool,
    pub entries: Vec<String>,
    pub leftover_entries: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GameFilesRemovalResultDto {
    pub cancelled: bool,
    pub game_dir: String,
    pub freed_bytes: u64,
    pub removed_entries: u64,
    pub failed_entries: Vec<String>,
    pub leftover_entries: u64,
    pub folder_removed: bool,
    pub settings_reset: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_reset_skipped: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_out_warning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_sync_turned_off: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CustomClientMod {
    pub filename: String,
    pub enabled: bool,
    pub added_at: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CustomShaderPack {
    pub filename: String,
    pub added_at: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CustomResourcePack {
    pub filename: String,
    pub added_at: String,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ResourcePackSource {
    Pack,
    Custom,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ResourcePackCompatibility {
    Compatible,
    Old,
    New,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResourcePackEntry {
    pub filename: String,
    pub source: ResourcePackSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub enabled: bool,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compatibility: Option<ResourcePackCompatibility>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResourcePackListing {
    pub packs: Vec<ResourcePackEntry>,
    pub options_readable: bool,
    pub game_options_exist: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ModSide {
    Client,
    Server,
    Both,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ModSource {
    Official,
    Custom,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ModKind {
    Mod,
    Shaderpack,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModCatalogEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub side: ModSide,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub categories: Option<Vec<String>>,
    pub source: ModSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ModKind>,
    pub enabled: bool,
    pub can_disable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SyncStatus {
    Idle,
    Checking,
    Downloading,
    Verifying,
    Staging,
    Repairing,
    Complete,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncProgress {
    pub status: SyncStatus,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_file: Option<String>,
    pub files_completed: u64,
    pub total_files: u64,
    pub percent: f64,
    pub bytes_downloaded: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RequiredResourcePack {
    pub id: String,
    pub filename: String,
    pub path: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseLaunchConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_connect: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_resource_packs: Option<Vec<RequiredResourcePack>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LoaderSpec {
    #[serde(rename = "type")]
    pub loader_type: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MinecraftRuntimeDefinition {
    pub minecraft: String,
    pub loader: LoaderSpec,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseDescriptor {
    pub minecraft: String,
    pub loader: LoaderSpec,
    pub schema_version: u32,
    pub pack: String,
    pub version: String,
    pub minimum_launcher_version: String,
    pub protocol: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_commit: Option<String>,
    pub created: String,
    pub client_manifest: String,
    pub server_manifest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_mods: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_files: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<ReleaseLaunchConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_generation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstalledRuntimeInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub minecraft: String,
    pub loader: LoaderSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<ReleaseLaunchConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SyncResult {
    pub success: bool,
    pub version: String,
    pub pack_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<ReleaseDescriptor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<InstalledRuntimeInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppliedConfigPatchState {
    pub revision: u64,
    pub applied_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InstalledFileEntry {
    pub sha256: String,
    pub size: u64,
    pub policy: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InstallationState {
    pub pack: String,
    pub version: String,
    pub installed_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_generation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_resource_packs: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_config_patches: Option<BTreeMap<String, AppliedConfigPatchState>>,
    pub files: BTreeMap<String, InstalledFileEntry>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum GameLogLevel {
    Info,
    Warn,
    Error,
    Chat,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GameLogEntry {
    pub timestamp: String,
    pub level: GameLogLevel,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LogBatch {
    pub batch_id: u64,
    pub entries: Vec<GameLogEntry>,
    pub dropped: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LaunchBlockReason {
    Login,
    Session,
    Link,
    Minecraft,
    Expired,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LaunchReadiness {
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<LaunchBlockReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl LaunchReadiness {
    pub fn ready() -> Self {
        Self {
            ready: true,
            reason: None,
            message: None,
        }
    }

    pub fn blocked(reason: LaunchBlockReason, message: impl Into<String>) -> Self {
        Self {
            ready: false,
            reason: Some(reason),
            message: Some(message.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum UpdateSource {
    Github,
    Store,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LauncherUpdateInfo {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    pub source: UpdateSource,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum KnownLocationId {
    GameDir,
    ModsDir,
    ResourcePacksDir,
    LogsDir,
    LauncherLog,
    MinecraftLog,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthStorageBackend {
    WindowsDpapi,
    LinuxKeyring,
    MacosKeychain,
    SessionOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuthStorageStatusDto {
    pub backend: AuthStorageBackend,
    pub session_only: bool,
    pub persistence_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_persisted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_persistence_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_cleanup_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClearCredentialsResult {
    pub success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub deleted_target: bool,
    pub deleted_temp: bool,
    pub durably_invalidated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_record_ineligible: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CosmeticImageResult {
    pub data_url: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticExportResult {
    pub path: String,
    pub size_bytes: u64,
    pub file_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticUploadResult {
    pub id: String,
    pub expires_at: String,
    pub size_bytes: u64,
    pub file_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FolderStorageEntry {
    pub name: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GameDirStorageReport {
    pub game_dir: String,
    pub exists: bool,
    pub total_bytes: u64,
    pub top_folders: Vec<FolderStorageEntry>,
    pub other_bytes: u64,
    pub other_folder_count: usize,
    pub root_files_bytes: u64,
}
