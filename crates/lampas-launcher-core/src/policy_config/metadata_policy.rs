use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde_json::{Map, Value};
use thiserror::Error;
use url::Url;

use crate::types::{
    AppliedConfigPatchState, InstallationState, InstalledFileEntry, ReleaseDescriptor,
};

use super::path_policy::{
    PathContainmentError, canonicalize_relative_path, is_options_keybind_patch, is_path_protected,
    is_preserved_seed_file, normalize_path_key, validate_digest_string,
};
use super::portal_policy::{PortalPolicy, is_approved_remote_host, is_exact_loopback_host};

pub const MAX_SUPPORTED_PROTOCOL: u32 = 3;
pub const RELEASE_SCHEMA_VERSION: u32 = 1;
pub const MANIFEST_SCHEMA_VERSION: u32 = 2;

const MAX_STRING: usize = 4096;
const MAX_ID: usize = 128;
const MAX_ARRAY: usize = 100_000;
pub const MAX_FILE_SIZE: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_TOTAL_FILE_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const PROTOTYPE_KEYS: &[&str] = &["__proto__", "constructor", "prototype"];

#[derive(Debug, Error)]
pub enum MetadataPolicyError {
    #[error("{0}")]
    Schema(String),
    #[error("{0}")]
    Integrity(String),
    #[error(transparent)]
    Path(#[from] PathContainmentError),
}

fn fail<T>(msg: impl Into<String>) -> Result<T, MetadataPolicyError> {
    Err(MetadataPolicyError::Schema(msg.into()))
}

fn record<'a>(
    value: &'a Value,
    context: &str,
) -> Result<&'a Map<String, Value>, MetadataPolicyError> {
    let Some(obj) = value.as_object() else {
        return fail(format!("{context} must be an object."));
    };
    for key in obj.keys() {
        if PROTOTYPE_KEYS.contains(&key.as_str()) {
            return fail(format!(
                "{context} contains a prohibited property key '{key}'."
            ));
        }
    }
    Ok(obj)
}

fn check_keys(
    obj: &Map<String, Value>,
    allowed: &[&str],
    context: &str,
) -> Result<(), MetadataPolicyError> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return fail(format!("{context} contains an unknown property '{key}'."));
        }
    }
    Ok(())
}

fn string_value<'a>(
    value: &'a Value,
    context: &str,
    max: usize,
) -> Result<&'a str, MetadataPolicyError> {
    let Some(s) = value.as_str() else {
        return fail(format!(
            "{context} must be a non-empty string of at most {max} characters."
        ));
    };
    if s.is_empty() || s.len() > max || s.bytes().any(|b| b <= 0x1f || b == 0x7f) {
        return fail(format!(
            "{context} must be a non-empty string of at most {max} characters."
        ));
    }
    Ok(s)
}

fn text_value<'a>(
    value: &'a Value,
    context: &str,
    max: usize,
) -> Result<&'a str, MetadataPolicyError> {
    let Some(s) = value.as_str() else {
        return fail(format!(
            "{context} must be text of at most {max} characters."
        ));
    };
    if s.len() > max
        || s.bytes()
            .any(|b| matches!(b, 0x00..=0x08 | 0x0b | 0x0c | 0x0e..=0x1f | 0x7f))
    {
        return fail(format!(
            "{context} must be text of at most {max} characters."
        ));
    }
    Ok(s)
}

fn version_str<'a>(value: &'a Value, context: &str) -> Result<&'a str, MetadataPolicyError> {
    let s = string_value(value, context, 128)?;
    let valid = s.bytes().enumerate().all(|(idx, b)| {
        if idx == 0 {
            b.is_ascii_alphanumeric()
        } else {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-')
        }
    });
    if !valid {
        return fail(format!("{context} has an invalid version format."));
    }
    Ok(s)
}

fn numeric_version<'a>(value: &'a Value, context: &str) -> Result<&'a str, MetadataPolicyError> {
    let s = version_str(value, context)?;
    let core = s.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return fail(format!("{context} must be a numeric semantic version."));
    }
    Ok(s)
}

fn integer_value(
    value: &Value,
    context: &str,
    min: u64,
    max: u64,
) -> Result<u64, MetadataPolicyError> {
    let Some(n) = value.as_u64() else {
        return fail(format!(
            "{context} must be an integer between {min} and {max}."
        ));
    };
    if n < min || n > max {
        return fail(format!(
            "{context} must be an integer between {min} and {max}."
        ));
    }
    Ok(n)
}

