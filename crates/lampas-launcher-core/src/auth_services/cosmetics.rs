use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use tokio::sync::{Semaphore, broadcast};

use crate::types::{CosmeticImageResult, ModCatalogEntry, UserProfile};

use super::{build_no_redirect_client, read_response_bytes_capped};
use crate::policy_config::transport_policy::{
    TransportKind, TransportPolicyOptions, fetch_with_client_and_redirect_policy,
};

pub const MAX_COSMETIC_BYTES: usize = 256 * 1024;
pub const MAX_COSMETIC_WIDTH: u32 = 2048;
pub const MAX_COSMETIC_HEIGHT: u32 = 2048;
pub const MAX_COSMETIC_PIXELS: u64 = 4 * 1024 * 1024;
pub const COSMETIC_TIMEOUT: Duration = Duration::from_secs(15);
pub const MAX_CONCURRENT_REQUESTS: usize = 4;
pub const MAX_CACHE_ENTRIES: usize = 256;
pub const MAX_PENDING_REQUESTS: usize = 64;
pub const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;
pub const COSMETIC_TTL_MS: u64 = 10 * 60 * 1000;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Debug, Clone)]
struct CachedImage {
    result: CosmeticImageResult,
    bytes: usize,
    expires_at: u64,
    last_used: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupportedImageMime {
    Png,
    Jpeg,
    Webp,
}

impl SupportedImageMime {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }

    pub fn from_content_type(ct: &str) -> Option<Self> {
        let mime = ct.split(';').next()?.trim().to_ascii_lowercase();
        match mime.as_str() {
            "image/png" => Some(Self::Png),
            "image/jpeg" => Some(Self::Jpeg),
            "image/webp" => Some(Self::Webp),
            _ => None,
        }
    }
}

pub fn read_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if bytes.len() < 24 || bytes[0..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((w, h))
}

pub fn read_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return None;
    }
    let mut offset = 2usize;
    while offset + 4 <= bytes.len() {
        if bytes[offset] != 0xff {
            offset += 1;
            continue;
        }
        while offset < bytes.len() && bytes[offset] == 0xff {
            offset += 1;
        }
        if offset >= bytes.len() {
            return None;
        }
        let marker = bytes[offset];
        offset += 1;
        if marker == 0xd8 || marker == 0xd9 {
            continue;
        }
        if marker == 0xda {
            break;
        }
        if offset + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[offset], bytes[offset + 1]]) as usize;
        if seg_len < 2 || offset + seg_len > bytes.len() {
            return None;
        }
        let is_sof = (0xc0..=0xcf).contains(&marker) && !matches!(marker, 0xc4 | 0xc8 | 0xcc);
        if is_sof && seg_len >= 7 {
            let h = u16::from_be_bytes([bytes[offset + 3], bytes[offset + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[offset + 5], bytes[offset + 6]]) as u32;
            return Some((w, h));
        }
        offset += seg_len;
    }
    None
}

pub fn read_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 30 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" => {
            let w = 1 + (bytes[24] as u32) + ((bytes[25] as u32) << 8) + ((bytes[26] as u32) << 16);
            let h = 1 + (bytes[27] as u32) + ((bytes[28] as u32) << 8) + ((bytes[29] as u32) << 16);
            Some((w, h))
        }
        b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2f => {
            let bits = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
            Some((1 + (bits & 0x3fff), 1 + ((bits >> 14) & 0x3fff)))
        }
        _ => None,
    }
}

pub fn detect_image_shape(bytes: &[u8]) -> Option<(SupportedImageMime, u32, u32)> {
    if let Some((w, h)) = read_png_dimensions(bytes) {
        return Some((SupportedImageMime::Png, w, h));
    }
    if let Some((w, h)) = read_jpeg_dimensions(bytes) {
        return Some((SupportedImageMime::Jpeg, w, h));
    }
    if let Some((w, h)) = read_webp_dimensions(bytes) {
        return Some((SupportedImageMime::Webp, w, h));
    }
    None
}

pub fn validate_avatar_identity(user: Option<&UserProfile>) -> Option<String> {
    let u = user?;
    if let Some(ref uuid_raw) = u.minecraft_uuid {
        let stripped: String = uuid_raw.chars().filter(|&c| c != '-').collect();
        if stripped.len() == 32
            && stripped.chars().all(|c| c.is_ascii_hexdigit())
            && !stripped.chars().all(|c| c == '0')
        {
            return Some(stripped);
        }
    }
    const HANDLE_ALPHABET: &[u8] =
        b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_";
    let candidate_handle = u
        .minecraft_username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| u.name.trim());
    if (1..=16).contains(&candidate_handle.len()) {
        let sanitized: Option<String> = candidate_handle
            .bytes()
            .map(|ch| {
                HANDLE_ALPHABET
                    .iter()
                    .copied()
                    .find(|&b| b == ch)
                    .map(char::from)
            })
            .collect();
        sanitized
    } else {
        None
    }
}

