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

fn set_op(path: &[&str], value: serde_json::Value) -> ConfigOperation {
    serde_json::from_value(serde_json::json!({ "op": "set", "path": path, "value": value }))
        .unwrap()
}

fn apply(adapter: &str, source: &str, ops: &[ConfigOperation]) -> anyhow::Result<String> {
    let adapter = AdapterRegistry::get(adapter)?;
    Ok(adapter.apply(source, ops)?.output)
}

#[test]
fn keybind_rewrite_rejects_line_breaks_and_non_strict_values() {
    let source = "version:1344\n";
    let cases = [
        ("key_a\nevil", "key.keyboard.x"),
        ("key_a\r", "key.keyboard.x"),
        ("key_a", "key.keyboard.x\nkey_b:key.keyboard.y"),
        ("key_a", "key.keyboard.x\r"),
        ("not_key", "key.keyboard.x"),
        ("key_a", "key.gamepad.x"),
    ];
    for (key, value) in cases {
        let plan = plan_keybind_rewrite(
            source,
            &[KeybindUpdate {
                key: key.to_string(),
                value: value.to_string(),
            }],
        );
        assert_eq!(
            plan.malformed_key.as_deref(),
            Some(key),
            "{key:?}={value:?}"
        );
        assert!(!plan.changed);
        assert_eq!(plan.output, source);
    }
}

