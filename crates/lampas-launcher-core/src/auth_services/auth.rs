use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, oneshot};
use tokio::task::JoinSet;
use url::Url;
use zeroize::Zeroize;

use crate::types::UserProfile;

use super::callback_page::{render_error_html, render_success_html};
use super::{
    build_no_redirect_client, normalize_portal_url, read_response_bytes_capped,
    validate_external_web_url,
};

pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(120);
pub const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(15);
pub const CLOSE_CAP: Duration = Duration::from_secs(1);
pub const MAX_URI_BYTES: usize = 2048;
pub const MAX_AUTH_RESPONSE_BYTES: usize = 1024 * 1024;
pub const MAX_CALLBACK_CONCURRENCY: usize = 16;
pub const MAX_CALLBACK_REQUEST_BYTES: usize = 8192;

static AUTH_HTTP_CLIENT: LazyLock<reqwest::Client> =
    LazyLock::new(|| build_no_redirect_client(EXCHANGE_TIMEOUT).expect("auth HTTP client"));

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthExchangeResult {
    pub user: UserProfile,
    pub token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub minecraft_access_token: Option<String>,
}

impl fmt::Debug for AuthExchangeResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthExchangeResult")
            .field("user", &self.user)
            .field("token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "minecraft_access_token",
                &self.minecraft_access_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl Zeroize for AuthExchangeResult {
    fn zeroize(&mut self) {
        self.token.zeroize();
        if let Some(rt) = self.refresh_token.as_mut() {
            rt.zeroize();
        }
        if let Some(mc) = self.minecraft_access_token.as_mut() {
            mc.zeroize();
        }
        if let Some(mc) = self.user.minecraft_access_token.as_mut() {
            mc.zeroize();
        }
    }
}

impl Drop for AuthExchangeResult {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerifySessionResponse {
    user: UserProfile,
}

fn is_placeholder_identity(s: &str) -> bool {
    let t = s.trim();
    t.is_empty()
        || matches!(
            t.to_ascii_lowercase().as_str(),
            "legacy-migrated" | "migrated-player" | "unknown" | "placeholder"
        )
}

fn validate_auth_user(user: &mut UserProfile, top_level_mc_token: Option<&str>) -> Result<()> {
    if user.minecraft_access_token.is_none() {
        user.minecraft_access_token = top_level_mc_token.map(str::to_string);
    }
    if is_placeholder_identity(&user.id) {
        bail!("Portal returned missing or placeholder user id");
    }
    if is_placeholder_identity(&user.name) {
        bail!("Portal returned missing or placeholder user name");
    }
    if user
        .minecraft_uuid
        .as_deref()
        .is_none_or(is_placeholder_identity)
    {
        bail!("Portal account is not linked to a Minecraft UUID");
    }
    if user
        .minecraft_username
        .as_deref()
        .is_none_or(is_placeholder_identity)
    {
        bail!("Portal account is not linked to a Minecraft username");
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCheckResult {
    pub valid: bool,
    pub cleared: bool,
    pub user: Option<UserProfile>,
    pub token: Option<String>,
    pub refresh_token: Option<String>,
}

pub type BrowserOpener =
    Arc<dyn Fn(&str) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync>;

pub fn default_browser_opener() -> BrowserOpener {
    Arc::new(|raw_url: &str| {
        let url_owned = raw_url.to_string();
        Box::pin(async move {
            let safe_url = validate_external_web_url(&url_owned)?;
            #[cfg(windows)]
            {
                crate::platform_win::shell_open_windows(&safe_url)?;
            }
            #[cfg(target_os = "macos")]
            {
                tokio::process::Command::new("open")
                    .arg(&safe_url)
                    .spawn()?;
            }
            #[cfg(all(not(windows), not(target_os = "macos")))]
            {
                tokio::process::Command::new("xdg-open")
                    .arg(&safe_url)
                    .spawn()?;
            }
            Ok(())
        })
    })
}

pub fn generate_pkce() -> (String, String) {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    (verifier, challenge)
}

pub fn generate_state() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub struct LauncherAuth {
    browser_opener: BrowserOpener,
}

impl Default for LauncherAuth {
    fn default() -> Self {
        Self::new()
    }
}

impl LauncherAuth {
    pub fn new() -> Self {
        Self {
            browser_opener: default_browser_opener(),
        }
    }

    pub fn with_browser_opener(browser_opener: BrowserOpener) -> Self {
        Self { browser_opener }
    }

    /// Starts an ephemeral 127.0.0.1:0 loopback HTTP callback server, opens the Portal login URL
    /// in the system browser (or injected opener), waits for the PKCE callback, and exchanges the code.
    /// Returns `(auth_url, join_handle)` or directly awaits completion.
    pub async fn login(&self, portal_url: &str) -> Result<AuthExchangeResult> {
        let canonical_portal = normalize_portal_url(portal_url)?;
        let (verifier, challenge) = generate_pkce();
        let state = generate_state();

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();

        let mut auth_url = Url::parse(&format!("{canonical_portal}/auth/launcher"))?;
        auth_url
            .query_pairs_mut()
            .append_pair("code_challenge", &challenge)
            .append_pair("port", &port.to_string())
            .append_pair("state", &state);

        let opener = self.browser_opener.clone();
        let auth_url_str = auth_url.to_string();

        let (tx, rx) = oneshot::channel::<Result<AuthExchangeResult>>();
        let tx = Arc::new(tokio::sync::Mutex::new(Some(tx)));
        let exchanged = Arc::new(AtomicBool::new(false));
        let expected_state = state.clone();
        let portal_clone = canonical_portal.clone();
        let verifier_clone = verifier.clone();

        let server_task = tokio::spawn(async move {
            let permits = Arc::new(Semaphore::new(MAX_CALLBACK_CONCURRENCY));
            let mut handlers: JoinSet<()> = JoinSet::new();
            loop {
                while handlers.try_join_next().is_some() {}
                let Ok(permit) = permits.clone().acquire_owned().await else {
                    break;
                };
                let accept_res = listener.accept().await;
                let (mut stream, _) = match accept_res {
                    Ok(s) => s,
                    Err(_) => break,
                };

                let tx_conn = tx.clone();
                let exchanged_conn = exchanged.clone();
                let state_conn = expected_state.clone();
                let portal_conn = portal_clone.clone();
                let verifier_conn = verifier_clone.clone();

                handlers.spawn(async move {
                    let _permit = permit;
                    let Some(raw_request) = read_request_head(&mut stream).await else {
                        return;
                    };
                    let req_text = String::from_utf8_lossy(&raw_request);
                    let mut lines = req_text.lines();
                    let request_line = match lines.next() {
                        Some(l) => l.trim_end_matches('\r'),
                        None => {
                            let _ = write_http_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                &render_error_html("Malformed request."),
                            )
                            .await;
                            return;
                        }
                    };

                    let mut parts = request_line.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let target = parts.next().unwrap_or("");

                    if method != "GET" {
                        let _ = write_http_response(
                            &mut stream,
                            405,
                            "Method Not Allowed",
                            &render_error_html("Method not allowed."),
                        )
                        .await;
                        return;
                    }
                    if target.len() > MAX_URI_BYTES {
                        let _ = write_http_response(
                            &mut stream,
                            414,
                            "URI Too Long",
                            &render_error_html("Request URI too long."),
                        )
                        .await;
                        return;
                    }

                    let mut host_header: Option<String> = None;
                    for line in lines {
                        let trimmed = line.trim_end_matches('\r');
                        if trimmed.is_empty() {
                            break;
                        }
                        if let Some((name, val)) = trimmed.split_once(':')
                            && name.eq_ignore_ascii_case("host")
                        {
                            host_header = Some(val.trim().to_ascii_lowercase());
                        }
                    }

                    let expected_ip_host = format!("127.0.0.1:{port}");
                    let expected_local_host = format!("localhost:{port}");
                    match host_header.as_deref() {
                        Some(h) if h == expected_ip_host || h == expected_local_host => {}
                        _ => {
                            let _ = write_http_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                &render_error_html("Invalid Host header."),
                            )
                            .await;
                            return;
                        }
                    }

                    let full_url = match Url::parse(&format!("http://127.0.0.1:{port}{target}")) {
                        Ok(u) => u,
                        Err(_) => {
                            let _ = write_http_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                &render_error_html("Invalid request URL."),
                            )
                            .await;
                            return;
                        }
                    };

                    if full_url.path() != "/callback" {
                        let _ = write_http_response(
                            &mut stream,
                            404,
                            "Not Found",
                            &render_error_html("Not found."),
                        )
                        .await;
                        return;
                    }

                    let params: HashMap<String, String> =
                        full_url.query_pairs().into_owned().collect();
                    let got_state = params.get("state").map(String::as_str).unwrap_or("");
                    if !constant_time_eq(got_state.as_bytes(), state_conn.as_bytes()) {
                        let _ = write_http_response(
                            &mut stream,
                            400,
                            "Bad Request",
                            &render_error_html("Invalid sign-in state."),
                        )
                        .await;
                        return;
                    }

                    if exchanged_conn.swap(true, Ordering::SeqCst) {
                        let _ = write_http_response(
                            &mut stream,
                            409,
                            "Conflict",
                            &render_error_html("This sign-in link has already been used."),
                        )
                        .await;
                        return;
                    }

                    if let Some(err_param) = params.get("error") {
                        let msg = params
                            .get("error_description")
                            .cloned()
                            .unwrap_or_else(|| err_param.clone());
                        let _ = write_http_response(
                            &mut stream,
                            400,
                            "Bad Request",
                            &render_error_html(&msg),
                        )
                        .await;
                        if let Some(sender) = tx_conn.lock().await.take() {
                            let _ = sender.send(Err(anyhow!("Portal sign-in error: {msg}")));
                        }
                        return;
                    }

                    let code = params.get("code").map(String::as_str).unwrap_or("");
                    if code.is_empty() {
                        let _ = write_http_response(
                            &mut stream,
                            400,
                            "Bad Request",
                            &render_error_html("Missing authorization code."),
                        )
                        .await;
                        if let Some(sender) = tx_conn.lock().await.take() {
                            let _ = sender.send(Err(anyhow!("Missing authorization code")));
                        }
                        return;
                    }

                    match exchange_code(&portal_conn, code, &verifier_conn).await {
                        Ok(res) => {
                            let _ =
                                write_http_response(&mut stream, 200, "OK", &render_success_html())
                                    .await;
                            if let Some(sender) = tx_conn.lock().await.take() {
                                let _ = sender.send(Ok(res));
                            }
                        }
                        Err(e) => {
                            let msg = e.to_string();
                            let _ = write_http_response(
                                &mut stream,
                                502,
                                "Bad Gateway",
                                &render_error_html(&msg),
                            )
                            .await;
                            if let Some(sender) = tx_conn.lock().await.take() {
                                let _ = sender.send(Err(e));
                            }
                        }
                    }
                });
            }
            handlers.abort_all();
        });

        if let Err(e) = (opener)(&auth_url_str).await {
            server_task.abort();
            return Err(e);
        }

        let result = tokio::time::timeout(LOGIN_TIMEOUT, rx).await;
        let _ = tokio::time::timeout(CLOSE_CAP, async {
            server_task.abort();
        })
        .await;

        match result {
            Ok(Ok(inner)) => inner,
            Ok(Err(_)) => Err(anyhow!("Auth callback channel closed unexpectedly")),
            Err(_) => Err(anyhow!(
                "Sign-in timed out after {}s",
                LOGIN_TIMEOUT.as_secs()
            )),
        }
    }

    pub async fn refresh_session(
        &self,
        portal_url: &str,
        token: Option<&str>,
        refresh_token: &str,
    ) -> Result<SessionCheckResult> {
        let canonical = normalize_portal_url(portal_url)?;
        let url = format!("{canonical}/api/v1/auth/refresh");
        let mut req = AUTH_HTTP_CLIENT.post(&url).json(&serde_json::json!({
            "refreshToken": refresh_token,
            "token": token,
        }));
        if let Some(tok) = token.filter(|t| !t.trim().is_empty()) {
            req = req.header("Authorization", format!("Bearer {tok}"));
        }
        let resp = req.send().await?;

        let status = resp.status();
        if status.is_redirection() {
            bail!("Portal redirect rejected ({status})");
        }
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Ok(SessionCheckResult {
                valid: false,
                cleared: true,
                user: None,
                token: None,
                refresh_token: None,
            });
        }
        if !status.is_success() {
            bail!("Refresh failed with HTTP {status}");
        }

        let bytes = read_response_bytes_capped(resp, MAX_AUTH_RESPONSE_BYTES).await?;
        let mut parsed: AuthExchangeResult = serde_json::from_slice(&bytes)?;
        let top_mc = parsed.minecraft_access_token.clone();
        if parsed.user.minecraft_access_token.is_none() {
            parsed.user.minecraft_access_token = top_mc.clone();
        }
        if parsed
            .user
            .minecraft_uuid
            .as_deref()
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            return Ok(SessionCheckResult {
                valid: false,
                cleared: true,
                user: None,
                token: None,
                refresh_token: None,
            });
        }

        validate_auth_user(&mut parsed.user, top_mc.as_deref())?;

        Ok(SessionCheckResult {
            valid: true,
            cleared: false,
            user: Some(parsed.user.clone()),
            token: Some(std::mem::take(&mut parsed.token)),
            refresh_token: parsed.refresh_token.take(),
        })
    }

    pub async fn verify_session(
        &self,
        portal_url: &str,
        token: &str,
    ) -> Result<SessionCheckResult> {
        let canonical = normalize_portal_url(portal_url)?;
        let url = format!("{canonical}/api/v1/auth/verify");
        let resp = AUTH_HTTP_CLIENT
            .post(&url)
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await?;

        let status = resp.status();
        if status.is_redirection() {
            bail!("Portal redirect rejected ({status})");
        }
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Ok(SessionCheckResult {
                valid: false,
                cleared: true,
                user: None,
                token: None,
                refresh_token: None,
            });
        }
        if !status.is_success() {
            bail!("Verify failed with HTTP {status}");
        }

        let bytes = read_response_bytes_capped(resp, MAX_AUTH_RESPONSE_BYTES).await?;
        let wrapper: VerifySessionResponse = serde_json::from_slice(&bytes)?;
        let mut user = wrapper.user;
        if user
            .minecraft_uuid
            .as_deref()
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            return Ok(SessionCheckResult {
                valid: false,
                cleared: true,
                user: None,
                token: None,
                refresh_token: None,
            });
        }

        validate_auth_user(&mut user, None)?;

        Ok(SessionCheckResult {
            valid: true,
            cleared: false,
            user: Some(user),
            token: Some(token.to_string()),
            refresh_token: None,
        })
    }
}