pub type ModIconResolver =
    Arc<dyn Fn(&str) -> Pin<Box<dyn Future<Output = Option<String>> + Send>> + Send + Sync>;

pub fn create_mod_icon_resolver(catalog: Vec<ModCatalogEntry>) -> ModIconResolver {
    let map: HashMap<String, String> = catalog
        .into_iter()
        .filter_map(|m| m.icon_url.map(|u| (m.id, u)))
        .collect();
    Arc::new(move |id: &str| {
        let found = map.get(id).cloned();
        Box::pin(async move { found })
    })
}

struct BrokerState {
    generation: u64,
    external_images: bool,
    cache: HashMap<String, CachedImage>,
    cache_bytes: usize,
    in_flight: HashMap<String, (u64, broadcast::Sender<Option<CosmeticImageResult>>)>,
}

pub struct CosmeticImageBroker {
    state: Arc<Mutex<BrokerState>>,
    semaphore: Arc<Semaphore>,
    cancel_tx: Mutex<broadcast::Sender<()>>,
    client: reqwest::Client,
}

impl Default for CosmeticImageBroker {
    fn default() -> Self {
        Self::new(true)
    }
}

impl CosmeticImageBroker {
    pub fn new(external_images: bool) -> Self {
        let (cancel_tx, _) = broadcast::channel(8);
        let client = build_no_redirect_client(COSMETIC_TIMEOUT).expect("cosmetic HTTP client");
        Self {
            state: Arc::new(Mutex::new(BrokerState {
                generation: 0,
                external_images,
                cache: HashMap::new(),
                cache_bytes: 0,
                in_flight: HashMap::new(),
            })),
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            cancel_tx: Mutex::new(cancel_tx),
            client,
        }
    }

    pub fn set_external_images(&self, enabled: bool) {
        let mut st = self.state.lock().unwrap();
        let was = st.external_images;
        st.external_images = enabled;
        drop(st);
        if was && !enabled {
            self.clear();
        }
    }

    pub fn clear(&self) {
        {
            let mut st = self.state.lock().unwrap();
            st.generation += 1;
            st.cache.clear();
            st.cache_bytes = 0;
            for (_, (_, tx)) in st.in_flight.drain() {
                let _ = tx.send(None);
            }
        }
        let mut cancel_guard = self.cancel_tx.lock().unwrap();
        let _ = cancel_guard.send(());
        let (new_tx, _) = broadcast::channel(8);
        *cancel_guard = new_tx;
    }

    pub fn cache_stats(&self) -> (usize, usize) {
        let st = self.state.lock().unwrap();
        (st.cache.len(), st.cache_bytes)
    }

    pub fn decode_data_url(data_url: &str) -> Option<(String, Vec<u8>)> {
        let rest = data_url.strip_prefix("data:")?;
        let (meta, payload) = rest.split_once(";base64,")?;
        if !matches!(meta, "image/png" | "image/jpeg" | "image/webp") {
            return None;
        }
        let bytes = BASE64.decode(payload.trim()).ok()?;
        Some((meta.to_string(), bytes))
    }

    pub async fn get_avatar(&self, user: Option<&UserProfile>) -> Option<CosmeticImageResult> {
        let identity = validate_avatar_identity(user)?;
        let key = format!("avatar:{identity}");
        let url = format!("https://mc-heads.net/avatar/{identity}/64");
        self.get_or_fetch(&key, &url).await
    }

