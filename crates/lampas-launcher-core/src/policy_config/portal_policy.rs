use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use reqwest::header::HeaderMap;
use thiserror::Error;
use url::Url;

use super::transport_policy::{TransportKind, TransportPolicyOptions, validate_transport_url};

pub const DEFAULT_PORTAL: &str = "https://dev.lampas.town";
pub const MAX_PORTAL_AUTH_RESPONSE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Error)]
pub enum PortalPolicyError {
    #[error("[PortalPolicy] {0}")]
    Policy(String),
    #[error("[PortalRedirectPolicy] Authenticated metadata endpoint '{endpoint_url}' rejected redirect ({status}) to '{}'", location.as_deref().unwrap_or("unknown"))]
    Redirect {
        status: u16,
        location: Option<String>,
        endpoint_url: String,
    },
    #[error("[WebOpeningPolicy] {0}")]
    WebOpening(String),
    #[error("[PortalPolicy] Transport error: {0}")]
    Transport(String),
}

#[derive(Debug, Clone, Default)]
pub struct DevelopmentPortalPolicy {
    pub allow_loopback: bool,
    pub allowed_remote_hosts: Vec<String>,
}

static DEV_POLICY: LazyLock<Mutex<Option<DevelopmentPortalPolicy>>> =
    LazyLock::new(|| Mutex::new(None));
static PROD_OVERRIDE: LazyLock<Mutex<Option<bool>>> = LazyLock::new(|| Mutex::new(None));

pub struct PortalPolicy;

impl PortalPolicy {
    pub fn configure_development_policy(policy: Option<DevelopmentPortalPolicy>) {
        if let Ok(mut g) = DEV_POLICY.lock() {
            *g = policy;
        }
    }

    pub fn set_production_override(is_prod: Option<bool>) {
        if let Ok(mut g) = PROD_OVERRIDE.lock() {
            *g = is_prod;
        }
    }

    pub fn reset_for_testing() {
        Self::configure_development_policy(None);
        Self::set_production_override(None);
    }

    pub fn is_packaged_production() -> bool {
        if let Ok(g) = PROD_OVERRIDE.lock()
            && let Some(v) = *g
        {
            return v;
        }
        false
    }

    pub fn is_loopback_allowed() -> bool {
        if Self::is_packaged_production() {
            return false;
        }
        DEV_POLICY
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|p| p.allow_loopback))
            .unwrap_or(false)
    }

    pub fn is_approved_remote_host(hostname: &str) -> bool {
        let lower = hostname.to_ascii_lowercase();
        if lower == "lampas.town" || lower.ends_with(".lampas.town") {
            return true;
        }
        if Self::is_packaged_production() {
            return false;
        }
        if let Ok(g) = DEV_POLICY.lock()
            && let Some(policy) = g.as_ref()
            && policy
                .allowed_remote_hosts
                .iter()
                .any(|h| h.eq_ignore_ascii_case(&lower))
        {
            return true;
        }
        if let Ok(env_hosts) = std::env::var("LAMPAS_ALLOWED_PORTAL_HOSTS")
            && env_hosts
                .split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .any(|h| !h.is_empty() && h == lower)
        {
            return true;
        }
        false
    }
}

pub fn is_exact_loopback_host(hostname: &str) -> bool {
    let lower = hostname.to_ascii_lowercase();
    lower == "127.0.0.1" || lower == "localhost" || lower == "::1" || lower == "[::1]"
}

pub fn is_approved_remote_host(hostname: &str) -> bool {
    PortalPolicy::is_approved_remote_host(hostname)
}

fn url_origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

