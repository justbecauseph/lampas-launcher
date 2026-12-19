use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use rand::RngCore;
use serde_json::Value;
use tokio::sync::broadcast;
use zeroize::Zeroize;

use crate::types::{ClearCredentialsResult, UserProfile};

use super::auth::{LauncherAuth, SessionCheckResult};
use super::credential_store::{CredentialStore, StoredCredentialRecord};
use super::normalize_portal_url;

const LEGACY_SECRET_KEYS: &[&str] = &[
    "token",
    "refreshToken",
    "minecraftAccessToken",
    "sessionPortalUrl",
];

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Debug, Clone)]
struct RefreshKey {
    portal_url: String,
    account_id: String,
    epoch: u64,
}

impl RefreshKey {
    fn as_string(&self) -> String {
        format!("{}::{}::{}", self.portal_url, self.account_id, self.epoch)
    }
}

#[derive(Clone)]
pub struct ActiveSession {
    pub portal_url: String,
    pub account_id: String,
    pub account_username: String,
    pub token: String,
    pub refresh_token: Option<String>,
    pub minecraft_access_token: Option<String>,
    pub user: Option<UserProfile>,
}

impl std::fmt::Debug for ActiveSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActiveSession")
            .field("portal_url", &self.portal_url)
            .field("account_id", &self.account_id)
            .field("account_username", &self.account_username)
            .field("token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "minecraft_access_token",
                &self.minecraft_access_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("user", &self.user)
            .finish()
    }
}

impl Zeroize for ActiveSession {
    fn zeroize(&mut self) {
        self.token.zeroize();
        if let Some(ref mut rt) = self.refresh_token {
            rt.zeroize();
        }
        if let Some(ref mut mc) = self.minecraft_access_token {
            mc.zeroize();
        }
        if let Some(ref mut u) = self.user
            && let Some(ref mut mc) = u.minecraft_access_token
        {
            mc.zeroize();
        }
    }
}

impl Drop for ActiveSession {
    fn drop(&mut self) {
        self.zeroize();
    }
}

pub struct SessionManager {
    store: Arc<CredentialStore>,
    active_portal_url: Mutex<String>,
    session_epoch: Mutex<u64>,
    active_session: Mutex<Option<ActiveSession>>,
    persistence_lock: Mutex<()>,
    inflight_refreshes:
        Mutex<HashMap<String, broadcast::Sender<Result<SessionCheckResult, String>>>>,
}

impl SessionManager {
    pub fn new(store: Arc<CredentialStore>, active_portal_url: &str) -> Result<Self> {
        let canonical = normalize_portal_url(active_portal_url)?;
        Ok(Self {
            store,
            active_portal_url: Mutex::new(canonical),
            session_epoch: Mutex::new(1),
            active_session: Mutex::new(None),
            persistence_lock: Mutex::new(()),
            inflight_refreshes: Mutex::new(HashMap::new()),
        })
    }

    pub fn session_epoch(&self) -> u64 {
        *self.session_epoch.lock().unwrap()
    }

    pub fn active_portal_url(&self) -> String {
        self.active_portal_url.lock().unwrap().clone()
    }

    pub fn active_session(&self) -> Option<ActiveSession> {
        self.active_session.lock().unwrap().clone()
    }

    pub fn set_active_portal_url(&self, new_portal_url: &str) -> Result<ClearCredentialsResult> {
        let canonical = normalize_portal_url(new_portal_url)?;
        let prev = self.active_portal_url();
        if prev == canonical {
            return Ok(ClearCredentialsResult {
                success: true,
                error: None,
                deleted_target: false,
                deleted_temp: false,
                durably_invalidated: true,
                stale_record_ineligible: None,
            });
        }
        *self.active_portal_url.lock().unwrap() = canonical;
        self.logout()
    }

    pub fn logout(&self) -> Result<ClearCredentialsResult> {
        let _persist_guard = self.persistence_lock.lock().unwrap();
        {
            let mut session = self.active_session.lock().unwrap();
            *self.session_epoch.lock().unwrap() += 1;
            *session = None;
        }
        self.inflight_refreshes.lock().unwrap().clear();
        Ok(self.store.clear_credentials())
    }

