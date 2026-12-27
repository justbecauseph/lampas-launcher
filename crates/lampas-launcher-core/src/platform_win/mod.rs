//! Windows MSIX LocalCache redirection & DPAPI/os_crypt credential migration (Spike 2).

use std::path::{Component, Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[cfg(windows)]
mod win32 {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::ptr;

    use anyhow::{Result, bail};
    use windows::Win32::Foundation::{
        APPMODEL_ERROR_NO_PACKAGE, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HLOCAL, LocalFree,
    };
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };
    use windows::Win32::Storage::Packaging::Appx::{
        GetCurrentPackageFamilyName, GetCurrentPackageFullName,
    };
    use windows::core::PWSTR;

    pub fn get_current_package_family_name() -> Option<String> {
        let mut len: u32 = 0;
        let rc = unsafe { GetCurrentPackageFamilyName(&mut len, None) };
        if rc == APPMODEL_ERROR_NO_PACKAGE || rc != ERROR_INSUFFICIENT_BUFFER || len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        let rc = unsafe { GetCurrentPackageFamilyName(&mut len, Some(PWSTR(buf.as_mut_ptr()))) };
        if rc != ERROR_SUCCESS {
            return None;
        }
        let nul_len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(
            OsString::from_wide(&buf[..nul_len])
                .to_string_lossy()
                .into_owned(),
        )
    }

    pub fn get_current_package_full_name() -> Option<String> {
        let mut len: u32 = 0;
        let rc = unsafe { GetCurrentPackageFullName(&mut len, None) };
        if rc == APPMODEL_ERROR_NO_PACKAGE || rc != ERROR_INSUFFICIENT_BUFFER || len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        let rc = unsafe { GetCurrentPackageFullName(&mut len, Some(PWSTR(buf.as_mut_ptr()))) };
        if rc != ERROR_SUCCESS {
            return None;
        }
        let nul_len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(
            OsString::from_wide(&buf[..nul_len])
                .to_string_lossy()
                .into_owned(),
        )
    }

    pub fn dpapi_unprotect(encrypted: &[u8]) -> Result<Vec<u8>> {
        if encrypted.is_empty() {
            bail!("DPAPI input buffer is empty");
        }
        let input = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(encrypted.len())
                .map_err(|_| anyhow::anyhow!("DPAPI input exceeds u32::MAX"))?,
            pbData: encrypted.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if let Err(err) = ok {
            bail!("CryptUnprotectData failed: {err}");
        }
        if output.pbData.is_null() {
            bail!("CryptUnprotectData returned null output buffer");
        }
        let bytes = unsafe {
            let slice = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
            let out = slice.to_vec();
            zeroize::Zeroize::zeroize(slice);
            out
        };
        unsafe {
            let _ = LocalFree(Some(HLOCAL(output.pbData as *mut _)));
        }
        Ok(bytes)
    }
}

#[cfg(not(windows))]
mod win32 {
    use anyhow::{Result, bail};

    pub fn get_current_package_family_name() -> Option<String> {
        None
    }

    pub fn get_current_package_full_name() -> Option<String> {
        None
    }

    pub fn dpapi_unprotect(_encrypted: &[u8]) -> Result<Vec<u8>> {
        bail!("DPAPI is only supported on Windows")
    }
}

pub use win32::{dpapi_unprotect, get_current_package_family_name, get_current_package_full_name};

/// Returns the Store package's `LocalCache` directory if running inside an MSIX package
/// and `%LOCALAPPDATA%\Packages\<PFN>` exists on disk.
pub fn get_store_package_cache_dir() -> Option<PathBuf> {
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
    let pfn = get_current_package_family_name()?;
    get_store_package_cache_dir_with(Some(&local_app_data), Some(&pfn))
}

pub fn get_store_package_cache_dir_with(
    local_app_data: Option<&Path>,
    package_family_name: Option<&str>,
) -> Option<PathBuf> {
    let local_app_data = local_app_data?;
    let pfn = package_family_name?;
    if pfn.is_empty() {
        return None;
    }
    let package_root = local_app_data.join("Packages").join(pfn);
    if package_root.exists() {
        Some(package_root.join("LocalCache"))
    } else {
        None
    }
}

pub fn get_legacy_default_game_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    base.join(".minecraft-lampas")
}

pub fn get_default_game_dir() -> PathBuf {
    if let Some(override_dir) = std::env::var_os("LAMPAS_DEFAULT_GAME_DIR")
        && !override_dir.is_empty()
    {
        return PathBuf::from(override_dir);
    }
    if let Some(cache) = get_store_package_cache_dir() {
        return cache.join(".minecraft-lampas");
    }
    get_legacy_default_game_dir()
}

