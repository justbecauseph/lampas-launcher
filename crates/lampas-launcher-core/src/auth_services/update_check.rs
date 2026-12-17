use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde_json::Value;

use crate::platform_win::get_current_package_family_name;
use crate::types::{LauncherUpdateInfo, UpdateSource};

use super::{build_no_redirect_client, read_response_bytes_capped};

pub const STORE_PRODUCT_ID: &str = "9P9WWSV7L7RS";
pub const STORE_APP_URI: &str = "ms-windows-store://pdp/?ProductId=9P9WWSV7L7RS";
pub const STORE_PACKAGE_IDENTITY_PREFIX: &str = "59450PUPProgGuild.LampasLauncher_";
pub const STORE_CATALOG_API: &str = "https://displaycatalog.mp.microsoft.com/v7.0/products?bigIds=9P9WWSV7L7RS&market=US&languages=en-US";
pub const GITHUB_RELEASES_API: &str =
    "https://api.github.com/repos/justbecauseph/lampas-launcher/releases/latest";
pub const RELEASE_PAGE_PREFIX: &str = "https://github.com/justbecauseph/lampas-launcher/releases/";
pub const DOWNLOAD_PREFIX: &str =
    "https://github.com/justbecauseph/lampas-launcher/releases/download/";

pub const CHECK_INTERVAL_MS: u64 = 6 * 60 * 60 * 1000;
pub const UPDATE_MAX_BYTES: usize = 512 * 1024;
pub const UPDATE_TIMEOUT: Duration = Duration::from_secs(15);

pub type Semver = [u32; 3];

pub fn parse_semver(raw: &str) -> Option<Semver> {
    let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let mut parts = trimmed.split('.');
    let a = parts.next()?.parse::<u32>().ok()?;
    let b = parts.next()?.parse::<u32>().ok()?;
    let c = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some([a, b, c])
}

pub fn is_newer(candidate: Semver, current: Semver) -> bool {
    candidate > current
}

pub fn parse_store_package_version(package_full_name: &str) -> Option<Semver> {
    if !package_full_name.starts_with(STORE_PACKAGE_IDENTITY_PREFIX) {
        return None;
    }
    let ver_part = package_full_name.split('_').nth(1)?.trim();
    let nums: Vec<u32> = ver_part
        .split('.')
        .map(|s| s.parse::<u32>().ok())
        .collect::<Option<Vec<_>>>()?;
    if nums.len() == 3 || nums.len() == 4 {
        Some([nums[0], nums[1], nums[2]])
    } else {
        None
    }
}

pub fn decode_windows_packed_version(raw: u64) -> Semver {
    [
        ((raw >> 48) & 0xffff) as u32,
        ((raw >> 32) & 0xffff) as u32,
        ((raw >> 16) & 0xffff) as u32,
    ]
}

fn pick_asset_matches(name: &str, platform: &str, portable: bool) -> bool {
    match platform {
        "windows" => {
            if portable {
                name.starts_with("LampasLauncher-") && name.ends_with("-Windows.exe")
            } else {
                name.starts_with("LampasLauncher-Setup-") && name.ends_with(".exe")
            }
        }
        "linux" => name.starts_with("LampasLauncher-") && name.ends_with("-Linux.AppImage"),
        _ => false,
    }
}

pub fn interpret_latest_release(
    payload: &Value,
    current_version: &str,
    platform: &str,
    portable: bool,
) -> Option<LauncherUpdateInfo> {
    let obj = payload.as_object()?;
    if obj.get("draft").and_then(Value::as_bool) == Some(true)
        || obj.get("prerelease").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let latest = parse_semver(obj.get("tag_name")?.as_str()?)?;
    let current = parse_semver(current_version)?;
    if !is_newer(latest, current) {
        return None;
    }

    let release_url = obj
        .get("html_url")
        .and_then(Value::as_str)
        .filter(|u| u.starts_with(RELEASE_PAGE_PREFIX))
        .map(str::to_string)
        .unwrap_or_else(|| format!("{RELEASE_PAGE_PREFIX}latest"));

    let mut download_url = release_url.clone();
    if let Some(assets) = obj.get("assets").and_then(Value::as_array) {
        for asset in assets {
            if let (Some(name), Some(url)) = (
                asset.get("name").and_then(Value::as_str),
                asset.get("browser_download_url").and_then(Value::as_str),
            ) && pick_asset_matches(name, platform, portable)
                && url.starts_with(DOWNLOAD_PREFIX)
            {
                download_url = url.to_string();
                break;
            }
        }
    }

    Some(LauncherUpdateInfo {
        version: format!("{}.{}.{}", latest[0], latest[1], latest[2]),
        release_url: Some(release_url),
        download_url: Some(download_url),
        source: UpdateSource::Github,
    })
}

