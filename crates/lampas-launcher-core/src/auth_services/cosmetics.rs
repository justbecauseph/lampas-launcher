use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::alphabet::STANDARD as BASE64_ALPHABET;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder, ImageFormat, Rgba, RgbaImage};
use serde::Deserialize;
use tokio::sync::{Semaphore, broadcast};
use url::Url;

use crate::types::{CosmeticImageResult, ModCatalogEntry, UserProfile};

use super::{build_no_redirect_client, read_response_bytes_capped};
use crate::policy_config::portal_policy::{PortalPolicy, is_exact_loopback_host};
use crate::policy_config::transport_policy::{
    TransportKind, TransportPolicyOptions, fetch_with_client_and_redirect_policy,
};

pub const MOJANG_SESSION_PROFILE_BASE: &str =
    "https://sessionserver.mojang.com/session/minecraft/profile/";
const MOJANG_TEXTURE_HOST: &str = "textures.minecraft.net";
pub const MAX_MOJANG_PROFILE_BYTES: usize = 64 * 1024;
pub const MAX_SKIN_BYTES: usize = 64 * 1024;
pub const AVATAR_OUTPUT_SIZE: u32 = 64;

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
pub const NEGATIVE_MISSING_TTL_MS: u64 = 10 * 60 * 1000;
pub const NEGATIVE_FAILURE_TTL_MS: u64 = 60 * 1000;

const BASE64_LENIENT_PADDING: GeneralPurpose = GeneralPurpose::new(
    &BASE64_ALPHABET,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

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

enum FetchOutcome {
    Image(CosmeticImageResult),
    Missing,
    Failed,
    UncachedNone,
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

/// Validates and normalizes the player's Minecraft UUID (32 lowercase hex digits)
/// for Mojang's session server profile lookup.
pub fn validate_avatar_identity(user: Option<&UserProfile>) -> Option<String> {
    let uuid_raw = user?.minecraft_uuid.as_deref()?;
    let stripped: String = uuid_raw
        .trim()
        .chars()
        .filter(|&c| c != '-')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if stripped.len() == 32
        && stripped.chars().all(|c| c.is_ascii_hexdigit())
        && !stripped.chars().all(|c| c == '0')
    {
        Some(stripped)
    } else {
        None
    }
}

fn is_valid_texture_path(path: &str) -> bool {
    let Some(hash) = path.strip_prefix("/texture/") else {
        return false;
    };
    (1..=128).contains(&hash.len()) && hash.chars().all(|c| c.is_ascii_hexdigit())
}

/// Validates a Mojang skin texture URL and upgrades HTTP to HTTPS on `textures.minecraft.net`.
pub fn validate_mojang_texture_url(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw).ok()?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host != MOJANG_TEXTURE_HOST || parsed.port().is_some() {
        return None;
    }
    if !is_valid_texture_path(parsed.path()) {
        return None;
    }
    Some(format!("https://{MOJANG_TEXTURE_HOST}{}", parsed.path()))
}

fn resolve_skin_texture_url(raw: &str, profile_base: &str) -> Option<String> {
    if let Some(url) = validate_mojang_texture_url(raw) {
        return Some(url);
    }
    if !PortalPolicy::is_loopback_allowed() {
        return None;
    }
    let base = Url::parse(profile_base).ok()?;
    let base_host = base.host_str()?;
    if !is_exact_loopback_host(base_host) {
        return None;
    }
    let parsed = Url::parse(raw).ok()?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }
    if parsed.origin() != base.origin() || !is_valid_texture_path(parsed.path()) {
        return None;
    }
    Some(parsed.to_string())
}

#[derive(Deserialize)]
struct MojangProfile {
    #[serde(default)]
    properties: Vec<MojangProfileProperty>,
}

#[derive(Deserialize)]
struct MojangProfileProperty {
    name: String,
    value: String,
}

#[derive(Deserialize)]
struct MojangTexturesPayload {
    textures: MojangTexturesMap,
}

#[derive(Deserialize)]
struct MojangTexturesMap {
    #[serde(rename = "SKIN")]
    skin: Option<MojangSkinEntry>,
}

#[derive(Deserialize)]
struct MojangSkinEntry {
    url: String,
}

fn extract_skin_texture_url(profile_bytes: &[u8]) -> Result<Option<String>, ()> {
    let profile: MojangProfile = serde_json::from_slice(profile_bytes).map_err(|_| ())?;
    let Some(prop) = profile.properties.iter().find(|p| p.name == "textures") else {
        return Ok(None);
    };
    let compact: String = prop
        .value
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let decoded = BASE64_LENIENT_PADDING.decode(compact).map_err(|_| ())?;
    let payload: MojangTexturesPayload = serde_json::from_slice(&decoded).map_err(|_| ())?;
    Ok(payload.textures.skin.map(|s| s.url))
}

