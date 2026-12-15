use std::collections::HashMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::internal::{Result, RuntimeError};
use crate::types::{LoaderSpec, MinecraftRuntimeDefinition};

pub const EMBEDDED_VERSION_META_26_2_JSON: &str =
    include_str!("../../../../../src/version-meta-26.2.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactDownload {
    pub sha1: String,
    pub size: u64,
    pub url: String,
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryDownloads {
    #[serde(default)]
    pub artifact: Option<ArtifactDownload>,
    #[serde(default)]
    pub classifiers: Option<HashMap<String, ArtifactDownload>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryRuleOs {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryRule {
    pub action: String,
    #[serde(default)]
    pub os: Option<LibraryRuleOs>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MavenCoordinate {
    pub name: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub rules: Option<Vec<LibraryRule>>,
    #[serde(default)]
    pub downloads: Option<LibraryDownloads>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MainJarDownloads {
    pub artifact: ArtifactDownload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MainJarSpec {
    pub downloads: MainJarDownloads,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetIndexMeta {
    pub id: String,
    pub sha1: String,
    pub size: u64,
    #[serde(default)]
    pub total_size: Option<u64>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionMeta262 {
    pub version: String,
    pub main_jar: MainJarSpec,
    pub asset_index: AssetIndexMeta,
    #[serde(default)]
    pub libraries: Vec<MavenCoordinate>,
}

pub fn load_version_meta_26_2() -> Result<&'static VersionMeta262> {
    static META: OnceLock<std::result::Result<VersionMeta262, String>> = OnceLock::new();
    let res = META.get_or_init(|| {
        serde_json::from_str::<VersionMeta262>(EMBEDDED_VERSION_META_26_2_JSON)
            .map_err(|e| format!("Failed to parse embedded version-meta-26.2.json: {e}"))
    });
    match res {
        Ok(m) => Ok(m),
        Err(e) => Err(RuntimeError::Other(e.clone())),
    }
}

pub fn validate_runtime_definition(
    runtime: &MinecraftRuntimeDefinition,
    context: &str,
) -> Result<MinecraftRuntimeDefinition> {
    let mc = runtime.minecraft.trim();
    if mc.is_empty() {
        return Err(RuntimeError::InvalidInput(format!(
            "Invalid {context}: missing or empty 'minecraft' version."
        )));
    }
    let loader_type = runtime.loader.loader_type.trim();
    if loader_type != "fabric" {
        if !loader_type.is_empty() {
            return Err(RuntimeError::InvalidInput(format!(
                "Invalid {context}: unsupported loader type '{loader_type}'. Only 'fabric' is supported."
            )));
        }
        return Err(RuntimeError::InvalidInput(format!(
            "Invalid {context}: missing or invalid loader 'type' (expected 'fabric')."
        )));
    }
    let loader_ver = runtime.loader.version.trim();
    if loader_ver.is_empty() {
        return Err(RuntimeError::InvalidInput(format!(
            "Invalid {context}: missing or empty loader 'version'."
        )));
    }
    Ok(MinecraftRuntimeDefinition {
        minecraft: mc.to_string(),
        loader: LoaderSpec {
            loader_type: "fabric".to_string(),
            version: loader_ver.to_string(),
        },
    })
}

pub fn validate_runtime_definition_json(
    value: &Value,
    context: &str,
) -> Result<MinecraftRuntimeDefinition> {
    let obj = value.as_object().ok_or_else(|| {
        RuntimeError::InvalidInput(format!("Invalid {context}: missing or not an object."))
    })?;
    let mc = obj
        .get("minecraft")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            RuntimeError::InvalidInput(format!(
                "Invalid {context}: missing or empty 'minecraft' version."
            ))
        })?;
    let loader = obj
        .get("loader")
        .and_then(|v| v.as_object())
        .ok_or_else(|| {
            RuntimeError::InvalidInput(format!(
                "Invalid {context}: missing or invalid 'loader' object."
            ))
        })?;
    let loader_type = loader
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            RuntimeError::InvalidInput(format!(
                "Invalid {context}: missing or invalid loader 'type' (expected 'fabric')."
            ))
        })?;
    if loader_type != "fabric" {
        return Err(RuntimeError::InvalidInput(format!(
            "Invalid {context}: unsupported loader type '{loader_type}'. Only 'fabric' is supported."
        )));
    }
    let loader_ver = loader
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            RuntimeError::InvalidInput(format!(
                "Invalid {context}: missing or empty loader 'version'."
            ))
        })?;

    Ok(MinecraftRuntimeDefinition {
        minecraft: mc.to_string(),
        loader: LoaderSpec {
            loader_type: "fabric".to_string(),
            version: loader_ver.to_string(),
        },
    })
}

pub fn resolve_runtime_definition(
    release: &Value,
    manifest: &Value,
) -> Result<MinecraftRuntimeDefinition> {
    let release_runtime = validate_runtime_definition_json(release, "release descriptor")?;
    let manifest_runtime = validate_runtime_definition_json(manifest, "client manifest")?;

    if release_runtime.minecraft != manifest_runtime.minecraft {
        return Err(RuntimeError::InvalidInput(format!(
            "Invalid Lampas release: release descriptor requires Minecraft {}, client manifest requires Minecraft {}.",
            release_runtime.minecraft, manifest_runtime.minecraft
        )));
    }
    if release_runtime.loader.loader_type != manifest_runtime.loader.loader_type {
        return Err(RuntimeError::InvalidInput(format!(
            "Invalid Lampas release: release descriptor requires loader type '{}', client manifest requires loader type '{}'.",
            release_runtime.loader.loader_type, manifest_runtime.loader.loader_type
        )));
    }
    if release_runtime.loader.version != manifest_runtime.loader.version {
        return Err(RuntimeError::InvalidInput(format!(
            "Invalid Lampas release: release descriptor requires Fabric {}, client manifest requires Fabric {}.",
            release_runtime.loader.version, manifest_runtime.loader.version
        )));
    }

    Ok(release_runtime)
}
