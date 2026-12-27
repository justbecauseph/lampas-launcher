use std::collections::HashSet;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::LazyLock;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName};
use thiserror::Error;
use url::Url;

use super::portal_policy::{PortalPolicy, is_approved_remote_host, is_exact_loopback_host};

pub const DEFAULT_MAX_REDIRECTS: usize = 4;

const SENSITIVE_REQUEST_HEADERS: &[&str] = &[
    "authorization",
    "cookie",
    "proxy-authorization",
    "x-api-key",
    "x-auth-token",
];

pub const PUBLIC_METADATA_HOSTS: &[&str] = &[
    "launchermeta.mojang.com",
    "piston-meta.mojang.com",
    "resources.download.minecraft.net",
    "libraries.minecraft.net",
    "meta.fabricmc.net",
    "maven.fabricmc.net",
    "api.modrinth.com",
];

pub const ARTIFACT_HOSTS: &[&str] = &[
    "storage.railway.app",
    "t3.storageapi.dev",
    "cdn.modrinth.com",
    "api.modrinth.com",
    "edge.forgecdn.net",
    "mediafilez.forgecdn.net",
    "libraries.minecraft.net",
    "piston-meta.mojang.com",
    "piston-data.mojang.com",
    "resources.download.minecraft.net",
    "maven.fabricmc.net",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    PortalAuth,
    PublicMetadata,
    Artifact,
    Cosmetic,
    ReleaseCheck,
}

#[derive(Debug, Clone)]
pub struct TransportPolicyOptions {
    pub kind: TransportKind,
    pub approved_origins: Vec<String>,
    pub max_redirects: Option<usize>,
    pub timeout_secs: Option<u64>,
}

impl TransportPolicyOptions {
    pub fn new(kind: TransportKind) -> Self {
        Self {
            kind,
            approved_origins: Vec::new(),
            max_redirects: None,
            timeout_secs: None,
        }
    }
}

#[derive(Debug, Error)]
pub enum TransportPolicyError {
    #[error("[TransportPolicy] {0}")]
    Policy(String),
    #[error("[TransportPolicy] Redirect from '{from}' to '{}' is not permitted.", location.as_deref().unwrap_or("unknown"))]
    Redirect {
        status: u16,
        from: String,
        location: Option<String>,
    },
    #[error("[PortalRedirectPolicy] Authenticated metadata endpoint '{endpoint_url}' rejected redirect ({status}) to '{}'", location.as_deref().unwrap_or("unknown"))]
    PortalRedirect {
        status: u16,
        location: Option<String>,
        endpoint_url: String,
    },
    #[error("[TransportPolicy] Transport error: {0}")]
    Transport(String),
}

fn normalized_origin(raw: &str) -> Result<String, TransportPolicyError> {
    let parsed = Url::parse(raw)
        .map_err(|_| TransportPolicyError::Policy(format!("Invalid approved origin '{raw}'.")))?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(TransportPolicyError::Policy(format!(
            "Approved origin '{raw}' must use HTTP or HTTPS."
        )));
    }
    let host = parsed.host_str().unwrap_or("");
    if scheme == "http" && !is_exact_loopback_host(host) {
        return Err(TransportPolicyError::Policy(
            "HTTP approved origins are limited to exact loopback fixtures.".to_string(),
        ));
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(TransportPolicyError::Policy(format!(
            "Approved origin '{raw}' must contain only scheme, host and port."
        )));
    }
    Ok(parsed.origin().ascii_serialization().to_ascii_lowercase())
}

fn is_private_ipv4(v4: Ipv4Addr) -> bool {
    let octets = v4.octets();
    octets[0] == 0
        || octets[0] == 10
        || octets[0] == 127
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
        || (octets[0] == 169 && octets[1] == 254)
        || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 168)
}

pub fn is_private_ip_literal(hostname: &str) -> bool {
    let host = hostname
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();

    if let Ok(v4) = host.parse::<Ipv4Addr>() {
        return is_private_ipv4(v4);
    }

    if let Ok(v6) = host.parse::<Ipv6Addr>() {
        if let Some(mapped) = v6.to_ipv4_mapped() {
            return is_private_ipv4(mapped);
        }
        let segs = v6.segments();
        return v6.is_unspecified()
            || v6.is_loopback()
            || (segs[0] & 0xfe00) == 0xfc00
            || (segs[0] & 0xffc0) == 0xfe80;
    }

    if !host.contains(':') {
        return false;
    }
    host == "::"
        || host == "::1"
        || host.starts_with("fc")
        || host.starts_with("fd")
        || host.starts_with("fe8")
        || host.starts_with("fe9")
        || host.starts_with("fea")
        || host.starts_with("feb")
}

fn host_matches_suffix(hostname: &str, suffix: &str) -> bool {
    hostname == suffix || hostname.ends_with(&format!(".{suffix}"))
}

fn is_approved_host(url: &Url, kind: TransportKind) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    let hostname = url.host_str().unwrap_or("").to_ascii_lowercase();
    if kind == TransportKind::ReleaseCheck {
        return hostname == "api.github.com" || hostname == "displaycatalog.mp.microsoft.com";
    }
    if is_approved_remote_host(&hostname) {
        return true;
    }
    match kind {
        TransportKind::PortalAuth => false,
        TransportKind::PublicMetadata => PUBLIC_METADATA_HOSTS.contains(&hostname.as_str()),
        TransportKind::Artifact => {
            ARTIFACT_HOSTS.contains(&hostname.as_str())
                || host_matches_suffix(&hostname, "t3.storageapi.dev")
                || host_matches_suffix(&hostname, "storage.railway.app")
                || host_matches_suffix(&hostname, "modrinth.com")
                || host_matches_suffix(&hostname, "forgecdn.net")
        }
        TransportKind::Cosmetic => {
            ARTIFACT_HOSTS.contains(&hostname.as_str())
                || hostname == "sessionserver.mojang.com"
                || hostname == "textures.minecraft.net"
                || host_matches_suffix(&hostname, "lampas.town")
                || host_matches_suffix(&hostname, "modrinth.com")
                || host_matches_suffix(&hostname, "forgecdn.net")
        }
        TransportKind::ReleaseCheck => false,
    }
}

