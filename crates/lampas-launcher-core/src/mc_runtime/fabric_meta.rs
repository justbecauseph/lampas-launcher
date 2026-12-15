use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::internal::{
    CHECKSUM_LIMIT_BYTES, HashAlgorithm, JSON_LIMIT_BYTES, Result, RuntimeError, build_http_client,
    check_physical_ancestry, fetch_bounded_bytes, is_reparse_or_symlink, run_bounded_pool,
    validate_digest_string, write_atomic_file,
};
use super::version_meta::validate_runtime_definition;
use crate::types::MinecraftRuntimeDefinition;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMavenCoordinate {
    pub group: String,
    pub artifact: String,
    pub version: String,
    pub classifier: Option<String>,
}

fn is_valid_group_chars(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        && !s.contains("..")
        && !s.starts_with('.')
        && !s.ends_with('.')
}

fn is_valid_artifact_or_classifier(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        && !s.contains("..")
}

fn is_valid_version_chars(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'~' | b'-'))
        && !s.contains("..")
}

pub fn parse_maven_coordinate(name: &str) -> Result<ParsedMavenCoordinate> {
    if name.trim().is_empty() {
        return Err(RuntimeError::InvalidInput(
            "Invalid Maven coordinate: coordinate must be a non-empty string.".to_string(),
        ));
    }
    let parts: Vec<&str> = name.split(':').collect();
    if parts.len() < 3 || parts.len() > 4 {
        return Err(RuntimeError::InvalidInput(format!(
            "Invalid Maven coordinate '{name}': expected 3 or 4 colon-separated parts (group:artifact:version[:classifier]), got {}.",
            parts.len()
        )));
    }
    let group = parts[0].trim();
    let artifact = parts[1].trim();
    let version = parts[2].trim();
    let classifier = if parts.len() == 4 {
        Some(parts[3].trim())
    } else {
        None
    };

    if !is_valid_group_chars(group) {
        return Err(RuntimeError::InvalidInput(format!(
            "Invalid Maven coordinate '{name}': malformed or unsafe group '{group}'."
        )));
    }
    if !is_valid_artifact_or_classifier(artifact) {
        return Err(RuntimeError::InvalidInput(format!(
            "Invalid Maven coordinate '{name}': malformed or unsafe artifact '{artifact}'."
        )));
    }
    if !is_valid_version_chars(version) {
        return Err(RuntimeError::InvalidInput(format!(
            "Invalid Maven coordinate '{name}': malformed or unsafe version '{version}'."
        )));
    }
    if let Some(c) = classifier
        && !is_valid_artifact_or_classifier(c)
    {
        return Err(RuntimeError::InvalidInput(format!(
            "Invalid Maven coordinate '{name}': malformed or unsafe classifier '{c}'."
        )));
    }

    Ok(ParsedMavenCoordinate {
        group: group.to_string(),
        artifact: artifact.to_string(),
        version: version.to_string(),
        classifier: classifier.map(str::to_string),
    })
}