/// Normalize path components lexically (no filesystem access) for prefix comparison.
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut stack: Vec<Component<'_>> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(stack.last(), Some(Component::Normal(_))) {
                    stack.pop();
                } else if !matches!(
                    stack.last(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    stack.push(comp);
                }
            }
            _ => stack.push(comp),
        }
    }
    stack.iter().collect()
}

/// Returns the relative subpath if `child` is strictly inside `base` (non-empty relative path).
fn strict_relative_to(base: &Path, child: &Path) -> Option<PathBuf> {
    let base_norm = normalize_lexical(base);
    let child_norm = normalize_lexical(child);

    #[cfg(windows)]
    let rel = {
        let base_str = base_norm.to_string_lossy().to_lowercase();
        let child_str = child_norm.to_string_lossy().to_lowercase();
        if !child_str.starts_with(&base_str) {
            return None;
        }
        let mut base_comps = base_norm.components();
        let mut child_comps = child_norm.components();
        loop {
            match (base_comps.next(), child_comps.next()) {
                (Some(b), Some(c)) => {
                    if b.as_os_str().to_string_lossy().to_lowercase()
                        != c.as_os_str().to_string_lossy().to_lowercase()
                    {
                        return None;
                    }
                }
                (None, Some(c)) => {
                    let mut out = PathBuf::from(c.as_os_str());
                    for rest in child_comps {
                        out.push(rest.as_os_str());
                    }
                    break out;
                }
                _ => return None,
            }
        }
    };

    #[cfg(not(windows))]
    let rel = {
        let r = child_norm.strip_prefix(&base_norm).ok()?.to_path_buf();
        if r.as_os_str().is_empty() {
            return None;
        }
        r
    };

    if rel.as_os_str().is_empty() {
        None
    } else {
        Some(rel)
    }
}

pub fn get_store_redirected_path(dir: &Path, package_cache: Option<&Path>) -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    let local_appdata = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    get_store_redirected_path_with(
        dir,
        package_cache,
        appdata.as_deref(),
        local_appdata.as_deref(),
    )
}

pub fn get_store_redirected_path_with(
    dir: &Path,
    package_cache: Option<&Path>,
    appdata: Option<&Path>,
    local_appdata: Option<&Path>,
) -> Option<PathBuf> {
    let package_cache = package_cache?;
    if let Some(package_root) = package_cache.parent() {
        // Already inside the package folder (or the package folder itself).
        let norm_root = normalize_lexical(package_root);
        let norm_dir = normalize_lexical(dir);
        if norm_dir
            .to_string_lossy()
            .eq_ignore_ascii_case(&norm_root.to_string_lossy())
            || strict_relative_to(package_root, dir).is_some()
        {
            return None;
        }
    }

    if let Some(base) = appdata
        && let Some(rel) = strict_relative_to(base, dir)
    {
        return Some(package_cache.join("Roaming").join(rel));
    }
    if let Some(base) = local_appdata
        && let Some(rel) = strict_relative_to(base, dir)
    {
        return Some(package_cache.join("Local").join(rel));
    }
    None
}

pub fn resolve_store_game_dir(game_dir: &Path) -> PathBuf {
    let cache = get_store_package_cache_dir();
    if let Some(redirected) = get_store_redirected_path(game_dir, cache.as_deref())
        && redirected.join(".lampas").exists()
    {
        return redirected;
    }
    game_dir.to_path_buf()
}

pub fn to_external_path(p: &Path) -> PathBuf {
    let cache = get_store_package_cache_dir();
    if let Some(redirected) = get_store_redirected_path(p, cache.as_deref())
        && redirected.exists()
    {
        return redirected;
    }
    p.to_path_buf()
}

#[derive(Debug, Deserialize)]
struct LocalState {
    os_crypt: Option<OsCryptSection>,
}

#[derive(Debug, Deserialize)]
struct OsCryptSection {
    encrypted_key: Option<String>,
}

pub fn read_os_crypt_key(user_data_dir: &Path) -> Result<[u8; 32]> {
    let local_state_path = user_data_dir.join("Local State");
    let raw = std::fs::read_to_string(&local_state_path)
        .with_context(|| format!("failed to read {}", local_state_path.display()))?;
    let parsed: LocalState = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", local_state_path.display()))?;
    let encoded_key = parsed
        .os_crypt
        .and_then(|s| s.encrypted_key)
        .ok_or_else(|| anyhow!("Local State missing os_crypt.encrypted_key"))?;
    let decoded = BASE64
        .decode(encoded_key.trim())
        .context("failed to base64-decode os_crypt.encrypted_key")?;
    if !decoded.starts_with(b"DPAPI") {
        bail!("os_crypt.encrypted_key missing DPAPI prefix");
    }
    let key_bytes = zeroize::Zeroizing::new(dpapi_unprotect(&decoded[5..])?);
    if key_bytes.len() != 32 {
        bail!("expected 32-byte AES key, got {} bytes", key_bytes.len());
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&key_bytes);
    Ok(key)
}