/// Old 64x32 skins often fill the unused hat area with a solid color.
/// Like Minecraft itself, hide the hat layer when it has no transparent pixels.
fn has_legacy_opaque_hat(skin: &RgbaImage) -> bool {
    for y in 0..32 {
        for x in 32..64 {
            if skin.get_pixel(x, y).0[3] < 128 {
                return false;
            }
        }
    }
    true
}

/// Renders a 64x64 crisp nearest-neighbor player head PNG (face + hat layer)
/// from a 64x64 or legacy 64x32 Minecraft skin PNG.
pub fn render_minecraft_head_png(skin_png: &[u8]) -> Option<Vec<u8>> {
    let (w, h) = read_png_dimensions(skin_png)?;
    if w != 64 || (h != 64 && h != 32) {
        return None;
    }
    let skin = image::load_from_memory_with_format(skin_png, ImageFormat::Png)
        .ok()?
        .into_rgba8();
    if skin.width() != 64 || (skin.height() != 64 && skin.height() != 32) {
        return None;
    }

    let draw_hat = !(skin.height() == 32 && has_legacy_opaque_hat(&skin));
    let scale = AVATAR_OUTPUT_SIZE / 8;
    let mut out = RgbaImage::new(AVATAR_OUTPUT_SIZE, AVATAR_OUTPUT_SIZE);

    for y in 0..8u32 {
        for x in 0..8u32 {
            let base = skin.get_pixel(8 + x, 8 + y).0;
            let pixel = if draw_hat {
                let hat = skin.get_pixel(40 + x, 8 + y).0;
                let a = hat[3] as u32;
                if a == 0 {
                    [base[0], base[1], base[2], 255]
                } else if a == 255 {
                    [hat[0], hat[1], hat[2], 255]
                } else {
                    let inv_a = 255 - a;
                    [
                        ((hat[0] as u32 * a + base[0] as u32 * inv_a + 127) / 255) as u8,
                        ((hat[1] as u32 * a + base[1] as u32 * inv_a + 127) / 255) as u8,
                        ((hat[2] as u32 * a + base[2] as u32 * inv_a + 127) / 255) as u8,
                        255,
                    ]
                }
            } else {
                [base[0], base[1], base[2], 255]
            };

            let rgba = Rgba(pixel);
            for dy in 0..scale {
                for dx in 0..scale {
                    out.put_pixel(x * scale + dx, y * scale + dy, rgba);
                }
            }
        }
    }

    let mut png_bytes = Vec::new();
    PngEncoder::new(&mut png_bytes)
        .write_image(
            out.as_raw(),
            AVATAR_OUTPUT_SIZE,
            AVATAR_OUTPUT_SIZE,
            ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(png_bytes)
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
    negative_cache: HashMap<String, u64>,
    cache_bytes: usize,
    in_flight: HashMap<String, (u64, broadcast::Sender<Option<CosmeticImageResult>>)>,
}

struct InFlightGuard {
    state: Arc<Mutex<BrokerState>>,
    key: String,
    generation: u64,
    completed: bool,
}

impl InFlightGuard {
    fn complete(mut self, outcome: FetchOutcome) -> Option<CosmeticImageResult> {
        self.completed = true;
        let mut st = self.state.lock().unwrap();
        let tx = if st
            .in_flight
            .get(&self.key)
            .is_some_and(|(in_gen, _)| *in_gen == self.generation)
        {
            st.in_flight.remove(&self.key).map(|(_, tx)| tx)
        } else {
            None
        };
        let final_res = if st.generation == self.generation && st.external_images {
            match outcome {
                FetchOutcome::Image(img) => {
                    st.negative_cache.remove(&self.key);
                    CosmeticImageBroker::insert_cache(&mut st, &self.key, img.clone());
                    Some(img)
                }
                FetchOutcome::Missing => {
                    CosmeticImageBroker::insert_negative_cache(
                        &mut st,
                        &self.key,
                        NEGATIVE_MISSING_TTL_MS,
                    );
                    None
                }
                FetchOutcome::Failed => {
                    CosmeticImageBroker::insert_negative_cache(
                        &mut st,
                        &self.key,
                        NEGATIVE_FAILURE_TTL_MS,
                    );
                    None
                }
                FetchOutcome::UncachedNone => None,
            }
        } else {
            None
        };
        drop(st);
        if let Some(tx) = tx {
            let _ = tx.send(final_res.clone());
        }
        final_res
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let tx = {
            let Ok(mut st) = self.state.lock() else {
                return;
            };
            if st
                .in_flight
                .get(&self.key)
                .is_some_and(|(in_gen, _)| *in_gen == self.generation)
            {
                st.in_flight.remove(&self.key).map(|(_, tx)| tx)
            } else {
                None
            }
        };
        if let Some(tx) = tx {
            let _ = tx.send(None);
        }
    }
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
                negative_cache: HashMap::new(),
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
            st.negative_cache.clear();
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
        self.get_avatar_from_profile_base(user, MOJANG_SESSION_PROFILE_BASE)
            .await
    }

    pub async fn get_avatar_from_profile_base(
        &self,
        user: Option<&UserProfile>,
        profile_base: &str,
    ) -> Option<CosmeticImageResult> {
        let uuid = validate_avatar_identity(user)?;
        let key = format!("avatar:{uuid}");
        self.get_or_load(&key, || self.fetch_mojang_avatar(&uuid, profile_base))
            .await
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
        self.get_or_load(key, || async {
            match self.fetch_with_limit(url).await {
                Some(img) => FetchOutcome::Image(img),
                None => FetchOutcome::UncachedNone,
            }
        })
        .await
    }

    async fn get_or_load<F, Fut>(&self, key: &str, loader: F) -> Option<CosmeticImageResult>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = FetchOutcome>,
    {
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
            if let Some(&neg_expires) = st.negative_cache.get(key) {
                if neg_expires > now {
                    return None;
                } else {
                    st.negative_cache.remove(key);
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

        let guard = InFlightGuard {
            state: Arc::clone(&self.state),
            key: key.to_string(),
            generation,
            completed: false,
        };
        let mut cancel_rx = cancel_rx.unwrap();
        let outcome = tokio::select! {
            _ = cancel_rx.recv() => FetchOutcome::UncachedNone,
            fetched = loader() => fetched,
        };

        guard.complete(outcome)
    }

    async fn fetch_mojang_avatar(&self, uuid: &str, profile_base: &str) -> FetchOutcome {
        let Ok(_permit) = self.semaphore.acquire().await else {
            return FetchOutcome::Failed;
        };
        let profile_url = format!("{}/{uuid}", profile_base.trim_end_matches('/'));
        let mut profile_headers = reqwest::header::HeaderMap::new();
        profile_headers.insert(
            reqwest::header::ACCEPT,
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        let no_redirect = TransportPolicyOptions {
            kind: TransportKind::Cosmetic,
            max_redirects: Some(0),
            ..TransportPolicyOptions::new(TransportKind::Cosmetic)
        };
        let Ok(profile_resp) = fetch_with_client_and_redirect_policy(
            &self.client,
            &profile_url,
            Some(profile_headers),
            &no_redirect,
        )
        .await
        else {
            return FetchOutcome::Failed;
        };

        if profile_resp.status().as_u16() == 204 {
            return FetchOutcome::Missing;
        }
        if !profile_resp.status().is_success() {
            return FetchOutcome::Failed;
        }
        let Ok(profile_bytes) =
            read_response_bytes_capped(profile_resp, MAX_MOJANG_PROFILE_BYTES).await
        else {
            return FetchOutcome::Failed;
        };

        let raw_texture_url = match extract_skin_texture_url(&profile_bytes) {
            Ok(Some(url)) => url,
            Ok(None) => return FetchOutcome::Missing,
            Err(()) => return FetchOutcome::Failed,
        };
        let Some(texture_url) = resolve_skin_texture_url(&raw_texture_url, profile_base) else {
            return FetchOutcome::Failed;
        };

        let mut skin_headers = reqwest::header::HeaderMap::new();
        skin_headers.insert(
            reqwest::header::ACCEPT,
            reqwest::header::HeaderValue::from_static("image/png"),
        );
        let Ok(skin_resp) = fetch_with_client_and_redirect_policy(
            &self.client,
            &texture_url,
            Some(skin_headers),
            &no_redirect,
        )
        .await
        else {
            return FetchOutcome::Failed;
        };
        if !skin_resp.status().is_success() {
            return FetchOutcome::Failed;
        }
        if let Some(ct) = skin_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            && SupportedImageMime::from_content_type(ct) != Some(SupportedImageMime::Png)
        {
            return FetchOutcome::Failed;
        }

        let Ok(skin_bytes) = read_response_bytes_capped(skin_resp, MAX_SKIN_BYTES).await else {
            return FetchOutcome::Failed;
        };
        let Some(head_png) = render_minecraft_head_png(&skin_bytes) else {
            return FetchOutcome::Failed;
        };

        let b64 = BASE64.encode(&head_png);
        let mime_str = SupportedImageMime::Png.as_str().to_string();
        FetchOutcome::Image(CosmeticImageResult {
            data_url: format!("data:{mime_str};base64,{b64}"),
            mime_type: mime_str,
            width: AVATAR_OUTPUT_SIZE,
            height: AVATAR_OUTPUT_SIZE,
        })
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

    fn insert_negative_cache(st: &mut BrokerState, key: &str, ttl_ms: u64) {
        let now = now_ms();
        st.negative_cache.insert(key.to_string(), now + ttl_ms);
        while st.negative_cache.len() > MAX_CACHE_ENTRIES {
            let earliest_key = st
                .negative_cache
                .iter()
                .min_by_key(|(_, exp)| **exp)
                .map(|(k, _)| k.clone());
            if let Some(k) = earliest_key {
                st.negative_cache.remove(&k);
            } else {
                break;
            }
        }
    }
}