    /// Scans `config_path` for legacy plaintext secrets (`token`, `refreshToken`,
    /// `minecraftAccessToken`, `sessionPortalUrl`), migrates them to encrypted storage if eligible,
    /// and atomically scrubs them from `config.json` with read-back verification.
    pub fn initialize(&self, config_path: Option<&Path>) -> Result<Option<ActiveSession>> {
        let active_portal = self.active_portal_url();
        let mut loaded = self.store.load_credentials();
        let failed_protected_load = loaded.is_none() && self.store.credentials_file_path().exists();

        if let Some(ref rec) = loaded {
            let rec_portal = normalize_portal_url(&rec.portal_url).unwrap_or_default();
            if rec_portal != active_portal {
                let _ = self.store.clear_credentials();
                loaded = None;
            }
        }

        if let Some(cfg_path) = config_path
            && cfg_path.exists()
        {
            let legacy = self.extract_and_scrub_legacy_secrets(cfg_path)?;
            if loaded.is_none()
                && !failed_protected_load
                && let Some(legacy_rec) = legacy
            {
                let legacy_portal =
                    normalize_portal_url(&legacy_rec.portal_url).unwrap_or_default();
                if legacy_portal == active_portal && CredentialStore::validate_record(&legacy_rec) {
                    let _ = self.store.save_credentials(&legacy_rec);
                    loaded = Some(legacy_rec);
                }
            }
        }

        let session = loaded.map(|rec| {
            let synth_user = UserProfile {
                id: rec
                    .portal_account_id
                    .clone()
                    .unwrap_or_else(|| rec.account_id.clone()),
                name: rec
                    .portal_username
                    .clone()
                    .unwrap_or_else(|| rec.account_username.clone()),
                discord_id: None,
                discord_tag: None,
                minecraft_uuid: rec.minecraft_uuid.clone(),
                minecraft_username: rec.minecraft_username.clone(),
                minecraft_access_token: rec.minecraft_access_token.clone(),
                is_admin: false,
                is_tech: false,
                roles: Vec::new(),
                allowed_channels: Vec::new(),
            };
            ActiveSession {
                portal_url: rec.portal_url.clone(),
                account_id: rec.account_id.clone(),
                account_username: rec.account_username.clone(),
                token: rec.token.clone(),
                refresh_token: rec.refresh_token.clone(),
                minecraft_access_token: rec.minecraft_access_token.clone(),
                user: Some(synth_user),
            }
        });

        *self.active_session.lock().unwrap() = session.clone();
        Ok(session)
    }

    fn extract_and_scrub_legacy_secrets(
        &self,
        config_path: &Path,
    ) -> Result<Option<StoredCredentialRecord>> {
        let raw = fs::read_to_string(config_path)?;
        let mut parsed: Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        let Some(obj) = parsed.as_object_mut() else {
            return Ok(None);
        };

        let has_legacy = LEGACY_SECRET_KEYS.iter().any(|k| obj.contains_key(*k));
        if !has_legacy {
            return Ok(None);
        }

        let token = obj
            .get("token")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let refresh_token = obj
            .get("refreshToken")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let mc_token = obj
            .get("minecraftAccessToken")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let session_portal = obj
            .get("sessionPortalUrl")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or_else(|| {
                obj.get("portalUrl")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            });

        for key in LEGACY_SECRET_KEYS {
            obj.remove(*key);
        }

        let clean_json = serde_json::to_string_pretty(&parsed)?;
        let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
        let mut suffix_bytes = [0u8; 8];
        rand::rng().fill_bytes(&mut suffix_bytes);
        let suffix: String = suffix_bytes.iter().map(|b| format!("{b:02x}")).collect();
        let tmp = parent.join(format!(
            "config.json.scrub.{}.{suffix}.tmp",
            std::process::id()
        ));
        let write_res = (|| -> Result<()> {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts.open(&tmp)?;
            f.write_all(clean_json.as_bytes())?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, config_path)?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }

        // Read-back verification: ensure none of the legacy secret keys remain
        let verify_raw = fs::read_to_string(config_path)?;
        let verify_val: Value = serde_json::from_str(&verify_raw)?;
        if let Some(verify_obj) = verify_val.as_object() {
            for key in LEGACY_SECRET_KEYS {
                if verify_obj.contains_key(*key) {
                    bail!("Read-back verification failed: legacy key '{key}' still present");
                }
            }
        }

        if let (Some(tok), Some(portal)) = (token, session_portal) {
            let ts = now_ms();
            return Ok(Some(StoredCredentialRecord {
                version: 1,
                schema_version: Some(1),
                portal_url: portal,
                portal_account_id: Some("legacy-migrated".to_string()),
                portal_username: Some("migrated-player".to_string()),
                minecraft_uuid: None,
                minecraft_username: None,
                account_id: "legacy-migrated".to_string(),
                account_username: "migrated-player".to_string(),
                token: tok,
                refresh_token,
                minecraft_access_token: mc_token,
                created_at: ts,
                updated_at: ts,
            }));
        }

        Ok(None)
    }

    pub fn save_login_result(
        &self,
        portal_url: &str,
        user: &UserProfile,
        token: &str,
        refresh_token: Option<&str>,
    ) -> Result<()> {
        self.save_login_result_at_epoch(portal_url, user, token, refresh_token, None)
    }

