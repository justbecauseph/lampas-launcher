use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::mc_runtime::internal::{current_iso8601_utc, is_reparse_or_symlink};
use crate::mc_runtime::java_runtime::JavaRuntimeManager;
use crate::platform_win;
use crate::types::{InstallationState, LAUNCHER_VERSION, LauncherConfig, ReleaseDescriptor};

use super::scrubber::{ScrubContext, scrub_diagnostic_line};

pub const DIAGNOSTIC_SCHEMA_VERSION: u32 = 1;
const MAX_METADATA_JSON_READ_BYTES: u64 = 4 * 1024 * 1024;
const MAX_GPU_NAME_LEN: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticPackMetadata {
    pub name: Option<String>,
    pub version: Option<String>,
    pub channel: String,
    pub sync_generation: Option<String>,
    pub minecraft_version: Option<String>,
    pub loader_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticSettingsMetadata {
    pub external_images: bool,
    pub discord_presence: bool,
    pub close_on_game_start: bool,
    pub tray_on_game_start: bool,
    pub no_sync: bool,
    pub skip_auto_join: bool,
    #[serde(default)]
    pub separate_music_audio: bool,
}

/// Strictly allowlisted diagnostic metadata written to `metadata.json`.
/// Never contains `UserProfile`, `account_id`, `portal_username`, `minecraft_uuid`,
/// raw `config.json`, `credentials.enc`, or user filesystem paths.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticMetadata {
    pub schema_version: u32,
    pub generated_at: String,
    pub launcher_version: String,
    pub os: String,
    pub arch: String,
    pub is_store_package: bool,
    pub total_ram_mb: Option<u64>,
    pub allocated_ram_gb: f64,
    pub java_version: Option<u32>,
    pub java_source: String,
    pub gpu: Option<String>,
    pub pack: DiagnosticPackMetadata,
    pub custom_mod_filenames: Vec<String>,
    pub disabled_mod_ids: Vec<String>,
    pub custom_shader_filenames: Vec<String>,
    pub custom_resource_pack_filenames: Vec<String>,
    pub settings: DiagnosticSettingsMetadata,
}

fn safe_basename(raw: &str) -> Option<String> {
    let name = raw
        .rsplit(['/', '\\'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")?;
    Some(name.to_string())
}

fn read_small_regular_file(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if is_reparse_or_symlink(&meta) || !meta.is_file() || meta.len() > MAX_METADATA_JSON_READ_BYTES
    {
        return None;
    }
    fs::read_to_string(path).ok()
}

pub fn read_pack_metadata(game_dir: &Path, channel: &str) -> DiagnosticPackMetadata {
    let lampas_dir = game_dir.join(".lampas");
    let safe_lampas_dir = fs::symlink_metadata(&lampas_dir)
        .ok()
        .is_some_and(|meta| !is_reparse_or_symlink(&meta) && meta.is_dir());
    let (installation, release) = if safe_lampas_dir {
        let installation: Option<InstallationState> =
            read_small_regular_file(&lampas_dir.join("installation.json"))
                .and_then(|raw| serde_json::from_str(&raw).ok());
        let release: Option<ReleaseDescriptor> =
            read_small_regular_file(&lampas_dir.join("release.json"))
                .and_then(|raw| serde_json::from_str(&raw).ok());
        (installation, release)
    } else {
        (None, None)
    };

    let name = installation
        .as_ref()
        .map(|i| i.pack.clone())
        .or_else(|| release.as_ref().map(|r| r.pack.clone()));
    let version = installation
        .as_ref()
        .map(|i| i.version.clone())
        .or_else(|| release.as_ref().map(|r| r.version.clone()));
    let sync_generation = installation
        .as_ref()
        .and_then(|i| i.sync_generation.clone())
        .or_else(|| release.as_ref().and_then(|r| r.sync_generation.clone()));
    let minecraft_version = release.as_ref().map(|r| r.minecraft.clone());
    let loader_version = release.as_ref().map(|r| r.loader.version.clone());

    DiagnosticPackMetadata {
        name,
        version,
        channel: channel.to_string(),
        sync_generation,
        minecraft_version,
        loader_version,
    }
}

pub fn detect_total_ram_mb() -> Option<u64> {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if unsafe { GlobalMemoryStatusEx(&mut status) }.is_ok() && status.ullTotalPhys > 0 {
            return Some(status.ullTotalPhys / (1024 * 1024));
        }
        None
    }

    #[cfg(target_os = "linux")]
    {
        let raw = fs::read_to_string("/proc/meminfo").ok()?;
        parse_proc_meminfo_total_mb(&raw)
    }

    #[cfg(all(not(windows), not(target_os = "linux")))]
    {
        None
    }
}

pub fn parse_proc_meminfo_total_mb(meminfo: &str) -> Option<u64> {
    for line in meminfo.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb / 1024);
        }
    }
    None
}