fn url_value<'a>(value: &'a Value, context: &str) -> Result<&'a str, MetadataPolicyError> {
    let s = string_value(value, context, 2048)?;
    if s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return fail(format!(
            "{context} must not contain whitespace or control characters."
        ));
    }
    if s.starts_with('/') && !s.starts_with("//") {
        if s.contains('\\') {
            return fail(format!("{context} must not contain backslashes."));
        }
        return Ok(s);
    }
    let parsed = Url::parse(s).map_err(|_| {
        MetadataPolicyError::Schema(format!(
            "{context} must be an HTTP(S) URL or a root-relative path."
        ))
    })?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return fail(format!("{context} must use HTTP or HTTPS."));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return fail(format!("{context} must not contain embedded credentials."));
    }
    let Some(host) = parsed.host_str() else {
        return fail(format!("{context} must include a host."));
    };
    if parsed.scheme() == "http"
        && !(is_exact_loopback_host(host) && PortalPolicy::is_loopback_allowed())
    {
        return fail(format!(
            "{context} must use HTTPS (plaintext HTTP is limited to permitted loopback development)."
        ));
    }
    Ok(s)
}

fn validate_loader(value: &Value, context: &str) -> Result<(), MetadataPolicyError> {
    let loader = record(value, context)?;
    check_keys(loader, &["type", "version"], context)?;
    if loader.get("type").and_then(|v| v.as_str()) != Some("fabric") {
        return fail(format!("{context}.type must be 'fabric'."));
    }
    let ver = loader
        .get("version")
        .ok_or_else(|| MetadataPolicyError::Schema(format!("{context}.version is required.")))?;
    string_value(ver, &format!("{context}.version"), 128)?;
    Ok(())
}

fn validate_manifest_url_identity(
    url: &str,
    release_version: &str,
    context: &str,
) -> Result<(), MetadataPolicyError> {
    let pathname = if url.starts_with('/') {
        url.to_string()
    } else {
        let parsed = Url::parse(url)
            .map_err(|_| MetadataPolicyError::Schema(format!("{context} is malformed.")))?;
        let host = parsed.host_str().unwrap_or("");
        let origin_ok = match parsed.scheme() {
            "https" => is_approved_remote_host(host),
            "http" => is_exact_loopback_host(host) && PortalPolicy::is_loopback_allowed(),
            _ => false,
        };
        if !origin_ok {
            return fail(format!(
                "{context} origin '{}' is not an approved Portal origin.",
                parsed.origin().ascii_serialization()
            ));
        }
        parsed.path().to_string()
    };

    let Some(rest) = pathname.strip_prefix("/api/v1/releases/") else {
        return fail(format!("{context} must target the release manifest route."));
    };
    let Some((ver_part, suffix)) = rest.split_once('/') else {
        return fail(format!("{context} must target the release manifest route."));
    };
    if suffix != "client-manifest" && suffix != "server-manifest" {
        return fail(format!("{context} must target the release manifest route."));
    }
    if ver_part != release_version {
        return fail(format!(
            "{context} does not belong to release {release_version}."
        ));
    }
    Ok(())
}

fn validate_json_value(
    value: &Value,
    context: &str,
    depth: usize,
) -> Result<(), MetadataPolicyError> {
    if depth > 20 {
        return fail(format!("{context} is nested too deeply."));
    }
    match value {
        Value::Null | Value::Bool(_) => Ok(()),
        Value::String(s) => {
            if s.len() > MAX_STRING {
                return fail(format!("{context} string is too long."));
            }
            Ok(())
        }
        Value::Number(n) => {
            if !n.as_f64().is_some_and(f64::is_finite) {
                return fail(format!("{context} contains a non-finite number."));
            }
            Ok(())
        }
        Value::Array(arr) => {
            if arr.len() > MAX_ARRAY {
                return fail(format!("{context} array is too large."));
            }
            for (idx, item) in arr.iter().enumerate() {
                validate_json_value(item, &format!("{context}[{idx}]"), depth + 1)?;
            }
            Ok(())
        }
        Value::Object(obj) => {
            if obj.len() > 256 {
                return fail(format!("{context} has too many properties."));
            }
            for (k, v) in obj {
                if PROTOTYPE_KEYS.contains(&k.as_str()) {
                    return fail(format!("{context} contains prohibited key '{k}'."));
                }
                validate_json_value(v, &format!("{context}.{k}"), depth + 1)?;
            }
            Ok(())
        }
    }
}