fn is_allowed_url(
    url: &Url,
    options: &TransportPolicyOptions,
    approved_origins: &HashSet<String>,
) -> bool {
    let origin = url.origin().ascii_serialization().to_ascii_lowercase();
    let host = url.host_str().unwrap_or("");
    if approved_origins.contains(&origin) && is_exact_loopback_host(host) {
        return !PortalPolicy::is_packaged_production();
    }
    if is_exact_loopback_host(host) {
        return PortalPolicy::is_loopback_allowed();
    }
    if is_private_ip_literal(host) {
        return false;
    }
    if approved_origins.contains(&origin) {
        return true;
    }
    is_approved_host(url, options.kind)
}

pub fn validate_transport_url(
    raw_url: &str,
    options: &TransportPolicyOptions,
) -> Result<Url, TransportPolicyError> {
    let parsed = Url::parse(raw_url).map_err(|_| {
        TransportPolicyError::Policy(format!("Malformed {:?} URL '{raw_url}'.", options.kind))
    })?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(TransportPolicyError::Policy(format!(
            "{:?} URL must not contain embedded credentials.",
            options.kind
        )));
    }
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(TransportPolicyError::Policy(format!(
            "{:?} URL must use HTTP or HTTPS.",
            options.kind
        )));
    }
    let approved_origins: HashSet<String> = options
        .approved_origins
        .iter()
        .map(|s| normalized_origin(s))
        .collect::<Result<_, _>>()?;
    if !is_allowed_url(&parsed, options, &approved_origins) {
        return Err(TransportPolicyError::Policy(format!(
            "{:?} destination '{}' is not approved.",
            options.kind,
            parsed.origin().ascii_serialization()
        )));
    }
    Ok(parsed)
}

fn without_sensitive_headers(headers: &HeaderMap) -> HeaderMap {
    let mut out = headers.clone();
    for name in SENSITIVE_REQUEST_HEADERS {
        if let Ok(hn) = HeaderName::from_bytes(name.as_bytes()) {
            out.remove(hn);
        }
    }
    out
}

static NO_REDIRECT_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .expect("transport policy HTTP client")
});

pub async fn fetch_with_redirect_policy(
    raw_url: &str,
    init_headers: Option<HeaderMap>,
    options: &TransportPolicyOptions,
) -> Result<reqwest::Response, TransportPolicyError> {
    if let Some(secs) = options.timeout_secs
        && secs != 30
    {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(secs))
            .build()
            .map_err(|e| TransportPolicyError::Transport(e.to_string()))?;
        return fetch_with_client_and_redirect_policy(&client, raw_url, init_headers, options)
            .await;
    }

    fetch_with_client_and_redirect_policy(&NO_REDIRECT_CLIENT, raw_url, init_headers, options).await
}

/// Fetches `raw_url` using a caller-supplied `Policy::none()` `reqwest::Client`,
/// validating every redirect hop against `options` and stripping sensitive headers.
pub async fn fetch_with_client_and_redirect_policy(
    no_redirect_client: &reqwest::Client,
    raw_url: &str,
    init_headers: Option<HeaderMap>,
    options: &TransportPolicyOptions,
) -> Result<reqwest::Response, TransportPolicyError> {
    let approved_origins: HashSet<String> = options
        .approved_origins
        .iter()
        .map(|s| normalized_origin(s))
        .collect::<Result<_, _>>()?;

    let mut current = validate_transport_url(raw_url, options)?;
    let raw_headers = init_headers.unwrap_or_default();
    let mut headers = if options.kind == TransportKind::PortalAuth {
        raw_headers
    } else {
        without_sensitive_headers(&raw_headers)
    };
    let max_redirects = options.max_redirects.unwrap_or(DEFAULT_MAX_REDIRECTS);

    for redirect_count in 0.. {
        let resp = no_redirect_client
            .get(current.as_str())
            .headers(headers.clone())
            .send()
            .await
            .map_err(|e| TransportPolicyError::Transport(e.to_string()))?;

        let status = resp.status().as_u16();
        if !(300..400).contains(&status) {
            return Ok(resp);
        }

        let location = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        if options.kind == TransportKind::PortalAuth {
            return Err(TransportPolicyError::PortalRedirect {
                status,
                location,
                endpoint_url: current.to_string(),
            });
        }
        let Some(loc) = location else {
            return Err(TransportPolicyError::Redirect {
                status,
                from: current.to_string(),
                location: None,
            });
        };
        if redirect_count >= max_redirects {
            return Err(TransportPolicyError::Policy(format!(
                "Redirect limit exceeded for {raw_url}."
            )));
        }

        let next_url = current
            .join(&loc)
            .map_err(|_| TransportPolicyError::Redirect {
                status,
                from: current.to_string(),
                location: Some(loc.clone()),
            })?;
        let next = validate_transport_url(next_url.as_str(), options)?;
        if !is_allowed_url(&next, options, &approved_origins) {
            return Err(TransportPolicyError::Redirect {
                status,
                from: current.to_string(),
                location: Some(next.to_string()),
            });
        }

        if next.origin() != current.origin() || options.kind == TransportKind::Artifact {
            headers = without_sensitive_headers(&headers);
        }
        current = next;
    }

    unreachable!()
}
