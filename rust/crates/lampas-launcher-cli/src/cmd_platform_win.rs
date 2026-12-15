use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use lampas_launcher_core::platform_win::{
    decrypt_credentials_file, get_current_package_family_name, get_current_package_full_name,
    get_default_game_dir, get_store_package_cache_dir, resolve_store_game_dir, to_external_path,
};
use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MsixProbeReport {
    mode: String,
    package_family_name: Option<String>,
    package_full_name: Option<String>,
    store_package_cache_dir: Option<String>,
    default_game_dir: String,
    resolved_game_dir: String,
    external_installation_json: String,
    installation_json_exists: bool,
    installation_json: Option<serde_json::Value>,
}

pub fn run(args: Vec<String>) -> Result<()> {
    let mut iter = args.into_iter();
    let sub = iter
        .next()
        .ok_or_else(|| anyhow::anyhow!("expected subcommand: verify-dpapi | msix-probe"))?;

    match sub.as_str() {
        "verify-dpapi" => {
            let mut user_data_dir: Option<PathBuf> = None;
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--user-data-dir" => {
                        let val = iter
                            .next()
                            .ok_or_else(|| anyhow::anyhow!("missing value for --user-data-dir"))?;
                        user_data_dir = Some(PathBuf::from(val));
                    }
                    other => bail!("unknown flag '{other}' for verify-dpapi"),
                }
            }
            let dir = user_data_dir
                .ok_or_else(|| anyhow::anyhow!("--user-data-dir <dir> is required"))?;
            let record = decrypt_credentials_file(&dir)?;
            println!("{}", serde_json::to_string_pretty(&record)?);
            Ok(())
        }
        "msix-probe" => {
            let mut mode: Option<String> = None;
            let mut out_path: Option<PathBuf> = None;
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--mode" => {
                        mode = Some(
                            iter.next()
                                .ok_or_else(|| anyhow::anyhow!("missing value for --mode"))?,
                        );
                    }
                    "--out" => {
                        let val = iter
                            .next()
                            .ok_or_else(|| anyhow::anyhow!("missing value for --out"))?;
                        out_path = Some(PathBuf::from(val));
                    }
                    other => bail!("unknown flag '{other}' for msix-probe"),
                }
            }
            let mode = mode.ok_or_else(|| anyhow::anyhow!("--mode <seed|verify> is required"))?;
            let out_path =
                out_path.ok_or_else(|| anyhow::anyhow!("--out <json_path> is required"))?;

            let pfn = get_current_package_family_name();
            let full_name = get_current_package_full_name();
            let cache_dir = get_store_package_cache_dir();
            let default_game_dir = get_default_game_dir();
            let resolved_game_dir = resolve_store_game_dir(&default_game_dir);

            let lampas_dir = resolved_game_dir.join(".lampas");
            let installation_path = lampas_dir.join("installation.json");

            if mode == "seed" {
                std::fs::create_dir_all(&lampas_dir).with_context(|| {
                    format!("failed to create {}", lampas_dir.display())
                })?;
                let seed_payload = serde_json::json!({
                    "version": "1.0.0",
                    "seededBy": "msix-probe",
                    "packageFullName": full_name,
                });
                std::fs::write(
                    &installation_path,
                    serde_json::to_string_pretty(&seed_payload)?,
                )
                .with_context(|| format!("failed to write {}", installation_path.display()))?;
            } else if mode != "verify" {
                bail!("invalid --mode '{mode}', expected 'seed' or 'verify'");
            }

            let exists = installation_path.exists();
            let installation_json = if exists {
                let raw = std::fs::read_to_string(&installation_path)?;
                Some(serde_json::from_str(&raw)?)
            } else {
                None
            };

            let ext_path = to_external_path(&installation_path);
            let report = MsixProbeReport {
                mode,
                package_family_name: pfn,
                package_full_name: full_name,
                store_package_cache_dir: cache_dir.map(|p| p.to_string_lossy().into_owned()),
                default_game_dir: default_game_dir.to_string_lossy().into_owned(),
                resolved_game_dir: resolved_game_dir.to_string_lossy().into_owned(),
                external_installation_json: ext_path.to_string_lossy().into_owned(),
                installation_json_exists: exists,
                installation_json,
            };

            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let json = serde_json::to_string_pretty(&report)?;
            std::fs::write(&out_path, &json)?;
            println!("{json}");
            Ok(())
        }
        other => bail!("unknown platform-win subcommand '{other}'"),
    }
}