static GPU_LOG_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        Regex::new(r"(?i)Graphics card #0 name:\s*(.+)$").expect("valid gpu crash regex"),
        Regex::new(r"(?i)\bOpenGL(?:\s+Renderer)?:\s*(.+)$").expect("valid opengl regex"),
        Regex::new(r"(?i)\bGL\s+Renderer:\s*(.+)$").expect("valid gl renderer regex"),
        Regex::new(r"(?i)Renderer:\s*([^\r\n]+)$").expect("valid renderer regex"),
    ]
});

/// Parses a GPU/OpenGL renderer string from redacted `latest.log` or `crash-*.txt` text.
pub fn parse_gpu_from_log_text(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        for re in GPU_LOG_PATTERNS.iter() {
            if let Some(caps) = re.captures(trimmed)
                && let Some(m) = caps.get(1)
            {
                let candidate = m.as_str().trim();
                if !candidate.is_empty() && !candidate.eq_ignore_ascii_case("unknown") {
                    let mut out = candidate.to_string();
                    if out.len() > MAX_GPU_NAME_LEN {
                        let mut end = MAX_GPU_NAME_LEN;
                        while end > 0 && !out.is_char_boundary(end) {
                            end -= 1;
                        }
                        out.truncate(end);
                    }
                    return Some(out);
                }
            }
        }
    }
    None
}

pub fn detect_os_gpu_fallback() -> Option<String> {
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Dxgi::{
            CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
        };

        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1().ok()? };
        let mut idx = 0u32;
        let mut software_fallback = None;
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(idx) } {
            idx += 1;
            if let Ok(desc) = unsafe { adapter.GetDesc1() } {
                let nul_len = desc
                    .Description
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(desc.Description.len());
                let name = String::from_utf16_lossy(&desc.Description[..nul_len])
                    .trim()
                    .to_string();
                if name.is_empty() {
                    continue;
                }
                let is_software = (desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32)) != 0;
                if !is_software {
                    return Some(name);
                }
                if software_fallback.is_none() {
                    software_fallback = Some(name);
                }
            }
        }
        software_fallback
    }

    #[cfg(target_os = "linux")]
    {
        let entries = fs::read_dir("/sys/class/drm").ok()?;
        let mut cards: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_str()?.to_string();
                if name.starts_with("card") && !name.contains('-') {
                    Some(name)
                } else {
                    None
                }
            })
            .collect();
        cards.sort();
        for card in cards {
            let dev = Path::new("/sys/class/drm").join(&card).join("device");
            let vendor = fs::read_to_string(dev.join("vendor"))
                .ok()
                .map(|s| s.trim().to_string());
            let device = fs::read_to_string(dev.join("device"))
                .ok()
                .map(|s| s.trim().to_string());
            let driver = fs::read_to_string(dev.join("uevent")).ok().and_then(|raw| {
                raw.lines()
                    .find_map(|l| l.strip_prefix("DRIVER=").map(|d| d.trim().to_string()))
            });
            if let (Some(v), Some(d)) = (vendor, device) {
                let label = match driver {
                    Some(drv) if !drv.is_empty() => format!("PCI {v}:{d} ({drv})"),
                    _ => format!("PCI {v}:{d}"),
                };
                return Some(label);
            }
        }
        None
    }

    #[cfg(all(not(windows), not(target_os = "linux")))]
    {
        None
    }
}