fn plain_file_name<'a>(
    value: &'a Value,
    context: &str,
    max: usize,
) -> Result<&'a str, MetadataPolicyError> {
    let s = string_value(value, context, max)?;
    if s == "." || s == ".." || s.contains(['/', '\\', ':']) {
        return fail(format!("{context} must be a plain file name."));
    }
    Ok(s)
}

fn validate_launch(value: &Value, context: &str) -> Result<(), MetadataPolicyError> {
    let launch = record(value, context)?;
    if let Some(v) = launch.get("autoConnect")
        && !v.is_null()
        && !v.is_boolean()
    {
        return fail(format!("{context}.autoConnect must be a boolean."));
    }
    if let Some(v) = launch.get("server")
        && !v.is_null()
    {
        let server = string_value(v, &format!("{context}.server"), 255)?;
        if server.chars().any(char::is_whitespace) || server.contains("://") {
            return fail(format!("{context}.server must be a host[:port] address."));
        }
    }
    if let Some(v) = launch.get("requiredResourcePacks")
        && !v.is_null()
    {
        let Some(packs) = v.as_array() else {
            return fail(format!("{context}.requiredResourcePacks must be an array."));
        };
        if packs.len() > 256 {
            return fail(format!("{context}.requiredResourcePacks is too large."));
        }
        for (idx, pack) in packs.iter().enumerate() {
            let ctx = format!("{context}.requiredResourcePacks[{idx}]");
            let obj = record(pack, &ctx)?;
            string_value(
                obj.get("id").unwrap_or(&Value::Null),
                &format!("{ctx}.id"),
                MAX_ID,
            )?;
            plain_file_name(
                obj.get("filename").unwrap_or(&Value::Null),
                &format!("{ctx}.filename"),
                255,
            )?;
            let raw_path = string_value(
                obj.get("path").unwrap_or(&Value::Null),
                &format!("{ctx}.path"),
                MAX_STRING,
            )?;
            canonicalize_relative_path(raw_path)?;
            let sha256 = string_value(
                obj.get("sha256").unwrap_or(&Value::Null),
                &format!("{ctx}.sha256"),
                128,
            )?;
            validate_digest_string(sha256, true)?;
            if let Some(sha1) = obj.get("sha1")
                && !sha1.is_null()
            {
                string_value(sha1, &format!("{ctx}.sha1"), 128)?;
            }
        }
    }
    Ok(())
}

fn validate_server_resource_pack(value: &Value, context: &str) -> Result<(), MetadataPolicyError> {
    match value {
        Value::String(_) => {
            url_value(value, context)?;
        }
        Value::Object(_) => {
            let obj = record(value, context)?;
            validate_json_value(value, context, 0)?;
            for (key, v) in obj {
                let lower = key.to_ascii_lowercase();
                if (lower == "download" || lower.ends_with("url")) && !v.is_null() {
                    url_value(v, &format!("{context}.{key}"))?;
                }
            }
        }
        _ => return fail(format!("{context} must be an object or URL string.")),
    }
    Ok(())
}

fn validate_manifest_download(value: &Value, context: &str) -> Result<(), MetadataPolicyError> {
    match value {
        Value::Object(_) => {
            let obj = record(value, context)?;
            check_keys(obj, &["url", "provider"], context)?;
            url_value(
                obj.get("url").unwrap_or(&Value::Null),
                &format!("{context}.url"),
            )?;
            if let Some(p) = obj.get("provider")
                && !p.is_null()
            {
                string_value(p, &format!("{context}.provider"), 64)?;
            }
            Ok(())
        }
        Value::String(_) => {
            url_value(value, context)?;
            Ok(())
        }
        _ => fail(format!(
            "{context} must be an object with 'url' or a URL string."
        )),
    }
}

fn optional_url(obj: &Map<String, Value>, key: &str, ctx: &str) -> Result<(), MetadataPolicyError> {
    if let Some(v) = obj.get(key)
        && !v.is_null()
    {
        url_value(v, &format!("{ctx}.{key}"))?;
    }
    Ok(())
}