pub fn maven_to_path(coord: &ParsedMavenCoordinate) -> Result<String> {
    let group_path = coord.group.replace('.', "/");
    let suffix = coord
        .classifier
        .as_deref()
        .map(|c| format!("-{c}"))
        .unwrap_or_default();
    let rel_path = format!(
        "{group_path}/{}/{}/{}-{}{}.jar",
        coord.artifact, coord.version, coord.artifact, coord.version, suffix
    );
    if rel_path.contains("..")
        || rel_path.starts_with('/')
        || rel_path.starts_with('\\')
        || rel_path.contains('\0')
    {
        return Err(RuntimeError::PathContainment(format!(
            "Unsafe Maven path derived from coordinate: '{rel_path}'"
        )));
    }
    Ok(rel_path)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FabricLibraryDefinition {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FabricMavenRef {
    pub version: String,
    pub maven: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FabricRuntimeMetadata {
    pub loader: FabricMavenRef,
    pub intermediary: FabricMavenRef,
    pub libraries: Vec<FabricLibraryDefinition>,
    pub main_class: String,
}

#[derive(Debug, Clone)]
pub struct FabricMetaResolverOptions {
    pub meta_base_url: String,
    pub timeout_ms: u64,
    pub resolve_sidecars: bool,
}

impl Default for FabricMetaResolverOptions {
    fn default() -> Self {
        Self {
            meta_base_url: "https://meta.fabricmc.net".to_string(),
            timeout_ms: 5000,
            resolve_sidecars: true,
        }
    }
}

pub fn validate_fabric_runtime_metadata(
    data: &Value,
    runtime: &MinecraftRuntimeDefinition,
) -> Result<FabricRuntimeMetadata> {
    let obj = data.as_object().ok_or_else(|| {
        RuntimeError::PermanentFabricMeta(
            "[FabricMeta] Malformed metadata: expected an object.".to_string(),
        )
    })?;

    let loader_obj = obj
        .get("loader")
        .and_then(|v| v.as_object())
        .ok_or_else(|| {
            RuntimeError::PermanentFabricMeta(
                "[FabricMeta] Metadata is missing 'loader' object.".to_string(),
            )
        })?;
    let loader_ver = loader_obj
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if loader_ver != runtime.loader.version {
        return Err(RuntimeError::PermanentFabricMeta(format!(
            "[FabricMeta] Loader version mismatch: expected '{}', got '{loader_ver}'.",
            runtime.loader.version
        )));
    }
    let loader_maven = loader_obj
        .get("maven")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            RuntimeError::PermanentFabricMeta("[FabricMeta] Loader maven is missing.".to_string())
        })?;
    parse_maven_coordinate(loader_maven)?;

    let inter_obj = obj
        .get("intermediary")
        .and_then(|v| v.as_object())
        .ok_or_else(|| {
            RuntimeError::PermanentFabricMeta(
                "[FabricMeta] Metadata is missing 'intermediary' object.".to_string(),
            )
        })?;
    let inter_ver = inter_obj
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            RuntimeError::PermanentFabricMeta(
                "[FabricMeta] Intermediary mapping version is missing or empty.".to_string(),
            )
        })?;
    let inter_maven = inter_obj
        .get("maven")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            RuntimeError::PermanentFabricMeta(
                "[FabricMeta] Intermediary maven is missing.".to_string(),
            )
        })?;
    parse_maven_coordinate(inter_maven)?;

    let main_class = obj
        .get("mainClass")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            RuntimeError::PermanentFabricMeta(
                "[FabricMeta] Metadata is missing a valid 'mainClass' string.".to_string(),
            )
        })?;

    let raw_libs = obj
        .get("libraries")
        .and_then(|v| v.as_array())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| {
            RuntimeError::PermanentFabricMeta(
                "[FabricMeta] Metadata has missing or empty libraries array.".to_string(),
            )
        })?;

    let mut validated_libraries = Vec::with_capacity(raw_libs.len());
    let mut missing_checksum_lib: Option<String> = None;

    for (i, lib_val) in raw_libs.iter().enumerate() {
        let lib = lib_val.as_object().ok_or_else(|| {
            RuntimeError::PermanentFabricMeta(format!(
                "[FabricMeta] Library at index {i} is not a valid object."
            ))
        })?;
        let name = lib
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                RuntimeError::PermanentFabricMeta(format!(
                    "[FabricMeta] Library at index {i} has missing or empty name."
                ))
            })?;
        parse_maven_coordinate(name)?;

        let url = match lib.get("url") {
            Some(v) if !v.is_null() => {
                let u = v
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        RuntimeError::PermanentFabricMeta(format!(
                            "[FabricMeta] Library '{name}' has invalid url."
                        ))
                    })?;
                let parsed = url::Url::parse(u).map_err(|e| {
                    RuntimeError::PermanentFabricMeta(format!(
                        "[FabricMeta] Library '{name}' has malformed url '{u}': {e}"
                    ))
                })?;
                if parsed.scheme() != "http" && parsed.scheme() != "https" {
                    return Err(RuntimeError::PermanentFabricMeta(format!(
                        "[FabricMeta] Library '{name}' url must be HTTP or HTTPS."
                    )));
                }
                Some(u.to_string())
            }
            _ => None,
        };

        let sha256 = match lib.get("sha256") {
            Some(v) if !v.is_null() => {
                let s = v.as_str().unwrap_or("");
                Some(validate_digest_string(s, HashAlgorithm::Sha256)?)
            }
            _ => None,
        };
        let sha1 = match lib.get("sha1") {
            Some(v) if !v.is_null() => {
                let s = v.as_str().unwrap_or("");
                Some(validate_digest_string(s, HashAlgorithm::Sha1)?)
            }
            _ => None,
        };

        if sha256.is_none() && sha1.is_none() && missing_checksum_lib.is_none() {
            missing_checksum_lib = Some(name.to_string());
        }

        validated_libraries.push(FabricLibraryDefinition {
            name: name.to_string(),
            url,
            sha256,
            sha1,
        });
    }

    if let Some(lib_name) = missing_checksum_lib {
        return Err(RuntimeError::FabricChecksumMissing(format!(
            "[FabricMeta] Library '{lib_name}' is missing an expected SHA-1 or SHA-256 checksum."
        )));
    }

    Ok(FabricRuntimeMetadata {
        loader: FabricMavenRef {
            version: loader_ver.to_string(),
            maven: loader_maven.to_string(),
        },
        intermediary: FabricMavenRef {
            version: inter_ver.to_string(),
            maven: inter_maven.to_string(),
        },
        libraries: validated_libraries,
        main_class: main_class.to_string(),
    })
}