pub async fn probe_java_metadata(
    resolved_game_dir: &Path,
    configured_java_path: Option<&str>,
) -> (Option<u32>, String) {
    if let Some(custom_path) = configured_java_path
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let ver = JavaRuntimeManager::check_java_version(custom_path).await;
        return (ver, "custom".to_string());
    }

    let exe_name = if cfg!(windows) { "javaw.exe" } else { "java" };
    let managed = resolved_game_dir
        .join("runtime")
        .join("java-runtime-epsilon")
        .join("bin")
        .join(exe_name);
    let ver = if managed.exists() {
        let managed_str = managed.to_string_lossy().into_owned();
        JavaRuntimeManager::check_java_version(&managed_str).await
    } else {
        None
    };
    (ver, "managed".to_string())
}

pub fn build_diagnostic_metadata(
    cfg: &LauncherConfig,
    resolved_game_dir: &Path,
    java_version: Option<u32>,
    java_source: String,
    gpu_from_logs: Option<String>,
    scrub_ctx: &ScrubContext,
) -> DiagnosticMetadata {
    let pack = read_pack_metadata(resolved_game_dir, cfg.selected_channel.as_str());

    let gpu = gpu_from_logs
        .or_else(detect_os_gpu_fallback)
        .map(|raw| {
            let mut scrubbed = scrub_diagnostic_line(&raw, scrub_ctx);
            if scrubbed.len() > MAX_GPU_NAME_LEN {
                let mut end = MAX_GPU_NAME_LEN;
                while end > 0 && !scrubbed.is_char_boundary(end) {
                    end -= 1;
                }
                scrubbed.truncate(end);
            }
            scrubbed
        })
        .filter(|s| !s.trim().is_empty());

    let mut custom_mod_filenames: Vec<String> = cfg
        .custom_client_mods
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter_map(|m| safe_basename(&m.filename))
        .collect();
    custom_mod_filenames.sort();

    let mut disabled_mod_ids: Vec<String> = cfg
        .disabled_client_mods
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    disabled_mod_ids.sort();

    let mut custom_shader_filenames: Vec<String> = cfg
        .custom_shader_packs
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter_map(|s| safe_basename(&s.filename))
        .collect();
    custom_shader_filenames.sort();

    let mut custom_resource_pack_filenames: Vec<String> = cfg
        .custom_resource_packs
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter_map(|r| safe_basename(&r.filename))
        .collect();
    custom_resource_pack_filenames.sort();

    let settings = DiagnosticSettingsMetadata {
        external_images: cfg.external_images.unwrap_or(true),
        discord_presence: cfg.discord_presence.unwrap_or(false),
        close_on_game_start: cfg.close_on_game_start.unwrap_or(false),
        tray_on_game_start: cfg.tray_on_game_start.unwrap_or(false),
        no_sync: cfg.no_sync.unwrap_or(false),
        skip_auto_join: cfg.skip_auto_join.unwrap_or(false),
        separate_music_audio: cfg.separate_music_audio.unwrap_or(cfg!(windows)),
    };

    DiagnosticMetadata {
        schema_version: DIAGNOSTIC_SCHEMA_VERSION,
        generated_at: current_iso8601_utc(),
        launcher_version: LAUNCHER_VERSION.to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        is_store_package: platform_win::get_current_package_family_name().is_some(),
        total_ram_mb: detect_total_ram_mb(),
        allocated_ram_gb: cfg.allocated_ram_gb,
        java_version,
        java_source,
        gpu,
        pack,
        custom_mod_filenames,
        disabled_mod_ids,
        custom_shader_filenames,
        custom_resource_pack_filenames,
        settings,
    }
}

#[cfg(test)]
mod basename_tests {
    use super::safe_basename;

    #[test]
    fn safe_basename_splits_on_both_separators() {
        assert_eq!(
            safe_basename("C:\\Users\\bob\\mods\\a.jar").as_deref(),
            Some("a.jar")
        );
        assert_eq!(
            safe_basename("/home/bob/mods/a.jar").as_deref(),
            Some("a.jar")
        );
        assert_eq!(safe_basename("dir/"), None);
    }
}