pub fn validate_release_descriptor(
    value: &Value,
) -> Result<ReleaseDescriptor, MetadataPolicyError> {
    let release = record(value, "release descriptor")?;
    check_keys(
        release,
        &[
            "$schema",
            "schemaVersion",
            "pack",
            "version",
            "minecraft",
            "loader",
            "minimumLauncherVersion",
            "protocol",
            "status",
            "gitCommit",
            "created",
            "clientManifest",
            "serverManifest",
            "totalMods",
            "totalFiles",
            "launch",
            "signature",
            "serverResourcePack",
        ],
        "release descriptor",
    )?;

    if release.get("schemaVersion").and_then(|v| v.as_u64()) != Some(RELEASE_SCHEMA_VERSION as u64)
    {
        return fail(format!(
            "release descriptor.schemaVersion must be {RELEASE_SCHEMA_VERSION}."
        ));
    }
    if let Some(schema) = release.get("$schema") {
        string_value(schema, "release descriptor.$schema", 2048)?;
    }

    let release_version = version_str(
        release.get("version").unwrap_or(&Value::Null),
        "release descriptor.version",
    )?;
    string_value(
        release.get("pack").unwrap_or(&Value::Null),
        "release descriptor.pack",
        256,
    )?;
    string_value(
        release.get("minecraft").unwrap_or(&Value::Null),
        "release descriptor.minecraft",
        128,
    )?;
    validate_loader(
        release.get("loader").unwrap_or(&Value::Null),
        "release descriptor.loader",
    )?;
    numeric_version(
        release
            .get("minimumLauncherVersion")
            .unwrap_or(&Value::Null),
        "release descriptor.minimumLauncherVersion",
    )?;
    integer_value(
        release.get("protocol").unwrap_or(&Value::Null),
        "release descriptor.protocol",
        0,
        255,
    )?;
    string_value(
        release.get("created").unwrap_or(&Value::Null),
        "release descriptor.created",
        128,
    )?;

    let client_manifest = url_value(
        release.get("clientManifest").unwrap_or(&Value::Null),
        "release descriptor.clientManifest",
    )?;
    let server_manifest = url_value(
        release.get("serverManifest").unwrap_or(&Value::Null),
        "release descriptor.serverManifest",
    )?;
    validate_manifest_url_identity(
        client_manifest,
        release_version,
        "release descriptor.clientManifest",
    )?;
    validate_manifest_url_identity(
        server_manifest,
        release_version,
        "release descriptor.serverManifest",
    )?;
    if !client_manifest.starts_with('/')
        && !server_manifest.starts_with('/')
        && let (Ok(c), Ok(s)) = (Url::parse(client_manifest), Url::parse(server_manifest))
        && c.origin() != s.origin()
    {
        return fail("release descriptor manifests must share the same origin.");
    }

    if let Some(launch) = release.get("launch")
        && !launch.is_null()
    {
        validate_launch(launch, "release descriptor.launch")?;
    }
    if let Some(pack) = release.get("serverResourcePack")
        && !pack.is_null()
    {
        validate_server_resource_pack(pack, "release descriptor.serverResourcePack")?;
    }

    if let Some(status) = release.get("status") {
        string_value(status, "release descriptor.status", 32)?;
    }
    if let Some(commit) = release.get("gitCommit")
        && !commit.is_null()
    {
        string_value(commit, "release descriptor.gitCommit", 128)?;
    }
    if let Some(sig) = release.get("signature")
        && !sig.is_null()
    {
        string_value(sig, "release descriptor.signature", 4096)?;
    }
    if let Some(tm) = release.get("totalMods") {
        integer_value(tm, "release descriptor.totalMods", 0, u32::MAX as u64)?;
    }
    if let Some(tf) = release.get("totalFiles") {
        integer_value(tf, "release descriptor.totalFiles", 0, u32::MAX as u64)?;
    }

    serde_json::from_value(value.clone())
        .map_err(|e| MetadataPolicyError::Schema(format!("Invalid release descriptor: {e}")))
}

