use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

use lampas_launcher_core::config_patch::keybind_lines::{KeybindUpdate, plan_keybind_rewrite};
use lampas_launcher_core::config_patch::{
    AdapterRegistry, AppliedConfigPatchState, ConfigOperation, ConfigPatch, ReconcileOptions,
    reconcile_config_patches,
};
use serde::Deserialize;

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

fn load_suite() -> VectorSuite {
    let raw = include_str!("fixtures/config_patch_vectors.json");
    serde_json::from_str(raw).expect("valid config_patch_vectors.json")
}

#[test]
fn parity_adapters_match_typescript_byte_for_byte() {
    let suite = load_suite();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();

    let mut mismatches = Vec::new();
    for vec in &suite.adapter_vectors {
        *counts.entry(vec.adapter.clone()).or_default() += 1;
        let result = (|| -> anyhow::Result<_> {
            let adapter = AdapterRegistry::get(&vec.adapter)?;
            adapter.validate(&vec.source)?;
            let res = adapter.apply(&vec.source, &vec.operations)?;
            adapter.validate(&res.output)?;
            Ok(res)
        })();

        if vec.expect_error {
            if result.is_ok() {
                mismatches.push(format!(
                    "[{}] expected error, got Ok({:?})",
                    vec.id,
                    result.ok()
                ));
            }
        } else {
            match result {
                Err(e) => mismatches.push(format!("[{}] unexpected error: {e}", vec.id)),
                Ok(res) => {
                    if Some(res.changed) != vec.expected_changed {
                        mismatches.push(format!(
                            "[{}] changed mismatch: rust={:?} ts={:?}",
                            vec.id, res.changed, vec.expected_changed
                        ));
                    }
                    if Some(&res.output) != vec.expected_output.as_ref() {
                        mismatches.push(format!(
                            "[{}] output mismatch:\n  rust={:?}\n    ts={:?}",
                            vec.id, res.output, vec.expected_output
                        ));
                    }
                }
            }
        }
    }

    assert_eq!(suite.adapter_vectors.len(), 41);
    eprintln!("Adapter parity counts: {counts:?}");
    assert!(
        mismatches.is_empty(),
        "Mismatches:\n{}",
        mismatches.join("\n")
    );
}

#[test]
fn parity_keybind_lines_match_typescript_byte_for_byte() {
    let suite = load_suite();
    for vec in &suite.keybind_vectors {
        let plan = plan_keybind_rewrite(&vec.source, &vec.updates);
        assert_eq!(
            plan.changed, vec.expected_changed,
            "[{}] changed mismatch",
            vec.id
        );
        assert_eq!(
            plan.output, vec.expected_output,
            "[{}] output mismatch",
            vec.id
        );
        assert_eq!(
            plan.malformed_key, vec.expected_malformed_key,
            "[{}] malformed_key mismatch",
            vec.id
        );
        assert_eq!(
            plan.missing_version_for_append, vec.expected_missing_version_for_append,
            "[{}] missing_version_for_append mismatch",
            vec.id
        );
    }
    assert_eq!(suite.keybind_vectors.len(), 7);
}

#[test]
fn parity_reconciler_matches_typescript() {
    let suite = load_suite();
    let base_tmp: PathBuf =
        std::env::temp_dir().join(format!("lampas-rust-reconciler-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base_tmp);
    fs::create_dir_all(&base_tmp).unwrap();

    for vec in &suite.reconciler_vectors {
        let game_dir = base_tmp.join(&vec.id);
        fs::create_dir_all(&game_dir).unwrap();
        for (rel, content) in &vec.initial_files {
            let full = game_dir.join(rel);
            if let Some(p) = full.parent() {
                fs::create_dir_all(p).unwrap();
            }
            fs::write(&full, content).unwrap();
        }
        let disabled: HashSet<String> = vec.disabled_mod_ids.iter().cloned().collect();
        let res = reconcile_config_patches(ReconcileOptions {
            game_dir: &game_dir,
            patches: &vec.patches,
            prev_applied: &vec.prev_applied,
            disabled_mod_ids: &disabled,
        });

        if vec.expect_error {
            assert!(
                res.is_err(),
                "[{}] expected error, got Ok({:?})",
                vec.id,
                res.ok()
            );
        } else {
            let res = res.unwrap_or_else(|e| panic!("[{}] unexpected error: {e}", vec.id));
            assert_eq!(
                Some(res.applied_count),
                vec.expected_applied_count,
                "[{}] applied_count",
                vec.id
            );
            assert_eq!(
                Some(res.unchanged_count),
                vec.expected_unchanged_count,
                "[{}] unchanged_count",
                vec.id
            );
            assert_eq!(
                Some(res.deferred_count),
                vec.expected_deferred_count,
                "[{}] deferred_count",
                vec.id
            );
            if let Some(expected_files) = &vec.expected_files {
                for (rel, expected_content) in expected_files {
                    let full = game_dir.join(rel);
                    let actual = if full.exists() {
                        Some(fs::read_to_string(&full).unwrap())
                    } else {
                        None
                    };
                    assert_eq!(&actual, expected_content, "[{}] file {rel}", vec.id);
                }
            }
            if let Some(expected_ids) = &vec.expected_applied_ids {
                let mut actual_ids: Vec<String> = res.applied_state.keys().cloned().collect();
                actual_ids.sort();
                assert_eq!(&actual_ids, expected_ids, "[{}] applied_ids", vec.id);
            }
        }
    }

    let _ = fs::remove_dir_all(&base_tmp);
    assert_eq!(suite.reconciler_vectors.len(), 5);
}