fn encode_uri_component(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn check_cache_path_ownership(cache_dir: &Path, cache_path: &Path) -> Result<()> {
    if let Some(parent) = cache_dir.parent() {
        check_physical_ancestry(parent, cache_dir, true)?;
    }
    check_physical_ancestry(cache_dir, cache_path, true)?;
    Ok(())
}

pub struct FabricMetaResolver;

impl FabricMetaResolver {
    pub fn get_cache_path(cache_dir: &Path, minecraft: &str, loader_version: &str) -> PathBuf {
        cache_dir
            .join("fabric-meta")
            .join(encode_uri_component(minecraft))
            .join(format!("{}.json", encode_uri_component(loader_version)))
    }

    pub async fn resolve_fabric_runtime(
        runtime_input: &MinecraftRuntimeDefinition,
        cache_dir: Option<&Path>,
        options: Option<FabricMetaResolverOptions>,
    ) -> Result<FabricRuntimeMetadata> {
        let runtime = validate_runtime_definition(runtime_input, "runtime definition")?;
        let opts = options.unwrap_or_default();
        let meta_url = format!(
            "{}/v2/versions/loader/{}/{}",
            opts.meta_base_url.trim_end_matches('/'),
            encode_uri_component(&runtime.minecraft),
            encode_uri_component(&runtime.loader.version)
        );
        let cache_path =
            cache_dir.map(|d| Self::get_cache_path(d, &runtime.minecraft, &runtime.loader.version));

        let client = build_http_client(Duration::from_millis(opts.timeout_ms))?;
        let mut network_error: Option<RuntimeError> = None;
        let mut raw_data: Option<Value> = None;

        match fetch_bounded_bytes(&client, &meta_url, JSON_LIMIT_BYTES).await {
            Ok((status, reason, bytes)) => {
                if (400..500).contains(&status) && status != 429 {
                    return Err(RuntimeError::PermanentFabricMeta(format!(
                        "[FabricMeta] Fabric Loader {} is not available for Minecraft {} (Fabric Meta returned HTTP {status} {reason}).",
                        runtime.loader.version, runtime.minecraft
                    )));
                }
                if !(200..300).contains(&status) {
                    network_error = Some(RuntimeError::TransientFabricMeta(format!(
                        "[FabricMeta] Fabric Meta query failed with HTTP {status} {reason} ({meta_url})."
                    )));
                } else {
                    match serde_json::from_slice::<Value>(&bytes) {
                        Ok(val) => raw_data = Some(val),
                        Err(_) => {
                            return Err(RuntimeError::PermanentFabricMeta(format!(
                                "[FabricMeta] Fabric Meta returned an invalid JSON body for Minecraft {}.",
                                runtime.minecraft
                            )));
                        }
                    }
                }
            }
            Err(e @ RuntimeError::TransferLimit { .. }) => return Err(e),
            Err(e) => {
                network_error = Some(e);
            }
        }

        if let Some(data) = raw_data {
            let mut transformed = Self::transform_raw_response(&data, &runtime)?;

            if opts.resolve_sidecars {
                let sidecar_indices: Vec<usize> = transformed
                    .libraries
                    .iter()
                    .enumerate()
                    .filter(|(_, lib)| lib.sha256.is_none() && lib.sha1.is_none())
                    .map(|(i, _)| i)
                    .collect();

                if !sidecar_indices.is_empty() {
                    let libs_to_resolve: Vec<(usize, FabricLibraryDefinition)> = sidecar_indices
                        .into_iter()
                        .map(|i| (i, transformed.libraries[i].clone()))
                        .collect();
                    let sidecar_client =
                        build_http_client(Duration::from_millis(opts.timeout_ms.min(3000)))?;
                    let results = run_bounded_pool(libs_to_resolve, 6, move |(idx, lib), _| {
                        let c = sidecar_client.clone();
                        async move {
                            let (sha256, sha1) = Self::fetch_sidecar_checksum(&lib, &c).await?;
                            Ok((idx, sha256, sha1))
                        }
                    })
                    .await?;

                    for (idx, sha256, sha1) in results {
                        if sha256.is_some() {
                            transformed.libraries[idx].sha256 = sha256;
                        }
                        if sha1.is_some() {
                            transformed.libraries[idx].sha1 = sha1;
                        }
                    }
                }
            }

            let val = serde_json::to_value(&transformed)
                .map_err(|e| RuntimeError::Other(format!("Serialization error: {e}")))?;
            match validate_fabric_runtime_metadata(&val, &runtime) {
                Ok(metadata) => {
                    if let (Some(c_dir), Some(c_path)) = (cache_dir, cache_path.as_ref()) {
                        check_cache_path_ownership(c_dir, c_path)?;
                        if let Some(parent) = c_path.parent() {
                            if let Err(e) = fs::create_dir_all(parent) {
                                let _ = e;
                            } else {
                                check_cache_path_ownership(c_dir, c_path)?;
                                if let Ok(json_bytes) = serde_json::to_vec_pretty(&metadata) {
                                    let _ = write_atomic_file(c_path, json_bytes).await;
                                }
                            }
                        }
                    }
                    return Ok(metadata);
                }
                Err(e @ RuntimeError::FabricChecksumMissing(_)) => {
                    network_error = Some(e);
                }
                Err(e) => return Err(e),
            }
        }

        // Offline / fallback cache check
        if let (Some(c_dir), Some(c_path)) = (cache_dir, cache_path.as_ref()) {
            check_cache_path_ownership(c_dir, c_path)?;
            if c_path.exists() {
                let meta = fs::symlink_metadata(c_path)?;
                if is_reparse_or_symlink(&meta) || !meta.is_file() {
                    return Err(RuntimeError::PathContainment(format!(
                        "Cache path is not a regular file: {}",
                        c_path.display()
                    )));
                }
                if meta.len() > JSON_LIMIT_BYTES as u64 {
                    return Err(RuntimeError::TransferLimit {
                        label: "Fabric metadata cache".to_string(),
                        limit: JSON_LIMIT_BYTES as u64,
                        actual: meta.len(),
                    });
                }
                let raw_bytes = fs::read(c_path)?;
                let cached_val: Value = serde_json::from_slice(&raw_bytes).map_err(|e| {
                    RuntimeError::Other(format!(
                        "[FabricMeta] Network query failed ({}) and cached metadata at '{}' is corrupted: {e}",
                        network_error.as_ref().map(|x| x.to_string()).unwrap_or_default(),
                        c_path.display()
                    ))
                })?;
                return validate_fabric_runtime_metadata(&cached_val, &runtime).map_err(|e| {
                    RuntimeError::Other(format!(
                        "[FabricMeta] Network query failed ({}) and cached metadata at '{}' is corrupted: {e}",
                        network_error.as_ref().map(|x| x.to_string()).unwrap_or_default(),
                        c_path.display()
                    ))
                });
            }
        }

        if let Some(e @ RuntimeError::FabricChecksumMissing(_)) = network_error {
            return Err(e);
        }

        Err(RuntimeError::Other(format!(
            "[FabricMeta] Failed to resolve Fabric runtime for Minecraft {} + Loader {} and no offline cache exists: {}",
            runtime.minecraft,
            runtime.loader.version,
            network_error
                .map(|e| e.to_string())
                .unwrap_or_else(|| "unknown error".to_string())
        )))
    }

    pub fn transform_raw_response(
        data: &Value,
        runtime: &MinecraftRuntimeDefinition,
    ) -> Result<FabricRuntimeMetadata> {
        let obj = data.as_object().ok_or_else(|| {
            RuntimeError::PermanentFabricMeta(format!(
                "[FabricMeta] Malformed Fabric Meta response for Minecraft {} and Loader {}.",
                runtime.minecraft, runtime.loader.version
            ))
        })?;

        let loader = obj
            .get("loader")
            .and_then(|v| v.as_object())
            .ok_or_else(|| {
                RuntimeError::PermanentFabricMeta(
                    "[FabricMeta] Fabric Meta response has missing or invalid loader metadata."
                        .to_string(),
                )
            })?;
        let loader_ver = loader
            .get("version")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                RuntimeError::PermanentFabricMeta(
                    "[FabricMeta] Fabric Meta response has missing or invalid loader metadata."
                        .to_string(),
                )
            })?;
        let loader_maven = loader
            .get("maven")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                RuntimeError::PermanentFabricMeta(
                    "[FabricMeta] Fabric Meta response has missing or invalid loader metadata."
                        .to_string(),
                )
            })?;
        if loader_ver != runtime.loader.version {
            return Err(RuntimeError::PermanentFabricMeta(format!(
                "[FabricMeta] Fabric Meta returned loader version '{loader_ver}', but '{}' was requested.",
                runtime.loader.version
            )));
        }
        parse_maven_coordinate(loader_maven)?;

        let inter = obj.get("intermediary").and_then(|v| v.as_object()).ok_or_else(|| {
            RuntimeError::PermanentFabricMeta(format!(
                "[FabricMeta] Fabric Meta response is missing valid intermediary mappings for Minecraft {}.",
                runtime.minecraft
            ))
        })?;
        let inter_ver = inter.get("version").and_then(|v| v.as_str()).ok_or_else(|| {
            RuntimeError::PermanentFabricMeta(format!(
                "[FabricMeta] Fabric Meta response is missing valid intermediary mappings for Minecraft {}.",
                runtime.minecraft
            ))
        })?;
        let inter_maven = inter.get("maven").and_then(|v| v.as_str()).ok_or_else(|| {
            RuntimeError::PermanentFabricMeta(format!(
                "[FabricMeta] Fabric Meta response is missing valid intermediary mappings for Minecraft {}.",
                runtime.minecraft
            ))
        })?;
        parse_maven_coordinate(inter_maven)?;

        let launcher_meta = obj
            .get("launcherMeta")
            .and_then(|v| v.as_object())
            .ok_or_else(|| {
                RuntimeError::PermanentFabricMeta(
                    "[FabricMeta] Fabric Meta response is missing launcherMeta.".to_string(),
                )
            })?;
        let main_class = launcher_meta
            .get("mainClass")
            .and_then(|v| v.get("client"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                RuntimeError::PermanentFabricMeta(
                    "[FabricMeta] Fabric Meta response is missing launcherMeta.mainClass.client."
                        .to_string(),
                )
            })?;

        let common_libs = launcher_meta
            .get("libraries")
            .and_then(|v| v.get("common"))
            .and_then(|v| v.as_array())
            .filter(|a| !a.is_empty())
            .ok_or_else(|| {
                RuntimeError::PermanentFabricMeta("[FabricMeta] Fabric Meta response has malformed or empty required library metadata.".to_string())
            })?;

        let mut seen = HashSet::new();
        let mut libraries = Vec::new();

        let mut add_lib = |name: &str,
                           url: Option<&str>,
                           sha256: Option<&str>,
                           sha1: Option<&str>|
         -> Result<()> {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(RuntimeError::PermanentFabricMeta(
                    "[FabricMeta] Invalid library entry in launcherMeta.".to_string(),
                ));
            }
            parse_maven_coordinate(trimmed)?;
            if seen.insert(trimmed.to_string()) {
                libraries.push(FabricLibraryDefinition {
                    name: trimmed.to_string(),
                    url: Some(url.unwrap_or("https://maven.fabricmc.net/").to_string()),
                    sha256: sha256.map(str::to_string),
                    sha1: sha1.map(str::to_string),
                });
            }
            Ok(())
        };

        add_lib(
            loader_maven,
            Some("https://maven.fabricmc.net/"),
            loader.get("sha256").and_then(|v| v.as_str()),
            loader.get("sha1").and_then(|v| v.as_str()),
        )?;
        add_lib(
            inter_maven,
            Some("https://maven.fabricmc.net/"),
            inter.get("sha256").and_then(|v| v.as_str()),
            inter.get("sha1").and_then(|v| v.as_str()),
        )?;

        for lib in common_libs {
            let lib_obj = lib.as_object().ok_or_else(|| {
                RuntimeError::PermanentFabricMeta(
                    "[FabricMeta] Invalid library entry in launcherMeta.".to_string(),
                )
            })?;
            let name = lib_obj.get("name").and_then(|v| v.as_str()).unwrap_or("");
            add_lib(
                name,
                lib_obj.get("url").and_then(|v| v.as_str()),
                lib_obj.get("sha256").and_then(|v| v.as_str()),
                lib_obj.get("sha1").and_then(|v| v.as_str()),
            )?;
        }

        if let Some(client_libs) = launcher_meta
            .get("libraries")
            .and_then(|v| v.get("client"))
            .and_then(|v| v.as_array())
        {
            for lib in client_libs {
                let lib_obj = lib.as_object().ok_or_else(|| {
                    RuntimeError::PermanentFabricMeta(
                        "[FabricMeta] Invalid library entry in launcherMeta.".to_string(),
                    )
                })?;
                let name = lib_obj.get("name").and_then(|v| v.as_str()).unwrap_or("");
                add_lib(
                    name,
                    lib_obj.get("url").and_then(|v| v.as_str()),
                    lib_obj.get("sha256").and_then(|v| v.as_str()),
                    lib_obj.get("sha1").and_then(|v| v.as_str()),
                )?;
            }
        }

        Ok(FabricRuntimeMetadata {
            loader: FabricMavenRef {
                version: loader_ver.to_string(),
                maven: loader_maven.to_string(),
            },
            intermediary: FabricMavenRef {
                version: inter_ver.to_string(),
                maven: inter_maven.to_string(),
            },
            libraries,
            main_class: main_class.to_string(),
        })
    }

    async fn fetch_sidecar_checksum(
        lib: &FabricLibraryDefinition,
        client: &reqwest::Client,
    ) -> Result<(Option<String>, Option<String>)> {
        let coord = parse_maven_coordinate(&lib.name)?;
        let rel_path = maven_to_path(&coord)?;
        let repo_url = lib.url.as_deref().unwrap_or("https://maven.fabricmc.net/");
        let artifact_url = format!("{}/{}", repo_url.trim_end_matches('/'), rel_path);

        // Try .sha256
        match fetch_bounded_bytes(
            client,
            &format!("{artifact_url}.sha256"),
            CHECKSUM_LIMIT_BYTES,
        )
        .await
        {
            Ok((status, _, bytes)) if (200..300).contains(&status) => {
                let text = String::from_utf8_lossy(&bytes);
                let token = text
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Ok((Some(token), None));
                }
                return Err(RuntimeError::PermanentFabricMeta(
                    "Fabric SHA-256 sidecar is malformed.".to_string(),
                ));
            }
            Ok((status, _, _)) if matches!(status, 401 | 403 | 410) => {
                return Err(RuntimeError::PermanentFabricMeta(format!(
                    "Fabric sidecar denied ({status})."
                )));
            }
            Err(e @ RuntimeError::TransferLimit { .. }) => return Err(e),
            _ => {}
        }

        // Try .sha1
        match fetch_bounded_bytes(
            client,
            &format!("{artifact_url}.sha1"),
            CHECKSUM_LIMIT_BYTES,
        )
        .await
        {
            Ok((status, _, bytes)) if (200..300).contains(&status) => {
                let text = String::from_utf8_lossy(&bytes);
                let token = text
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if token.len() == 40 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Ok((None, Some(token)));
                }
                return Err(RuntimeError::PermanentFabricMeta(
                    "Fabric SHA-1 sidecar is malformed.".to_string(),
                ));
            }
            Ok((status, _, _)) if matches!(status, 401 | 403 | 410) => {
                return Err(RuntimeError::PermanentFabricMeta(format!(
                    "Fabric sidecar denied ({status})."
                )));
            }
            Err(e @ RuntimeError::TransferLimit { .. }) => return Err(e),
            _ => {}
        }

        Ok((None, None))
    }
}