pub fn normalize_portal_url(url: Option<&str>) -> Result<String, PortalPolicyError> {
    let mut raw = url.unwrap_or(DEFAULT_PORTAL).trim().to_string();
    if raw.is_empty() {
        raw = DEFAULT_PORTAL.to_string();
    }

    if raw.bytes().any(|b| b <= 0x1f || b == 0x7f) {
        return Err(PortalPolicyError::Policy(
            "Portal URL contains invalid control characters.".to_string(),
        ));
    }

    let has_scheme = raw.split_once("://").is_some_and(|(s, _)| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'.' || b == b'-')
    });
    if !has_scheme {
        let is_loopback_candidate = raw.starts_with("127.0.0.1")
            || raw.starts_with("localhost")
            || raw.starts_with("[::1]");
        raw = if is_loopback_candidate {
            format!("http://{raw}")
        } else {
            format!("https://{raw}")
        };
    }

    let mut parsed =
        Url::parse(&raw).map_err(|e| PortalPolicyError::Policy(format!("Malformed URL: {e}")))?;

    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(PortalPolicyError::Policy(format!(
            "Unsupported protocol '{scheme}:'. Portal endpoints require HTTP or HTTPS."
        )));
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(PortalPolicyError::Policy(
            "Portal URL must not contain embedded user credentials.".to_string(),
        ));
    }

    if parsed.query().is_some_and(|q| !q.is_empty()) {
        return Err(PortalPolicyError::Policy(
            "Portal URL must not contain query parameters.".to_string(),
        ));
    }

    if parsed.fragment().is_some_and(|f| !f.is_empty()) {
        return Err(PortalPolicyError::Policy(
            "Portal URL must not contain hash fragments.".to_string(),
        ));
    }

    if !parsed.path().is_empty() && parsed.path() != "/" {
        return Err(PortalPolicyError::Policy(format!(
            "Portal URL must not contain path components ('{}').",
            parsed.path()
        )));
    }

    let hostname = parsed.host_str().unwrap_or("").to_string();
    if is_exact_loopback_host(&hostname) {
        if !PortalPolicy::is_loopback_allowed() {
            return Err(PortalPolicyError::Policy(format!(
                "Loopback portal destination '{hostname}' is not permitted without explicit development policy."
            )));
        }
        return Ok(url_origin(&parsed));
    }

    if scheme == "http" {
        if is_approved_remote_host(&hostname) {
            let _ = parsed.set_scheme("https");
            return Ok(url_origin(&parsed));
        }
        return Err(PortalPolicyError::Policy(format!(
            "Remote portal destination '{hostname}' must use HTTPS."
        )));
    }

    if !is_approved_remote_host(&hostname) {
        return Err(PortalPolicyError::Policy(format!(
            "Remote portal host '{hostname}' is not an approved Lampas Portal destination."
        )));
    }

    Ok(url_origin(&parsed))
}

pub fn validate_web_url(url_str: &str) -> Result<String, PortalPolicyError> {
    let trimmed = url_str.trim();
    if trimmed.is_empty() {
        return Err(PortalPolicyError::WebOpening(
            "Web URL must be a non-empty string.".to_string(),
        ));
    }
    if trimmed.bytes().any(|b| b <= 0x1f || b == 0x7f) {
        return Err(PortalPolicyError::WebOpening(
            "Web URL contains invalid control characters.".to_string(),
        ));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|e| PortalPolicyError::WebOpening(format!("Malformed web URL: {e}")))?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(PortalPolicyError::WebOpening(format!(
            "Unsupported web protocol '{scheme}:'. Only HTTP and HTTPS web URLs are permitted."
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(PortalPolicyError::WebOpening(
            "Web URL must not contain embedded user credentials.".to_string(),
        ));
    }
    Ok(parsed.to_string())
}

#[derive(Debug, Clone)]
pub struct PortalFetchResponse {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

static PORTAL_FETCH_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .expect("portal fetch HTTP client")
});

pub async fn portal_fetch(
    url: &str,
    method: reqwest::Method,
    headers: Option<HeaderMap>,
    body: Option<Vec<u8>>,
) -> Result<PortalFetchResponse, PortalPolicyError> {
    let validated =
        validate_transport_url(url, &TransportPolicyOptions::new(TransportKind::PortalAuth))
            .map_err(|e| PortalPolicyError::Policy(e.to_string()))?;
    let mut req = PORTAL_FETCH_CLIENT.request(method, validated);
    if let Some(h) = headers {
        req = req.headers(h);
    }
    if let Some(b) = body {
        req = req.body(b);
    }

    let mut resp = req
        .send()
        .await
        .map_err(|e| PortalPolicyError::Transport(e.to_string()))?;

    let status = resp.status().as_u16();
    if (300..400).contains(&status) {
        let location = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        return Err(PortalPolicyError::Redirect {
            status,
            location,
            endpoint_url: url.to_string(),
        });
    }

    let resp_headers = resp.headers().clone();
    if let Some(cl) = resp.content_length()
        && cl > MAX_PORTAL_AUTH_RESPONSE_BYTES as u64
    {
        return Err(PortalPolicyError::Transport(
            "Portal auth response exceeds 1 MiB limit.".to_string(),
        ));
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| PortalPolicyError::Transport(e.to_string()))?
    {
        if bytes.len() + chunk.len() > MAX_PORTAL_AUTH_RESPONSE_BYTES {
            return Err(PortalPolicyError::Transport(
                "Portal auth response exceeds 1 MiB limit.".to_string(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }

    Ok(PortalFetchResponse {
        status,
        headers: resp_headers,
        body: bytes,
    })
}
