use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

use anyhow::{Result, bail};
use lampas_launcher_core::config_patch::keybind_lines::{KeybindUpdate, plan_keybind_rewrite};
use lampas_launcher_core::config_patch::{
    AdapterRegistry, AppliedConfigPatchState, ConfigOperation, ConfigPatch, ReconcileOptions,
    reconcile_config_patches,
};
use serde::Deserialize;

const EMBEDDED_VECTORS: &str = include_str!(
    "../../lampas-launcher-core/tests/fixtures/config_patch_vectors.json"
);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VectorSuite {
    adapter_vectors: Vec<AdapterVector>,
    keybind_vectors: Vec<KeybindVector>,
    reconciler_vectors: Vec<ReconcilerVector>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdapterVector {
    id: String,
    adapter: String,
    source: String,
    operations: Vec<ConfigOperation>,
    expect_error: bool,
    expected_changed: Option<bool>,
    expected_output: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeybindVector {
    id: String,
    source: String,
    updates: Vec<KeybindUpdate>,
    expected_changed: bool,
    expected_output: String,
    expected_malformed_key: Option<String>,
    expected_missing_version_for_append: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReconcilerVector {
    id: String,
    initial_files: HashMap<String, String>,
    patches: Vec<ConfigPatch>,
    disabled_mod_ids: Vec<String>,
    prev_applied: BTreeMap<String, AppliedConfigPatchState>,
    expect_error: bool,
    expected_applied_count: Option<usize>,
    expected_unchanged_count: Option<usize>,
    expected_deferred_count: Option<usize>,
    expected_files: Option<HashMap<String, Option<String>>>,
    expected_applied_ids: Option<Vec<String>>,
}

pub fn run(args: Vec<String>) -> Result<()> {
    match args.first().map(|s| s.as_str()) {
        Some("verify-vectors") => verify_vectors(),
        other => bail!("unknown config-patch subcommand '{other:?}'; expected 'verify-vectors'"),
    }
}

fn verify_vectors() -> Result<()> {
    let suite: VectorSuite = serde_json::from_str(EMBEDDED_VECTORS)?;
    let mut per_format: BTreeMap<String, usize> = BTreeMap::new();

    for vec in &suite.adapter_vectors {
        *per_format.entry(vec.adapter.clone()).or_default() += 1;
        let res = (|| -> Result<_> {
            let adapter = AdapterRegistry::get(&vec.adapter)?;
            adapter.validate(&vec.source)?;
            let r = adapter.apply(&vec.source, &vec.operations)?;
            adapter.validate(&r.output)?;
            Ok(r)
        })();
        if vec.expect_error {
            anyhow::ensure!(res.is_err(), "[{}] expected error", vec.id);
        } else {
            let r = res?;
            anyhow::ensure!(
                Some(r.changed) == vec.expected_changed,
                "[{}] changed mismatch",
                vec.id
            );
            anyhow::ensure!(
                Some(r.output) == vec.expected_output.clone(),
                "[{}] output mismatch",
                vec.id
            );
        }
    }

    for vec in &suite.keybind_vectors {
        let plan = plan_keybind_rewrite(&vec.source, &vec.updates);
        anyhow::ensure!(plan.changed == vec.expected_changed, "[{}] changed", vec.id);
        anyhow::ensure!(plan.output == vec.expected_output, "[{}] output", vec.id);
        anyhow::ensure!(
            plan.malformed_key == vec.expected_malformed_key,
            "[{}] malformed_key",
            vec.id
        );
        anyhow::ensure!(
            plan.missing_version_for_append == vec.expected_missing_version_for_append,
            "[{}] missing_version_for_append",
            vec.id
        );
    }

    let base_tmp: PathBuf =
        std::env::temp_dir().join(format!("lampas-cli-reconciler-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base_tmp);
    fs::create_dir_all(&base_tmp)?;

    for vec in &suite.reconciler_vectors {
        let game_dir = base_tmp.join(&vec.id);
        fs::create_dir_all(&game_dir)?;
        for (rel, content) in &vec.initial_files {
            let full = game_dir.join(rel);
            if let Some(p) = full.parent() {
                fs::create_dir_all(p)?;
            }
            fs::write(&full, content)?;
        }
        let disabled: HashSet<String> = vec.disabled_mod_ids.iter().cloned().collect();
        let res = reconcile_config_patches(ReconcileOptions {
            game_dir: &game_dir,
            patches: &vec.patches,
            prev_applied: &vec.prev_applied,
            disabled_mod_ids: &disabled,
        });
        if vec.expect_error {
            anyhow::ensure!(res.is_err(), "[{}] expected error", vec.id);
        } else {
            let r = res?;
            anyhow::ensure!(
                Some(r.applied_count) == vec.expected_applied_count,
                "[{}] applied_count",
                vec.id
            );
            anyhow::ensure!(
                Some(r.unchanged_count) == vec.expected_unchanged_count,
                "[{}] unchanged_count",
                vec.id
            );
            anyhow::ensure!(
                Some(r.deferred_count) == vec.expected_deferred_count,
                "[{}] deferred_count",
                vec.id
            );
            if let Some(expected_files) = &vec.expected_files {
                for (rel, expected_content) in expected_files {
                    let full = game_dir.join(rel);
                    let actual = if full.exists() {
                        Some(fs::read_to_string(&full)?)
                    } else {
                        None
                    };
                    anyhow::ensure!(&actual == expected_content, "[{}] file {rel}", vec.id);
                }
            }
            if let Some(expected_ids) = &vec.expected_applied_ids {
                let mut actual_ids: Vec<String> = r.applied_state.keys().cloned().collect();
                actual_ids.sort();
                anyhow::ensure!(&actual_ids == expected_ids, "[{}] applied_ids", vec.id);
            }
        }
    }

    let _ = fs::remove_dir_all(&base_tmp);
    println!(
        "PASS: {} adapter vectors ({:?}), {} keybind vectors, {} reconciler vectors",
        suite.adapter_vectors.len(),
        per_format,
        suite.keybind_vectors.len(),
        suite.reconciler_vectors.len()
    );
    Ok(())
}
