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

pub fn build_no_redirect_client(timeout: std::time::Duration) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(Policy::none())
        .timeout(timeout)
        .build()
        .map_err(|e| anyhow!("failed to build HTTP client: {e}"))
}

pub fn build_limited_redirect_client(
    timeout: std::time::Duration,
    max_redirects: usize,
) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(Policy::limited(max_redirects))
        .timeout(timeout)
        .build()
        .map_err(|e| anyhow!("failed to build HTTP client: {e}"))
}

pub fn normalize_portal_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Portal URL cannot be empty");
    }
    if trimmed.chars().any(|c| c.is_control()) {
        bail!("Portal URL contains control characters");
    }
    let parsed = Url::parse(trimmed).map_err(|e| anyhow!("Invalid Portal URL: {e}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("Portal URL must not include credentials");
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        bail!("Portal URL must be an origin without query or fragment");
    }
    if parsed.path() != "/" && !parsed.path().is_empty() {
        bail!("Portal URL must not include a path");
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow!("Portal URL missing host"))?
        .to_ascii_lowercase();
    let is_loopback = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]");
    match parsed.scheme() {
        "https" => {}
        "http" if is_loopback => {}
        other => bail!("Unsupported Portal URL scheme '{other}'"),
    }
    Ok(parsed.origin().ascii_serialization())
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
        "http" if is_loopback => Ok(parsed.to_string()),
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