pub fn validate_client_manifest(
    value: &Value,
    release: &ReleaseDescriptor,
) -> Result<(), MetadataPolicyError> {
    let manifest = record(value, "client manifest")?;
    check_keys(
        manifest,
        &[
            "$schema",
            "schemaVersion",
            "pack",
            "version",
            "target",
            "minecraft",
            "loader",
            "protocol",
            "mods",
            "files",
            "configPatches",
            "resourcePack",
        ],
        "client manifest",
    )?;

    if let Some(schema) = manifest.get("$schema") {
        string_value(schema, "client manifest.$schema", 2048)?;
    }
    if manifest.get("schemaVersion").and_then(|v| v.as_u64())
        != Some(MANIFEST_SCHEMA_VERSION as u64)
    {
        return fail(format!(
            "client manifest.schemaVersion must be {MANIFEST_SCHEMA_VERSION}."
        ));
    }
    if manifest.get("pack").and_then(|v| v.as_str()) != Some(release.pack.as_str()) {
        return fail("client manifest.pack does not match release descriptor.");
    }
    if manifest.get("version").and_then(|v| v.as_str()) != Some(release.version.as_str()) {
        return fail(format!(
            "client manifest.version does not match release {}.",
            release.version
        ));
    }
    if manifest.get("target").and_then(|v| v.as_str()) != Some("client") {
        return fail("client manifest.target must be 'client'.");
    }
    if manifest.get("minecraft").and_then(|v| v.as_str()) != Some(release.minecraft.as_str()) {
        return fail("client manifest.minecraft does not match release descriptor.");
    }
    validate_loader(
        manifest.get("loader").unwrap_or(&Value::Null),
        "client manifest.loader",
    )?;
    if manifest
        .get("loader")
        .and_then(|l| l.get("version"))
        .and_then(|v| v.as_str())
        != Some(release.loader.version.as_str())
    {
        return fail("client manifest.loader.version does not match release descriptor.");
    }
    if manifest.get("protocol").and_then(|v| v.as_u64()) != Some(release.protocol as u64) {
        return fail("client manifest.protocol does not match release descriptor.");
    }

    let Some(files) = manifest.get("files").and_then(|v| v.as_array()) else {
        return fail("client manifest.files must be an array.");
    };
    if files.len() > MAX_ARRAY {
        return fail(format!(
            "client manifest.files must be an array of at most {MAX_ARRAY} items."
        ));
    }

    let mods = match manifest.get("mods") {
        None => &[][..],
        Some(v) => {
            let Some(arr) = v.as_array() else {
                return fail("client manifest.mods must be an array.");
            };
            if arr.len() > MAX_ARRAY {
                return fail(format!(
                    "client manifest.mods must be an array of at most {MAX_ARRAY} items."
                ));
            }
            arr.as_slice()
        }
    };

    let mut mod_ids = HashSet::new();
    for (idx, m) in mods.iter().enumerate() {
        let ctx = format!("manifest.mods[{idx}]");
        let obj = record(m, &ctx)?;
        check_keys(
            obj,
            &[
                "id",
                "name",
                "side",
                "filename",
                "size",
                "description",
                "iconUrl",
                "categories",
                "sourceUrl",
                "optional",
            ],
            &ctx,
        )?;
        let id = string_value(
            obj.get("id").unwrap_or(&Value::Null),
            &format!("{ctx}.id"),
            MAX_ID,
        )?;
        optional_url(obj, "iconUrl", &ctx)?;
        optional_url(obj, "sourceUrl", &ctx)?;
        if let Some(v) = obj.get("filename")
            && !v.is_null()
        {
            plain_file_name(v, &format!("{ctx}.filename"), 255)?;
        }
        if let Some(v) = obj.get("description")
            && !v.is_null()
        {
            text_value(v, &format!("{ctx}.description"), MAX_STRING)?;
        }
        let side = match obj.get("side") {
            Some(v) => {
                let s = string_value(v, &format!("{ctx}.side"), 32)?;
                if !matches!(s, "client" | "server" | "both") {
                    return fail(format!("{ctx}.side has unsupported value '{s}'."));
                }
                Some(s)
            }
            None => None,
        };
        if let Some(opt_val) = obj.get("optional") {
            let Some(is_optional) = opt_val.as_bool() else {
                return fail(format!("{ctx}.optional must be a boolean."));
            };
            if is_optional && side != Some("client") {
                return fail(format!(
                    "{ctx}.optional may only be true when side is 'client'."
                ));
            }
        }
        mod_ids.insert(id.to_string());
    }

    let mut seen_paths = HashSet::new();
    let mut preserve_paths = HashSet::new();
    let mut non_preserve_paths = HashSet::new();
    let mut total_bytes: u64 = 0;

    for (idx, item) in files.iter().enumerate() {
        let ctx = format!("manifest.files[{idx}]");
        let obj = record(item, &ctx)?;
        check_keys(
            obj,
            &[
                "path", "hashes", "size", "download", "policy", "side", "required", "modId",
                "source",
            ],
            &ctx,
        )?;
        let raw_path = string_value(
            obj.get("path").unwrap_or(&Value::Null),
            &format!("{ctx}.path"),
            MAX_STRING,
        )?;
        let canon = canonicalize_relative_path(raw_path)?;
        let policy = string_value(
            obj.get("policy").unwrap_or(&Value::Null),
            &format!("{ctx}.policy"),
            32,
        )?;
        if !matches!(policy, "MANAGED" | "PRESERVE" | "OPTIONAL" | "GENERATED") {
            return fail(format!("{ctx}.policy has unsupported value '{policy}'."));
        }
        if is_path_protected(&canon) && !is_preserved_seed_file(&canon, policy) {
            return Err(MetadataPolicyError::Integrity(format!(
                "Manifest file '{canon}' targets protected player/launcher namespace."
            )));
        }
        let key = normalize_path_key(&canon)?;
        if !seen_paths.insert(key.clone()) {
            return Err(MetadataPolicyError::Integrity(format!(
                "Duplicate manifest destination path: '{canon}'."
            )));
        }
        if policy == "PRESERVE" {
            preserve_paths.insert(key);
        } else {
            non_preserve_paths.insert(key);
        }

        if let Some(v) = obj.get("download")
            && !v.is_null()
        {
            validate_manifest_download(v, &format!("{ctx}.download"))?;
        }
        if let Some(v) = obj.get("side")
            && !v.is_null()
        {
            let s = string_value(v, &format!("{ctx}.side"), 32)?;
            if !matches!(s, "client" | "server" | "both") {
                return fail(format!("{ctx}.side has unsupported value '{s}'."));
            }
        }
        if let Some(v) = obj.get("required")
            && !v.is_null()
            && !v.is_boolean()
        {
            return fail(format!("{ctx}.required must be a boolean."));
        }
        if let Some(v) = obj.get("modId")
            && !v.is_null()
        {
            string_value(v, &format!("{ctx}.modId"), MAX_ID)?;
        }
        if let Some(v) = obj.get("source")
            && !v.is_null()
        {
            string_value(v, &format!("{ctx}.source"), 256)?;
        }

        let hashes = record(
            obj.get("hashes").unwrap_or(&Value::Null),
            &format!("{ctx}.hashes"),
        )?;
        let sha256 = string_value(
            hashes.get("sha256").unwrap_or(&Value::Null),
            &format!("{ctx}.hashes.sha256"),
            128,
        )?;
        validate_digest_string(sha256, true)?;

        let size = integer_value(
            obj.get("size").unwrap_or(&Value::Null),
            &format!("{ctx}.size"),
            0,
            MAX_FILE_SIZE,
        )?;
        total_bytes = total_bytes
            .checked_add(size)
            .ok_or_else(|| MetadataPolicyError::Schema("Total file bytes overflow.".to_string()))?;
    }

    if total_bytes > MAX_TOTAL_FILE_BYTES {
        return fail(format!(
            "client manifest.files total size exceeds {MAX_TOTAL_FILE_BYTES} bytes."
        ));
    }

    if let Some(patches_val) = manifest.get("configPatches") {
        let Some(patches) = patches_val.as_array() else {
            return fail("client manifest.configPatches must be an array.");
        };
        let mut ids = HashSet::new();
        for (idx, patch) in patches.iter().enumerate() {
            let ctx = format!("manifest.configPatches[{idx}]");
            let obj = record(patch, &ctx)?;
            check_keys(
                obj,
                &[
                    "id",
                    "revision",
                    "path",
                    "file",
                    "adapter",
                    "mode",
                    "missingFile",
                    "modId",
                    "operations",
                ],
                &ctx,
            )?;
            let id = string_value(
                obj.get("id").unwrap_or(&Value::Null),
                &format!("{ctx}.id"),
                MAX_ID,
            )?;
            if !ids.insert(id.to_string()) {
                return fail(format!(
                    "client manifest.configPatches contains duplicate id '{id}'."
                ));
            }
            if let Some(mod_id_val) = obj.get("modId") {
                let mod_id = string_value(mod_id_val, &format!("{ctx}.modId"), MAX_ID)?;
                if !mod_ids.contains(mod_id) {
                    return fail(format!(
                        "client manifest.configPatches[{idx}].modId '{mod_id}' does not match any entry in manifest.mods."
                    ));
                }
            }
            let raw_path = obj
                .get("path")
                .or_else(|| obj.get("file"))
                .unwrap_or(&Value::Null);
            let patch_path = canonicalize_relative_path(string_value(
                raw_path,
                &format!("{ctx}.path"),
                MAX_STRING,
            )?)?;
            if is_path_protected(&patch_path) && !is_options_keybind_patch(patch) {
                return Err(MetadataPolicyError::Integrity(format!(
                    "Config patch '{id}' targets protected path '{patch_path}'."
                )));
            }
            let key = normalize_path_key(&patch_path)?;
            if non_preserve_paths.contains(&key) {
                return Err(MetadataPolicyError::Integrity(format!(
                    "Config patch '{id}' collides with non-PRESERVE manifest file '{patch_path}'."
                )));
            }
            let _ = preserve_paths.contains(&key);
            if let Some(ops) = obj.get("operations").and_then(|v| v.as_array()) {
                for (op_idx, op) in ops.iter().enumerate() {
                    validate_json_value(op, &format!("{ctx}.operations[{op_idx}]"), 0)?;
                }
            }
        }
    }

    Ok(())
}