pub fn interpret_store_catalog(
    payload: &Value,
    current_version: &str,
    arch: &str,
) -> Option<LauncherUpdateInfo> {
    let current = parse_semver(current_version)?;
    let products = payload.get("Products")?.as_array()?;
    let product = products.iter().find(|p| {
        p.get("ProductId")
            .and_then(Value::as_str)
            .is_some_and(|id| id.eq_ignore_ascii_case(STORE_PRODUCT_ID))
    })?;
    let skus = product.get("DisplaySkuAvailabilities")?.as_array()?;

    let mut best: Option<Semver> = None;
    for entry in skus {
        let Some(avails) = entry.get("Availabilities").and_then(Value::as_array) else {
            continue;
        };
        let installable = avails.iter().any(|a| {
            a.get("Actions")
                .and_then(Value::as_array)
                .is_some_and(|acts| {
                    acts.iter()
                        .any(|x| matches!(x.as_str(), Some("Purchase" | "Fulfill")))
                })
        });
        if !installable {
            continue;
        }
        let Some(packages) = entry
            .pointer("/Sku/Properties/Packages")
            .and_then(Value::as_array)
        else {
            continue;
        };
        for pkg in packages {
            let Some(full_name) = pkg.get("PackageFullName").and_then(Value::as_str) else {
                continue;
            };
            let Some(candidate) = parse_store_package_version(full_name) else {
                continue;
            };
            let arch_ok = if let Some(archs) = pkg.get("Architectures").and_then(Value::as_array) {
                if archs.is_empty() {
                    true
                } else {
                    archs.iter().any(|a| {
                        a.as_str().is_some_and(|s| {
                            s.eq_ignore_ascii_case("neutral") || s.eq_ignore_ascii_case(arch)
                        })
                    })
                }
            } else {
                full_name.split('_').nth(2).is_some_and(|s| {
                    s.eq_ignore_ascii_case("neutral") || s.eq_ignore_ascii_case(arch)
                })
            };
            if !arch_ok {
                continue;
            }
            if best.is_none_or(|b| is_newer(candidate, b)) {
                best = Some(candidate);
            }
        }
    }

    let best = best?;
    if !is_newer(best, current) {
        return None;
    }
    Some(LauncherUpdateInfo {
        version: format!("{}.{}.{}", best[0], best[1], best[2]),
        release_url: None,
        download_url: None,
        source: UpdateSource::Store,
    })
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub struct LauncherUpdateChecker {
    current_version: String,
    store_catalog_url: String,
    github_releases_url: String,
    is_windows_store: bool,
    cache: Mutex<(u64, Option<LauncherUpdateInfo>)>,
    client: reqwest::Client,
}

impl LauncherUpdateChecker {
    pub fn new(current_version: impl Into<String>) -> Self {
        let is_store = get_current_package_family_name()
            .is_some_and(|pfn| pfn.starts_with(STORE_PACKAGE_IDENTITY_PREFIX));
        let client = build_no_redirect_client(UPDATE_TIMEOUT).expect("update checker HTTP client");
        Self {
            current_version: current_version.into(),
            store_catalog_url: STORE_CATALOG_API.to_string(),
            github_releases_url: GITHUB_RELEASES_API.to_string(),
            is_windows_store: is_store,
            cache: Mutex::new((0, None)),
            client,
        }
    }

    pub fn with_urls(
        mut self,
        is_windows_store: bool,
        store_catalog_url: impl Into<String>,
        github_releases_url: impl Into<String>,
    ) -> Self {
        self.is_windows_store = is_windows_store;
        self.store_catalog_url = store_catalog_url.into();
        self.github_releases_url = github_releases_url.into();
        self
    }

    pub async fn check(&self) -> Result<Option<LauncherUpdateInfo>> {
        let now = now_ms();
        {
            let guard = self.cache.lock().unwrap();
            if guard.0 > 0 && now.saturating_sub(guard.0) < CHECK_INTERVAL_MS {
                return Ok(guard.1.clone());
            }
        }

        let url = if self.is_windows_store {
            &self.store_catalog_url
        } else {
            &self.github_releases_url
        };
        let accept = if self.is_windows_store {
            "application/json"
        } else {
            "application/vnd.github+json"
        };

        let resp = self
            .client
            .get(url)
            .header("Accept", accept)
            .header("User-Agent", "Lampas-Launcher")
            .send()
            .await?;

        if !resp.status().is_success() {
            return Ok(None);
        }

        let bytes = read_response_bytes_capped(resp, UPDATE_MAX_BYTES).await?;
        let payload: Value = serde_json::from_slice(&bytes)?;

        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        let platform = if cfg!(windows) { "windows" } else { "linux" };
        let portable = std::env::var_os("PORTABLE_EXECUTABLE_FILE").is_some();

        let result = if self.is_windows_store {
            interpret_store_catalog(&payload, &self.current_version, arch)
        } else {
            interpret_latest_release(&payload, &self.current_version, platform, portable)
        };

        *self.cache.lock().unwrap() = (now_ms(), result.clone());
        Ok(result)
    }
}
