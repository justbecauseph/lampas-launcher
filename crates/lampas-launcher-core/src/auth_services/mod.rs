pub mod auth;
pub mod callback_page;
pub mod cosmetics;
pub mod credential_store;
pub mod discord_presence;
pub mod server_status;
pub mod session_manager;
pub mod update_check;

use anyhow::{Result, anyhow, bail};
use reqwest::redirect::Policy;
use url::Url;

use crate::policy_config::portal_policy::PortalPolicy;

pub fn build_no_redirect_client(timeout: std::time::Duration) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(Policy::none())
        .timeout(timeout)
        .build()
        .map_err(|e| anyhow!("failed to build HTTP client: {e}"))
}

pub fn normalize_portal_url(raw: &str) -> Result<String> {
    if raw.trim().is_empty() {
        bail!("Portal URL cannot be empty");
    }
    crate::policy_config::portal_policy::normalize_portal_url(Some(raw)).map_err(|e| anyhow!("{e}"))
}
pub fn validate_external_web_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("External URL contains empty, whitespace, or control characters");
    }
    let parsed = Url::parse(trimmed).map_err(|e| anyhow!("Invalid URL: {e}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("External URL must not include embedded credentials");
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow!("URL missing host"))?
        .to_ascii_lowercase();
    let is_loopback = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]");
    match parsed.scheme() {
        "https" => Ok(parsed.to_string()),
        "http" if is_loopback && PortalPolicy::is_loopback_allowed() => Ok(parsed.to_string()),
        other => bail!("Blocked external URL scheme '{other}'"),
    }
}

pub async fn read_response_bytes_capped(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    if let Some(len) = response.content_length()
        && len as usize > max_bytes
    {
        bail!("Response exceeds {max_bytes} byte limit");
    }
    let mut buf = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            bail!("Response exceeds {max_bytes} byte limit");
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}