#[test]
fn reconciler_rejects_keybind_patch_with_injected_line_break() {
    let base = std::env::temp_dir().join(format!("lampas-rust-keybind-inj-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let original = "version:1344\nkey_a:key.keyboard.a\n";
    fs::write(base.join("options.txt"), original).unwrap();
    let patch: ConfigPatch = serde_json::from_value(serde_json::json!({
        "id": "inj",
        "revision": 1,
        "path": "options.txt",
        "adapter": "properties",
        "mode": "once",
        "missingFile": "defer",
        "operations": [
            { "op": "set", "path": ["key_a\nevil"], "value": "key.keyboard.x" }
        ]
    }))
    .unwrap();
    let patches = [patch];
    let prev = BTreeMap::new();
    let disabled = HashSet::new();
    let res = reconcile_config_patches(ReconcileOptions {
        game_dir: &base,
        patches: &patches,
        prev_applied: &prev,
        disabled_mod_ids: &disabled,
    });
    assert!(res.is_err());
    assert_eq!(
        fs::read_to_string(base.join("options.txt")).unwrap(),
        original
    );
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn ini_rejects_malformed_section_key_and_value() {
    let bad: Vec<ConfigOperation> = vec![
        set_op(&["sec\nx", "k"], serde_json::json!("v")),
        set_op(&["sec", "k\nx"], serde_json::json!("v")),
        set_op(&["sec[", "k"], serde_json::json!("v")),
        set_op(&["sec]", "k"], serde_json::json!("v")),
        set_op(&["sec", "k=x"], serde_json::json!("v")),
        set_op(&["sec", "k:x"], serde_json::json!("v")),
        set_op(&["sec", "k x"], serde_json::json!("v")),
        set_op(&["sec", "k"], serde_json::json!("v\nevil=1")),
        set_op(&["sec", "k"], serde_json::json!("v\r")),
    ];
    for op in bad {
        assert!(
            apply("ini", "", std::slice::from_ref(&op)).is_err(),
            "{op:?}"
        );
    }
    assert!(apply("ini", "", &[set_op(&["sec", "k"], serde_json::json!("v"))]).is_ok());
}

#[test]
fn properties_rejects_malformed_keys() {
    for key in [
        "a=b", "a:b", "a b", "a\tb", "a\nb", "a\rb", "#c", "!c", "a\u{1}b", "",
    ] {
        assert!(
            apply("properties", "", &[set_op(&[key], serde_json::json!("v"))]).is_err(),
            "{key:?}"
        );
    }
    assert!(
        apply(
            "properties",
            "",
            &[set_op(&["a.b-c_d"], serde_json::json!("v"))]
        )
        .is_ok()
    );
}

#[test]
fn yaml_quotes_indicator_and_control_scalars() {
    for (value, expected) in [
        ("[x]", "a: \"[x]\"\n"),
        ("{x}", "a: \"{x}\"\n"),
        ("&x", "a: \"&x\"\n"),
        ("*x", "a: \"*x\"\n"),
        ("!x", "a: \"!x\"\n"),
        ("|x", "a: \"|x\"\n"),
        (">x", "a: \">x\"\n"),
        ("%x", "a: \"%x\"\n"),
        ("@x", "a: \"@x\"\n"),
        ("`x", "a: \"`x\"\n"),
        (", x", "a: \", x\"\n"),
        ("- x", "a: \"- x\"\n"),
        ("? x", "a: \"? x\"\n"),
        ("l1\rl2", "a: \"l1\\rl2\"\n"),
    ] {
        let out = apply("yaml", "", &[set_op(&["a"], serde_json::json!(value))]).unwrap();
        assert_eq!(out, expected, "{value:?}");
    }
}

#[test]
fn yaml_hash_inside_quoted_value_is_not_a_comment() {
    let out = apply(
        "yaml",
        "a: \"x # y\"\nb: 1\n",
        &[set_op(&["a"], serde_json::json!("z"))],
    )
    .unwrap();
    assert_eq!(out, "a: z\nb: 1\n");
}

#[test]
fn yaml_rejects_excessive_aliases_and_operations() {
    let mut src = String::from("a: &x 1\n");
    for i in 0..70 {
        src.push_str(&format!("b{i}: *x\n"));
    }
    assert!(
        AdapterRegistry::get("yaml")
            .unwrap()
            .validate(&src)
            .is_err()
    );

    let ops: Vec<ConfigOperation> = (0..1025)
        .map(|i| set_op(&["a"], serde_json::json!(i)))
        .collect();
    for adapter in ["yaml", "json", "toml"] {
        assert!(apply(adapter, "", &ops).is_err(), "{adapter}");
    }
}

#[test]
fn yaml_rejects_nested_alias_bomb_under_alias_cap() {
    // 16 levels of 3 aliases = 48 aliases (< 64), but 3^16 expanded nodes.
    let mut src = String::from("a0: &a0 [x, y, z]\n");
    for i in 1..=16 {
        let prev = i - 1;
        src.push_str(&format!("a{i}: &a{i} [*a{prev}, *a{prev}, *a{prev}]\n"));
    }
    assert!(
        AdapterRegistry::get("yaml")
            .unwrap()
            .validate(&src)
            .is_err(),
        "nested alias bomb must be rejected by expanded-node guard"
    );
}

#[test]
fn yaml_allows_comment_bullets_and_escaped_single_quotes_with_hash() {
    let mut comments = String::new();
    for i in 0..80 {
        comments.push_str(&format!("# * bullet {i}\n"));
    }
    comments.push_str("a: 1\n");
    assert!(
        AdapterRegistry::get("yaml")
            .unwrap()
            .validate(&comments)
            .is_ok()
    );

    let out = apply(
        "yaml",
        "a: 'it''s # not a comment'\nb: 1\n",
        &[set_op(&["a"], serde_json::json!("z"))],
    )
    .unwrap();
    assert_eq!(out, "a: z\nb: 1\n");
}

#[test]
fn json_remove_keeps_unrelated_comment_before_close() {
    let source = "{\n  \"a\": {\n    // keep me\n  },\n  \"b\": 1,\n  \"c\": 2\n}\n";
    let ops: Vec<ConfigOperation> =
        vec![serde_json::from_value(serde_json::json!({ "op": "remove", "path": ["c"] })).unwrap()];
    let out = apply("json", source, &ops).unwrap();
    assert!(out.contains("// keep me"), "{out}");
    assert!(!out.contains("\"c\""), "{out}");
}