async fn exchange_code(
    portal_url: &str,
    code: &str,
    code_verifier: &str,
) -> Result<AuthExchangeResult> {
    let url = format!("{portal_url}/api/v1/auth/exchange");
    let resp = AUTH_HTTP_CLIENT
        .post(&url)
        .json(&serde_json::json!({
            "code": code,
            "code_verifier": code_verifier,
        }))
        .send()
        .await?;

    let status = resp.status();
    if status.is_redirection() {
        bail!("Portal redirect rejected ({status})");
    }
    if !status.is_success() {
        bail!("Token exchange failed with HTTP {status}");
    }

    let bytes = read_response_bytes_capped(resp, MAX_AUTH_RESPONSE_BYTES).await?;
    let mut parsed: AuthExchangeResult = serde_json::from_slice(&bytes)?;
    let top_mc = parsed.minecraft_access_token.clone();
    validate_auth_user(&mut parsed.user, top_mc.as_deref())?;
    Ok(parsed)
}

async fn read_request_head(stream: &mut tokio::net::TcpStream) -> Option<Vec<u8>> {
    let read = async {
        let mut buf: Vec<u8> = Vec::with_capacity(1024);
        let mut chunk = [0u8; 1024];
        loop {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            let take = n.min(MAX_CALLBACK_REQUEST_BYTES - buf.len());
            buf.extend_from_slice(&chunk[..take]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                return Some(buf);
            }
            if buf.len() >= MAX_CALLBACK_REQUEST_BYTES {
                return None;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), read)
        .await
        .ok()
        .flatten()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn write_http_response(
    stream: &mut tokio::net::TcpStream,
    code: u16,
    reason: &str,
    body: &str,
) -> Result<()> {
    let header = format!(
        "HTTP/1.1 {code} {reason}\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         Cache-Control: no-store\r\n\
         X-Frame-Options: DENY\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; font-src data:; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n\
         \r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.flush().await?;
    let _ = stream.shutdown().await;
    Ok(())
}
