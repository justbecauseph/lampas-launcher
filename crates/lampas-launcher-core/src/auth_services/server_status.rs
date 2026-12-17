use std::time::Duration;

use anyhow::{Result, bail};

use crate::types::ServerStatus;

use super::{build_no_redirect_client, normalize_portal_url, read_response_bytes_capped};

pub const SERVER_STATUS_TIMEOUT: Duration = Duration::from_secs(5);
pub const SERVER_STATUS_MAX_BYTES: usize = 1024 * 1024;

pub fn parse_server_status(bytes: &[u8]) -> Result<ServerStatus> {
    let status: ServerStatus = serde_json::from_slice(bytes)?;
    for (idx, p) in status.players.list.iter().enumerate() {
        if p.uuid.trim().is_empty() {
            bail!("Invalid server status: players.list[{idx}].uuid is empty");
        }
        if p.username.trim().is_empty() {
            bail!("Invalid server status: players.list[{idx}].username is empty");
        }
    }
    Ok(status)
}

pub struct ServerStatusClient {
    client: reqwest::Client,
}

impl Default for ServerStatusClient {
    fn default() -> Self {
        Self::new(SERVER_STATUS_TIMEOUT)
    }
}

impl ServerStatusClient {
    pub fn new(timeout: Duration) -> Self {
        let client = build_no_redirect_client(timeout).expect("server status HTTP client");
        Self { client }
    }

    pub async fn get_status(&self, portal_url: &str, token: &str) -> Result<ServerStatus> {
        let canonical = normalize_portal_url(portal_url)?;
        if token.trim().is_empty() {
            bail!("Portal session is not available");
        }
        let url = format!("{canonical}/api/v1/server/status");
        let resp = self
            .client
            .get(&url)
            .header("Accept", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await?;

        let code = resp.status();
        if code.is_redirection() {
            bail!("Portal redirect rejected ({code})");
        }
        if !code.is_success() {
            bail!("Server status request failed ({code})");
        }

        let bytes = read_response_bytes_capped(resp, SERVER_STATUS_MAX_BYTES).await?;
        parse_server_status(&bytes)
    }
}