    /// Persists a login result and installs the session. When `expected_epoch` is set,
    /// the epoch check and persistence happen serialized under `persistence_lock`, without
    /// holding `active_session` across disk/keyring I/O.
    fn save_login_result_at_epoch(
        &self,
        portal_url: &str,
        user: &UserProfile,
        token: &str,
        refresh_token: Option<&str>,
        expected_epoch: Option<u64>,
    ) -> Result<()> {
        let canonical = normalize_portal_url(portal_url)?;
        if canonical != self.active_portal_url() {
            bail!("Portal URL changed during sign-in");
        }
        let ts = now_ms();
        let rec = StoredCredentialRecord {
            version: 1,
            schema_version: Some(1),
            portal_url: canonical.clone(),
            portal_account_id: Some(user.id.clone()),
            portal_username: Some(user.name.clone()),
            minecraft_uuid: user.minecraft_uuid.clone(),
            minecraft_username: user.minecraft_username.clone(),
            account_id: user.id.clone(),
            account_username: user.name.clone(),
            token: token.to_string(),
            refresh_token: refresh_token.map(str::to_string),
            minecraft_access_token: user.minecraft_access_token.clone(),
            created_at: ts,
            updated_at: ts,
        };
        let _persist_guard = self.persistence_lock.lock().unwrap();
        if let Some(expected) = expected_epoch
            && self.session_epoch() != expected
        {
            bail!("Session changed during refresh");
        }
        let save_res = self.store.save_credentials(&rec);
        if !save_res.success {
            bail!(
                "Failed to persist credentials: {}",
                save_res
                    .error
                    .unwrap_or_else(|| "unknown error".to_string())
            );
        }
        let mut session_guard = self.active_session.lock().unwrap();
        *self.session_epoch.lock().unwrap() += 1;
        *session_guard = Some(ActiveSession {
            portal_url: canonical,
            account_id: user.id.clone(),
            account_username: user.name.clone(),
            token: token.to_string(),
            refresh_token: refresh_token.map(str::to_string),
            minecraft_access_token: user.minecraft_access_token.clone(),
            user: Some(user.clone()),
        });
        Ok(())
    }

    pub fn update_from_verify(&self, portal_url: &str, mut user: UserProfile) {
        let Ok(canonical) = normalize_portal_url(portal_url) else {
            return;
        };
        let mut guard = self.active_session.lock().unwrap();
        let Some(sess) = guard.as_mut() else {
            return;
        };
        if sess.portal_url != canonical {
            return;
        }
        if user.minecraft_access_token.is_none() {
            user.minecraft_access_token = sess.minecraft_access_token.clone();
        } else {
            sess.minecraft_access_token = user.minecraft_access_token.clone();
        }
        sess.account_id = user.id.clone();
        sess.account_username = user.name.clone();
        sess.user = Some(user);
    }

    /// Coalesces concurrent refresh calls for the same `(portal_url, account_id, session_epoch)`.
    pub async fn coalesced_refresh(&self, auth: &LauncherAuth) -> Result<SessionCheckResult> {
        let session = self
            .active_session()
            .ok_or_else(|| anyhow::anyhow!("No active session"))?;
        let refresh_tok = session
            .refresh_token
            .clone()
            .ok_or_else(|| anyhow::anyhow!("No refresh token available"))?;
        let epoch = self.session_epoch();
        let key = RefreshKey {
            portal_url: session.portal_url.clone(),
            account_id: session.account_id.clone(),
            epoch,
        }
        .as_string();

        // Lookup and insert under a single lock so concurrent callers cannot both
        // start a refresh for the same key.
        let (existing_rx, own_tx) = {
            let mut map = self.inflight_refreshes.lock().unwrap();
            if let Some(tx) = map.get(&key) {
                (Some(tx.subscribe()), None)
            } else {
                let (tx, _) = broadcast::channel(4);
                map.insert(key.clone(), tx.clone());
                (None, Some(tx))
            }
        };

        if let Some(mut rx) = existing_rx {
            let res = rx
                .recv()
                .await
                .map_err(|e| anyhow::anyhow!("Refresh channel error: {e}"))?;
            return res.map_err(|msg| anyhow::anyhow!(msg));
        }

        let tx = own_tx.ok_or_else(|| anyhow::anyhow!("Refresh coordination failed"))?;

        let res = auth
            .refresh_session(&session.portal_url, Some(&session.token), &refresh_tok)
            .await;

        {
            let mut map = self.inflight_refreshes.lock().unwrap();
            map.remove(&key);
        }

        match res {
            Ok(check) => {
                if self.session_epoch() != epoch {
                    let msg = "Session changed during refresh".to_string();
                    let _ = tx.send(Err(msg.clone()));
                    return Err(anyhow::anyhow!(msg));
                }
                if !check.valid && check.cleared {
                    let _ = self.logout();
                } else if check.valid
                    && let (Some(u), Some(tok)) = (&check.user, &check.token)
                {
                    let mut merged_user = u.clone();
                    if merged_user.minecraft_access_token.is_none() {
                        merged_user.minecraft_access_token = session.minecraft_access_token.clone();
                    }
                    let next_refresh = check
                        .refresh_token
                        .as_deref()
                        .or(session.refresh_token.as_deref());
                    if let Err(e) = self.save_login_result_at_epoch(
                        &session.portal_url,
                        &merged_user,
                        tok,
                        next_refresh,
                        Some(epoch),
                    ) {
                        let msg = e.to_string();
                        let _ = tx.send(Err(msg));
                        return Err(e);
                    }
                }
                let _ = tx.send(Ok(check.clone()));
                Ok(check)
            }
            Err(e) => {
                let _ = tx.send(Err(e.to_string()));
                Err(e)
            }
        }
    }
}