    pub async fn get_mod_icon(
        &self,
        id: &str,
        resolver: &ModIconResolver,
    ) -> Option<CosmeticImageResult> {
        if id.is_empty()
            || id.len() > 128
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return None;
        }
        let generation = {
            let st = self.state.lock().unwrap();
            if !st.external_images {
                return None;
            }
            st.generation
        };
        let url = resolver(id).await?;
        {
            let st = self.state.lock().unwrap();
            if !st.external_images || st.generation != generation {
                return None;
            }
        }
        let key = format!("mod:{id}:{url}");
        self.get_or_fetch(&key, &url).await
    }

    pub async fn get_or_fetch(&self, key: &str, url: &str) -> Option<CosmeticImageResult> {
        let now = now_ms();
        let (generation, existing_rx, cancel_rx) = {
            let mut st = self.state.lock().unwrap();
            if !st.external_images {
                return None;
            }
            if let Some(entry) = st.cache.get_mut(key) {
                if entry.expires_at > now {
                    entry.last_used = now;
                    return Some(entry.result.clone());
                } else {
                    let b = entry.bytes;
                    st.cache.remove(key);
                    st.cache_bytes = st.cache_bytes.saturating_sub(b);
                }
            }
            let generation = st.generation;
            if let Some((in_gen, tx)) = st.in_flight.get(key) {
                if *in_gen == generation {
                    (generation, Some(tx.subscribe()), None)
                } else {
                    return None;
                }
            } else {
                if st.in_flight.len() >= MAX_PENDING_REQUESTS {
                    return None;
                }
                let (tx, _) = broadcast::channel(4);
                st.in_flight.insert(key.to_string(), (generation, tx));
                let cancel_rx = self.cancel_tx.lock().unwrap().subscribe();
                (generation, None, Some(cancel_rx))
            }
        };

        if let Some(mut rx) = existing_rx {
            return rx.recv().await.ok().flatten();
        }

        let mut cancel_rx = cancel_rx.unwrap();
        let res = tokio::select! {
            _ = cancel_rx.recv() => None,
            fetched = self.fetch_with_limit(url) => fetched,
        };

        let mut st = self.state.lock().unwrap();
        let tx = st.in_flight.remove(key).map(|(_, tx)| tx);
        let final_res = if st.generation == generation && st.external_images {
            if let Some(ref img) = res {
                Self::insert_cache(&mut st, key, img.clone());
            }
            res
        } else {
            None
        };
        drop(st);
        if let Some(tx) = tx {
            let _ = tx.send(final_res.clone());
        }
        final_res
    }

    async fn fetch_with_limit(&self, url: &str) -> Option<CosmeticImageResult> {
        let _permit = self.semaphore.acquire().await.ok()?;
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::ACCEPT,
            reqwest::header::HeaderValue::from_static("image/png,image/jpeg,image/webp"),
        );
        let options = TransportPolicyOptions {
            kind: TransportKind::Cosmetic,
            max_redirects: Some(2),
            ..TransportPolicyOptions::new(TransportKind::Cosmetic)
        };
        let resp =
            fetch_with_client_and_redirect_policy(&self.client, url, Some(headers), &options)
                .await
                .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let declared_mime = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);

        let bytes = read_response_bytes_capped(resp, MAX_COSMETIC_BYTES)
            .await
            .ok()?;
        let (mime, w, h) = detect_image_shape(&bytes)?;
        if w < 1
            || h < 1
            || w > MAX_COSMETIC_WIDTH
            || h > MAX_COSMETIC_HEIGHT
            || (w as u64) * (h as u64) > MAX_COSMETIC_PIXELS
        {
            return None;
        }
        if let Some(ref ct) = declared_mime {
            match SupportedImageMime::from_content_type(ct) {
                Some(parsed_mime) if parsed_mime == mime => {}
                _ => return None,
            }
        }

        let b64 = BASE64.encode(&bytes);
        let mime_str = mime.as_str().to_string();
        Some(CosmeticImageResult {
            data_url: format!("data:{mime_str};base64,{b64}"),
            mime_type: mime_str,
            width: w,
            height: h,
        })
    }

    fn insert_cache(st: &mut BrokerState, key: &str, result: CosmeticImageResult) {
        let bytes = (result.data_url.len() * 3) / 4;
        if let Some(prev) = st.cache.remove(key) {
            st.cache_bytes = st.cache_bytes.saturating_sub(prev.bytes);
        }
        let now = now_ms();
        st.cache.insert(
            key.to_string(),
            CachedImage {
                result,
                bytes,
                expires_at: now + COSMETIC_TTL_MS,
                last_used: now,
            },
        );
        st.cache_bytes += bytes;

        while st.cache.len() > MAX_CACHE_ENTRIES || st.cache_bytes > MAX_CACHE_BYTES {
            let oldest_key = st
                .cache
                .iter()
                .min_by_key(|(_, v)| v.last_used)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest_key {
                if let Some(removed) = st.cache.remove(&k) {
                    st.cache_bytes = st.cache_bytes.saturating_sub(removed.bytes);
                }
            } else {
                break;
            }
        }
    }
}