pub fn validate_installation_state(
    value: &Value,
    _game_dir: &Path,
) -> Result<InstallationState, MetadataPolicyError> {
    let state = record(value, "installation state")?;
    check_keys(
        state,
        &[
            "pack",
            "version",
            "installedAt",
            "syncGeneration",
            "releaseVersion",
            "managedResourcePacks",
            "appliedConfigPatches",
            "files",
        ],
        "installation state",
    )?;
    let pack = string_value(
        state.get("pack").unwrap_or(&Value::Null),
        "installation state.pack",
        256,
    )?
    .to_string();
    let ver = version_str(
        state.get("version").unwrap_or(&Value::Null),
        "installation state.version",
    )?
    .to_string();
    let installed_at = match state.get("installedAt") {
        Some(v) => text_value(v, "installation state.installedAt", 128)?.to_string(),
        None => String::new(),
    };

    let files_obj = record(
        state.get("files").unwrap_or(&Value::Null),
        "installation state.files",
    )?;
    let mut files = BTreeMap::new();
    for (raw_path, entry_val) in files_obj {
        let canon = canonicalize_relative_path(raw_path)?;
        if is_path_protected(&canon) {
            return Err(MetadataPolicyError::Integrity(format!(
                "Installation state cannot own protected path '{canon}'."
            )));
        }
        let entry = record(entry_val, &format!("installation state.files['{canon}']"))?;
        let sha256 = validate_digest_string(
            string_value(entry.get("sha256").unwrap_or(&Value::Null), "sha256", 128)?,
            true,
        )?;
        let size = integer_value(
            entry.get("size").unwrap_or(&Value::Null),
            "size",
            0,
            MAX_FILE_SIZE,
        )?;
        let policy =
            string_value(entry.get("policy").unwrap_or(&Value::Null), "policy", 32)?.to_string();
        let mtime_ms = entry.get("mtimeMs").and_then(|v| v.as_f64());
        let verified_at = entry
            .get("verifiedAt")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        files.insert(
            canon,
            InstalledFileEntry {
                sha256,
                size,
                policy,
                mtime_ms,
                verified_at,
            },
        );
    }

    let applied_config_patches: Option<BTreeMap<String, AppliedConfigPatchState>> =
        match state.get("appliedConfigPatches") {
            Some(v) => Some(serde_json::from_value(v.clone()).map_err(|e| {
                MetadataPolicyError::Schema(format!(
                    "Invalid installation state.appliedConfigPatches: {e}"
                ))
            })?),
            None => None,
        };

    Ok(InstallationState {
        pack,
        version: ver,
        installed_at,
        sync_generation: state
            .get("syncGeneration")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        release_version: state
            .get("releaseVersion")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        managed_resource_packs: state.get("managedResourcePacks").and_then(|v| {
            v.as_array().map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
        }),
        applied_config_patches,
        files,
        extra: BTreeMap::new(),
    })
}

pub fn is_transient_metadata_fetch_failure(err: &MetadataPolicyError) -> bool {
    matches!(err, MetadataPolicyError::Integrity(_))
}
