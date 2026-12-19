use std::fs;
#[cfg(windows)]
use std::fs::OpenOptions;
#[cfg(windows)]
use std::io::Write;
#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;

#[cfg(windows)]
use aes_gcm::aead::{Aead, KeyInit};
#[cfg(windows)]
use aes_gcm::{Aes256Gcm, Nonce};
#[cfg(windows)]
use anyhow::{Context, Result, anyhow, bail};
#[cfg(windows)]
use base64::Engine;
#[cfg(windows)]
use base64::engine::general_purpose::STANDARD as BASE64;
#[cfg(windows)]
use rand::RngCore;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::platform_win::StoredCredentialRecord as RawStoredCredentialRecord;
#[cfg(windows)]
use crate::platform_win::{decrypt_credentials_file, read_os_crypt_key};
use crate::types::{AuthStorageBackend, AuthStorageStatusDto, ClearCredentialsResult};

use super::normalize_portal_url;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredCredentialRecord {
    pub version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    pub portal_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub portal_account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub portal_username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minecraft_uuid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minecraft_username: Option<String>,
    pub account_id: String,
    pub account_username: String,
    pub token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minecraft_access_token: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
}

impl std::fmt::Debug for StoredCredentialRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredCredentialRecord")
            .field("version", &self.version)
            .field("schema_version", &self.schema_version)
            .field("portal_url", &self.portal_url)
            .field("portal_account_id", &self.portal_account_id)
            .field("portal_username", &self.portal_username)
            .field("minecraft_uuid", &self.minecraft_uuid)
            .field("minecraft_username", &self.minecraft_username)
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
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

impl Zeroize for StoredCredentialRecord {
    fn zeroize(&mut self) {
        self.token.zeroize();
        if let Some(ref mut rt) = self.refresh_token {
            rt.zeroize();
        }
        if let Some(ref mut mc) = self.minecraft_access_token {
            mc.zeroize();
        }
    }
}