pub fn decrypt_os_crypt_blob(blob: &[u8], aes_key: Option<&[u8; 32]>) -> Result<Vec<u8>> {
    if blob.starts_with(b"v10") || blob.starts_with(b"v20") {
        let key = aes_key.ok_or_else(|| anyhow!("os_crypt AES key required for v10/v20 blob"))?;
        // 3-byte prefix + 12-byte nonce + >=16-byte GCM tag
        if blob.len() < 3 + 12 + 16 {
            bail!("encrypted credential blob too short ({} bytes)", blob.len());
        }
        let nonce = Nonce::try_from(&blob[3..15])
            .map_err(|_| anyhow!("invalid AES-256-GCM nonce length"))?;
        let ciphertext_and_tag = &blob[15..];
        let cipher =
            Aes256Gcm::new_from_slice(key).map_err(|e| anyhow!("invalid AES-256-GCM key: {e}"))?;
        let plaintext = cipher
            .decrypt(&nonce, ciphertext_and_tag)
            .map_err(|_| anyhow!("AES-256-GCM authentication/decryption failed"))?;
        Ok(plaintext)
    } else {
        dpapi_unprotect(blob)
    }
}

pub fn decrypt_credentials_file(user_data_dir: &Path) -> Result<StoredCredentialRecord> {
    let cred_path = user_data_dir.join("credentials.enc");
    let blob = std::fs::read(&cred_path)
        .with_context(|| format!("failed to read {}", cred_path.display()))?;
    let aes_key = if blob.starts_with(b"v10") || blob.starts_with(b"v20") {
        Some(zeroize::Zeroizing::new(read_os_crypt_key(user_data_dir)?))
    } else {
        None
    };
    let plaintext = zeroize::Zeroizing::new(decrypt_os_crypt_blob(&blob, aes_key.as_deref())?);
    let json_str = std::str::from_utf8(&plaintext)
        .context("decrypted credential payload is not valid UTF-8")?;
    let record: StoredCredentialRecord = serde_json::from_str(json_str)
        .context("decrypted credential payload is not valid StoredCredentialRecord JSON")?;
    Ok(record)
}

#[cfg(windows)]
pub fn shell_open_windows(target: &str) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::PCWSTR;

    if target.trim().is_empty() || target.chars().any(|c| c.is_control()) {
        bail!("Refusing to open empty or control-character target");
    }

    let wide: Vec<u16> = std::ffi::OsStr::new(target)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let ret = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if (ret.0 as isize) <= 32 {
        bail!("ShellExecuteW failed with code {}", ret.0 as isize);
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn shell_open_windows(_target: &str) -> Result<()> {
    bail!("shell_open_windows is only supported on Windows")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn store_redirect_matches_appdata_and_localappdata() {
        let cache = Path::new(
            r"C:\Users\Test\AppData\Local\Packages\59450PUPProgGuild.LampasLauncher_bdagfy06snw12\LocalCache",
        );
        let appdata = Path::new(r"C:\Users\Test\AppData\Roaming");
        let local = Path::new(r"C:\Users\Test\AppData\Local");

        assert_eq!(
            get_store_redirected_path_with(
                Path::new(r"C:\Users\Test\AppData\Roaming\.minecraft-lampas"),
                Some(cache),
                Some(appdata),
                Some(local),
            ),
            Some(cache.join("Roaming").join(".minecraft-lampas"))
        );

        // Exact base dir itself returns None (matches TS `if (rel)`).
        assert_eq!(
            get_store_redirected_path_with(appdata, Some(cache), Some(appdata), Some(local)),
            None
        );

        // Already inside package root returns None.
        assert_eq!(
            get_store_redirected_path_with(
                &cache.join(".minecraft-lampas"),
                Some(cache),
                Some(appdata),
                Some(local),
            ),
            None
        );

        // Outside AppData returns None.
        assert_eq!(
            get_store_redirected_path_with(
                Path::new(r"D:\Games\Lampas"),
                Some(cache),
                Some(appdata),
                Some(local),
            ),
            None
        );
    }

    #[test]
    fn aes_gcm_tamper_fails_closed() {
        let key: [u8; 32] = rand::random();
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let nonce_bytes: [u8; 12] = rand::random();
        let nonce = Nonce::from(nonce_bytes);
        let ct = cipher.encrypt(&nonce, b"secret-token".as_ref()).unwrap();

        let mut blob = Vec::new();
        blob.extend_from_slice(b"v10");
        blob.extend_from_slice(&nonce_bytes);
        blob.extend_from_slice(&ct);

        let pt = decrypt_os_crypt_blob(&blob, Some(&key)).unwrap();
        assert_eq!(pt, b"secret-token");

        // Flip last byte (tag)
        let mut tampered = blob.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        assert!(decrypt_os_crypt_blob(&tampered, Some(&key)).is_err());
    }
}