impl Drop for StoredCredentialRecord {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl From<RawStoredCredentialRecord> for StoredCredentialRecord {
    fn from(r: RawStoredCredentialRecord) -> Self {
        Self {
            version: r.version,
            schema_version: r.schema_version,
            portal_url: r.portal_url,
            portal_account_id: r.portal_account_id,
            portal_username: r.portal_username,
            minecraft_uuid: r.minecraft_uuid,
            minecraft_username: r.minecraft_username,
            account_id: r.account_id,
            account_username: r.account_username,
            token: r.token,
            refresh_token: r.refresh_token,
            minecraft_access_token: r.minecraft_access_token,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SaveCredentialsResult {
    pub success: bool,
    pub backend: AuthStorageBackend,
    pub session_only: bool,
    pub error: Option<String>,
}

#[cfg(windows)]
fn dpapi_protect(plaintext: &[u8]) -> Result<Vec<u8>> {
    use std::ptr;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(plaintext.len())?,
        pbData: plaintext.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };
    unsafe {
        CryptProtectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .map_err(|e| anyhow!("CryptProtectData failed: {e}"))?;
    }
    if output.pbData.is_null() {
        bail!("CryptProtectData returned null buffer");
    }
    let bytes =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    unsafe {
        let _ = LocalFree(Some(HLOCAL(output.pbData as *mut _)));
    }
    Ok(bytes)
}

#[cfg(windows)]
static LOCAL_STATE_LOCK: Mutex<()> = Mutex::new(());

#[cfg(windows)]
fn ensure_windows_os_crypt_key(user_data_dir: &Path) -> Result<Zeroizing<[u8; 32]>> {
    // Serialize the Local State read-modify-write so concurrent saves cannot
    // clobber each other's key or unrelated entries.
    let _guard = LOCAL_STATE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    let local_state_path = user_data_dir.join("Local State");
    let mut root = match fs::read_to_string(&local_state_path) {
        Ok(raw) => serde_json::from_str::<serde_json::Value>(&raw)
            .with_context(|| format!("failed to parse {}", local_state_path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(e) => {
            return Err(anyhow!(e))
                .with_context(|| format!("failed to read {}", local_state_path.display()));
        }
    };
    if !root.is_object() {
        bail!(
            "{} is not a JSON object; refusing to overwrite it",
            local_state_path.display()
        );
    }

    let has_key = root
        .pointer("/os_crypt/encrypted_key")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty());
    if has_key {
        let existing = read_os_crypt_key(user_data_dir)
            .context("existing os_crypt key could not be read; refusing to replace it")?;
        return Ok(Zeroizing::new(existing));
    }

    let mut key = Zeroizing::new([0u8; 32]);
    rand::rng().fill_bytes(&mut *key);
    let protected = dpapi_protect(&*key)?;
    let mut prefixed = Vec::with_capacity(5 + protected.len());
    prefixed.extend_from_slice(b"DPAPI");
    prefixed.extend_from_slice(&protected);
    let b64 = BASE64.encode(&prefixed);

    let obj = root
        .as_object_mut()
        .ok_or_else(|| anyhow!("Local State is not a JSON object"))?;
    let os_crypt = obj
        .entry("os_crypt")
        .or_insert_with(|| serde_json::json!({}));
    if !os_crypt.is_object() {
        *os_crypt = serde_json::json!({});
    }
    os_crypt
        .as_object_mut()
        .ok_or_else(|| anyhow!("os_crypt is not a JSON object"))?
        .insert("encrypted_key".to_string(), serde_json::Value::String(b64));

    write_atomic_bytes(&local_state_path, serde_json::to_string(&root)?.as_bytes())?;
    Ok(key)
}

/// True when a credential decryption failure means the ciphertext itself is
/// unusable (as opposed to a transient I/O, lock or key-access failure).
#[cfg(windows)]
fn is_corrupt_ciphertext_error(err: &anyhow::Error) -> bool {
    if err
        .chain()
        .any(|e| e.downcast_ref::<std::io::Error>().is_some())
    {
        return false;
    }
    err.chain().any(|e| {
        let msg = e.to_string();
        msg.contains("authentication/decryption failed")
            || msg.contains("too short")
            || msg.contains("is not valid")
    })
}
#[cfg(windows)]
fn write_atomic_bytes(target: &Path, data: &[u8]) -> Result<()> {
    let dir = target
        .parent()
        .ok_or_else(|| anyhow!("target has no parent directory"))?;
    fs::create_dir_all(dir)?;

    let mut rand_hex = [0u8; 8];
    rand::rng().fill_bytes(&mut rand_hex);
    let suffix: String = rand_hex.iter().map(|b| format!("{b:02x}")).collect();
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("cred");
    let temp_path = dir.join(format!("{file_name}.tmp.{}.{suffix}", std::process::id()));

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let mut file = opts
        .open(&temp_path)
        .with_context(|| format!("failed to create temp file {}", temp_path.display()))?;
    let write_res = (|| -> Result<()> {
        file.write_all(data)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&temp_path);
        return Err(err);
    }

    let meta = fs::symlink_metadata(&temp_path)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        let _ = fs::remove_file(&temp_path);
        bail!("Temporary credential file verification failed");
    }

    fs::rename(&temp_path, target)?;
    Ok(())
}

pub struct CredentialStore {
    user_data_dir: PathBuf,
    force_session_only: bool,
    session_mem: Mutex<Option<StoredCredentialRecord>>,
    last_persistence_error: Mutex<Option<String>>,
    last_cleanup_error: Mutex<Option<String>>,
}

impl CredentialStore {
    pub fn new(user_data_dir: PathBuf) -> Self {
        Self {
            user_data_dir,
            force_session_only: false,
            session_mem: Mutex::new(None),
            last_persistence_error: Mutex::new(None),
            last_cleanup_error: Mutex::new(None),
        }
    }

    pub fn with_session_only(mut self, session_only: bool) -> Self {
        self.force_session_only = session_only;
        self
    }

    pub fn credentials_file_path(&self) -> PathBuf {
        self.user_data_dir.join("credentials.enc")
    }

    pub fn invalidation_marker_path(&self) -> PathBuf {
        self.user_data_dir.join("credentials.invalidated")
    }

    pub fn detect_backend(&self) -> AuthStorageBackend {
        if self.force_session_only {
            return AuthStorageBackend::SessionOnly;
        }
        #[cfg(windows)]
        {
            AuthStorageBackend::WindowsDpapi
        }
        #[cfg(target_os = "macos")]
        {
            AuthStorageBackend::MacosKeychain
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            // Probe keyring availability; fall back to session_only when unavailable/locked
            match keyring::Entry::new("lampas-launcher", "probe") {
                Ok(_) => AuthStorageBackend::LinuxKeyring,
                Err(_) => AuthStorageBackend::SessionOnly,
            }
        }
    }

    pub fn validate_record(record: &StoredCredentialRecord) -> bool {
        if record.version != 1 {
            return false;
        }
        if record.token.trim().is_empty() {
            return false;
        }
        if normalize_portal_url(&record.portal_url).is_err() {
            return false;
        }
        let account_id = record
            .portal_account_id
            .as_deref()
            .unwrap_or(&record.account_id)
            .trim();
        let username = record
            .portal_username
            .as_deref()
            .unwrap_or(&record.account_username)
            .trim();
        if account_id.is_empty() || username.is_empty() {
            return false;
        }
        if matches!(
            account_id.to_ascii_lowercase().as_str(),
            "user" | "unknown" | "placeholder"
        ) || matches!(username.to_ascii_lowercase().as_str(), "user" | "account")
        {
            return false;
        }
        true
    }

    pub fn save_credentials(&self, record: &StoredCredentialRecord) -> SaveCredentialsResult {
        if !Self::validate_record(record) {
            let err = "Invalid credential record schema".to_string();
            *self.last_persistence_error.lock().unwrap() = Some(err.clone());
            return SaveCredentialsResult {
                success: false,
                backend: self.detect_backend(),
                session_only: false,
                error: Some(err),
            };
        }

        let backend = self.detect_backend();
        if backend == AuthStorageBackend::SessionOnly {
            *self.session_mem.lock().unwrap() = Some(record.clone());
            *self.last_persistence_error.lock().unwrap() = None;
            return SaveCredentialsResult {
                success: true,
                backend,
                session_only: true,
                error: None,
            };
        }

        let canonical_portal = match normalize_portal_url(&record.portal_url) {
            Ok(u) => u,
            Err(e) => {
                let msg = e.to_string();
                *self.last_persistence_error.lock().unwrap() = Some(msg.clone());
                return SaveCredentialsResult {
                    success: false,
                    backend,
                    session_only: false,
                    error: Some(msg),
                };
            }
        };

        let portal_account_id = record
            .portal_account_id
            .clone()
            .unwrap_or_else(|| record.account_id.clone());
        let portal_username = record
            .portal_username
            .clone()
            .unwrap_or_else(|| record.account_username.clone());

        let canonical = StoredCredentialRecord {
            version: 1,
            schema_version: Some(1),
            portal_url: canonical_portal,
            portal_account_id: Some(portal_account_id.clone()),
            portal_username: Some(portal_username.clone()),
            minecraft_uuid: record.minecraft_uuid.clone(),
            minecraft_username: record.minecraft_username.clone(),
            account_id: portal_account_id,
            account_username: portal_username,
            token: record.token.clone(),
            refresh_token: record.refresh_token.clone(),
            minecraft_access_token: record.minecraft_access_token.clone(),
            created_at: record.created_at,
            updated_at: record.updated_at,
        };

        let plain_json = match serde_json::to_string(&canonical) {
            Ok(j) => Zeroizing::new(j),
            Err(e) => {
                let msg = e.to_string();
                *self.last_persistence_error.lock().unwrap() = Some(msg.clone());
                return SaveCredentialsResult {
                    success: false,
                    backend,
                    session_only: false,
                    error: Some(msg),
                };
            }
        };

        #[cfg(windows)]
        {
            let res = (|| -> Result<()> {
                fs::create_dir_all(&self.user_data_dir)?;
                let key = ensure_windows_os_crypt_key(&self.user_data_dir)?;
                let cipher_res = Aes256Gcm::new_from_slice(&*key);
                drop(key);
                let cipher = cipher_res.map_err(|e| anyhow!("AES key error: {e}"))?;
                let nonce_bytes: [u8; 12] = rand::random();
                let nonce = Nonce::from_slice(&nonce_bytes);
                let ciphertext = cipher
                    .encrypt(nonce, plain_json.as_bytes())
                    .map_err(|_| anyhow!("AES-GCM encryption failed"))?;

                let mut blob = Vec::with_capacity(3 + 12 + ciphertext.len());
                blob.extend_from_slice(b"v10");
                blob.extend_from_slice(&nonce_bytes);
                blob.extend_from_slice(&ciphertext);

                let target = self.credentials_file_path();
                write_atomic_bytes(&target, &blob)?;

                let marker = self.invalidation_marker_path();
                if marker.exists() && fs::remove_file(&marker).is_err() {
                    let _ = fs::remove_file(&target);
                    bail!("Failed to clear invalidation marker after credential commit");
                }
                Ok(())
            })();

            match res {
                Ok(()) => {
                    let marker = self.invalidation_marker_path();
                    if marker.exists() {
                        let _ = fs::remove_file(&marker);
                    }
                    *self.last_persistence_error.lock().unwrap() = None;
                    SaveCredentialsResult {
                        success: true,
                        backend,
                        session_only: false,
                        error: None,
                    }
                }
                Err(e) => {
                    let msg = e.to_string();
                    *self.last_persistence_error.lock().unwrap() = Some(msg.clone());
                    SaveCredentialsResult {
                        success: false,
                        backend,
                        session_only: false,
                        error: Some(msg),
                    }
                }
            }
        }

        #[cfg(not(windows))]
        {
            match keyring::Entry::new("lampas-launcher", "credentials")
                .and_then(|entry| entry.set_password(&plain_json))
            {
                Ok(()) => {
                    let marker = self.invalidation_marker_path();
                    if marker.exists() {
                        let _ = fs::remove_file(&marker);
                    }
                    *self.last_persistence_error.lock().unwrap() = None;
                    SaveCredentialsResult {
                        success: true,
                        backend,
                        session_only: false,
                        error: None,
                    }
                }
                Err(_) => {
                    // Keyring unavailable/locked -> session_only fallback, never plaintext
                    *self.session_mem.lock().unwrap() = Some(canonical);
                    *self.last_persistence_error.lock().unwrap() = None;
                    SaveCredentialsResult {
                        success: true,
                        backend: AuthStorageBackend::SessionOnly,
                        session_only: true,
                        error: None,
                    }
                }
            }
        }
    }

    pub fn load_credentials(&self) -> Option<StoredCredentialRecord> {
        let backend = self.detect_backend();
        if backend == AuthStorageBackend::SessionOnly {
            return self.session_mem.lock().unwrap().clone();
        }

        #[cfg(windows)]
        {
            let target = self.credentials_file_path();
            if !target.exists() {
                return None;
            }
            let marker = self.invalidation_marker_path();
            if marker.exists() {
                let _ = fs::remove_file(&target);
                let _ = fs::remove_file(&marker);
                return None;
            }
            match decrypt_credentials_file(&self.user_data_dir) {
                Ok(raw) => {
                    let rec: StoredCredentialRecord = raw.into();
                    if Self::validate_record(&rec) {
                        Some(rec)
                    } else {
                        let _ = self.clear_credentials();
                        None
                    }
                }
                Err(e) => {
                    // Only discard the file when the ciphertext is provably corrupt;
                    // transient read/lock/key errors must not destroy valid credentials.
                    if is_corrupt_ciphertext_error(&e) {
                        let _ = self.clear_credentials();
                    }
                    None
                }
            }
        }

        #[cfg(not(windows))]
        {
            let marker = self.invalidation_marker_path();
            if marker.exists() {
                if let Ok(entry) = keyring::Entry::new("lampas-launcher", "credentials") {
                    let _ = entry.delete_credential();
                }
                let _ = fs::remove_file(&marker);
                return None;
            }
            let Ok(entry) = keyring::Entry::new("lampas-launcher", "credentials") else {
                return self.session_mem.lock().unwrap().clone();
            };
            let Ok(raw_pw) = entry.get_password() else {
                return self.session_mem.lock().unwrap().clone();
            };
            let json = Zeroizing::new(raw_pw);
            let rec: StoredCredentialRecord = serde_json::from_str(&json).ok()?;
            if Self::validate_record(&rec) {
                Some(rec)
            } else {
                let _ = self.clear_credentials();
                None
            }
        }
    }

    pub fn clear_credentials(&self) -> ClearCredentialsResult {
        *self.session_mem.lock().unwrap() = None;
        let mut deleted_target = false;
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut deleted_temp = false;
        let mut durably_invalidated = false;
        let mut error_msg: Option<String> = None;

        if self.force_session_only {
            deleted_target = true;
            durably_invalidated = true;
        } else {
            #[cfg(windows)]
            {
                let target = self.credentials_file_path();
                if target.exists() {
                    match fs::remove_file(&target) {
                        Ok(()) => deleted_target = true,
                        Err(e) => {
                            error_msg = Some(format!("Failed to delete credentials.enc: {e}"));
                            // Write durable invalidation marker
                            let marker = self.invalidation_marker_path();
                            if fs::write(&marker, b"invalidated").is_ok() {
                                durably_invalidated = true;
                            }
                        }
                    }
                } else {
                    deleted_target = true;
                    durably_invalidated = true;
                }

                if let Ok(entries) = fs::read_dir(&self.user_data_dir) {
                    for entry in entries.flatten() {
                        let name = entry.file_name();
                        let name_str = name.to_string_lossy();
                        if name_str.starts_with("credentials.enc.tmp")
                            && fs::remove_file(entry.path()).is_ok()
                        {
                            deleted_temp = true;
                        }
                    }
                }
            }

            #[cfg(not(windows))]
            {
                match keyring::Entry::new("lampas-launcher", "credentials") {
                    Ok(entry) => match entry.delete_credential() {
                        Ok(())
                        | Err(keyring::Error::NoEntry)
                        | Err(keyring::Error::NoStorageAccess(_)) => {
                            deleted_target = true;
                            durably_invalidated = true;
                        }
                        Err(e) => {
                            if entry.get_password().is_ok() {
                                error_msg = Some(format!("Failed to delete keyring entry: {e}"));
                                let _ = fs::create_dir_all(&self.user_data_dir);
                                let marker = self.invalidation_marker_path();
                                if fs::write(&marker, b"invalidated").is_ok() {
                                    durably_invalidated = true;
                                }
                            } else {
                                deleted_target = true;
                                durably_invalidated = true;
                            }
                        }
                    },
                    Err(_) => {
                        deleted_target = true;
                        durably_invalidated = true;
                    }
                }
            }
        }

        if error_msg.is_none() {
            durably_invalidated = true;
        }
        *self.last_cleanup_error.lock().unwrap() = error_msg.clone();

        ClearCredentialsResult {
            success: error_msg.is_none(),
            error: error_msg,
            deleted_target,
            deleted_temp,
            durably_invalidated,
            stale_record_ineligible: None,
        }
    }

    #[cfg(windows)]
    fn persisted_session_present(&self) -> Option<bool> {
        Some(self.credentials_file_path().exists())
    }

    #[cfg(not(windows))]
    fn persisted_session_present(&self) -> Option<bool> {
        let entry = keyring::Entry::new("lampas-launcher", "credentials").ok()?;
        match entry.get_password() {
            Ok(pw) => {
                drop(Zeroizing::new(pw));
                Some(true)
            }
            Err(keyring::Error::NoEntry) => Some(false),
            Err(_) => None,
        }
    }

    pub fn get_storage_status(&self) -> AuthStorageStatusDto {
        let backend = self.detect_backend();
        let session_only = backend == AuthStorageBackend::SessionOnly;
        AuthStorageStatusDto {
            backend,
            session_only,
            persistence_available: !session_only,
            session_persisted: if session_only {
                Some(false)
            } else {
                self.persisted_session_present()
            },
            last_persistence_error: self.last_persistence_error.lock().unwrap().clone(),
            last_cleanup_error: self.last_cleanup_error.lock().unwrap().clone(),
        }
    }
}
