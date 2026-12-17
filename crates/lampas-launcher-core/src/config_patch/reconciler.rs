use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::policy_config::path_policy::{
    PathOwnershipCategory, PhysicalAncestryOptions, check_physical_ancestry_sync,
};
use crate::sync_storage::file_transfer::is_reparse_or_symlink;
use crate::sync_storage::sync_engine::now_utc_iso;
use crate::sync_storage::write_atomic_file;

use super::keybind_lines::{KeybindUpdate, plan_keybind_rewrite};
use super::registry::AdapterRegistry;
use super::types::{
    AppliedConfigPatchState, ConfigOperation, ConfigPatch, ConfigPatchMode, MissingFilePolicy,
};

const MAX_CONFIG_PATCH_FILE_BYTES: u64 = 8 * 1024 * 1024;

const PROTECTED_ROOT_DIRS: &[&str] = &["saves", "screenshots", "logs", "crash-reports"];
const PROTECTED_ROOT_FILES: &[&str] = &[
    "options.txt",
    "servers.dat",
    "usercache.json",
    "hotbar.nbt",
    "realms_persistence.json",
];

#[derive(Debug, Clone)]
pub struct ReconcileOptions<'a> {
    pub game_dir: &'a Path,
    pub patches: &'a [ConfigPatch],
    pub prev_applied: &'a BTreeMap<String, AppliedConfigPatchState>,
    pub disabled_mod_ids: &'a HashSet<String>,
}

#[derive(Debug, Clone)]
pub struct ReconcileResult {
    pub applied_state: BTreeMap<String, AppliedConfigPatchState>,
    pub applied_count: usize,
    pub unchanged_count: usize,
    pub deferred_count: usize,
}

fn canonicalize_rel_path(rel: &str) -> Result<String> {
    if rel.is_empty() || rel.chars().any(|c| c.is_control()) {
        bail!("Invalid path");
    }
    let normalized = rel.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains("//") || normalized.contains(':') {
        bail!("Unsafe path '{rel}'");
    }
    let parts: Vec<&str> = normalized.split('/').collect();
    for p in &parts {
        if p.is_empty()
            || *p == "."
            || *p == ".."
            || matches!(*p, "__proto__" | "constructor" | "prototype")
        {
            bail!("Unsafe path segment '{p}'");
        }
    }
    Ok(parts.join("/"))
}

fn is_path_protected(canonical: &str) -> bool {
    let lower = canonical.to_ascii_lowercase();
    if PROTECTED_ROOT_FILES.contains(&lower.as_str()) {
        return true;
    }
    let first = lower.split('/').next().unwrap_or("");
    PROTECTED_ROOT_DIRS.contains(&first)
}

pub fn is_safe_config_patch_path(target_path: &str) -> bool {
    let Ok(canonical) = canonicalize_rel_path(target_path) else {
        return false;
    };
    if is_path_protected(&canonical) {
        return false;
    }
    if canonical == ".lampas" || canonical.starts_with(".lampas/") {
        return false;
    }
    true
}

pub fn is_options_keybind_patch(patch: &ConfigPatch) -> bool {
    let Ok(canonical) = canonicalize_rel_path(&patch.path) else {
        return false;
    };
    if canonical != "options.txt"
        || patch.adapter != "properties"
        || patch.mode != ConfigPatchMode::Once
        || patch.missing_file != MissingFilePolicy::Defer
        || patch.operations.is_empty()
    {
        return false;
    }
    patch.operations.iter().all(|op| match op {
        ConfigOperation::Set { path, value } if path.len() == 1 => {
            let key = path[0].as_str();
            let Some(val_str) = value.as_str() else {
                return false;
            };
            key.starts_with("key_")
                && (val_str.starts_with("key.keyboard.") || val_str.starts_with("key.mouse."))
        }
        _ => false,
    })
}

fn resolve_contained_path(game_dir: &Path, rel: &str) -> Result<PathBuf> {
    let canonical = canonicalize_rel_path(rel)?;
    let mut out = game_dir.to_path_buf();
    for part in canonical.split('/') {
        let p = Path::new(part);
        if p.components().any(|c| !matches!(c, Component::Normal(_))) {
            bail!("Unsafe path component in '{rel}'");
        }
        out.push(part);
    }
    Ok(out)
}

fn atomic_write_config(dest: &Path, content: &str) -> Result<()> {
    write_atomic_file(dest, content.as_bytes()).map_err(|e| anyhow::anyhow!("{e}"))
}

fn read_bounded_config_text(path: &Path) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if is_reparse_or_symlink(&meta) || !meta.is_file() {
        bail!(
            "Refusing symlink or non-regular config file '{}'",
            path.display()
        );
    }
    if meta.len() > MAX_CONFIG_PATCH_FILE_BYTES {
        bail!(
            "Config file '{}' exceeds {} byte limit ({} bytes)",
            path.display(),
            MAX_CONFIG_PATCH_FILE_BYTES,
            meta.len()
        );
    }
    Ok(fs::read_to_string(path)?)
}

fn now_iso_stub() -> String {
    now_utc_iso()
}

pub fn reconcile_config_patches(opts: ReconcileOptions<'_>) -> Result<ReconcileResult> {
    let mut applied_state = opts.prev_applied.clone();
    let mut applied_count = 0usize;
    let mut unchanged_count = 0usize;
    let mut deferred_count = 0usize;

    for patch in opts.patches {
        let keybind = is_options_keybind_patch(patch);
        if !is_safe_config_patch_path(&patch.path) && !keybind {
            bail!(
                "[Config Patch] ✗ {}: unsafe target path '{}'",
                patch.id,
                patch.path
            );
        }

        if let Some(mod_id) = &patch.mod_id
            && opts.disabled_mod_ids.contains(mod_id)
        {
            deferred_count += 1;
            continue;
        }

        if patch.mode == ConfigPatchMode::Once
            && let Some(existing) = applied_state.get(&patch.id)
            && existing.revision >= patch.revision
        {
            unchanged_count += 1;
            continue;
        }

        for op in &patch.operations {
            if let ConfigOperation::Set { path, .. } | ConfigOperation::Remove { path } = op {
                for seg in path {
                    let s = seg.as_str();
                    if matches!(s.as_str(), "__proto__" | "constructor" | "prototype") {
                        bail!(
                            "[Config Patch] ✗ {}: Prototype-sensitive operation rejected.",
                            patch.id
                        );
                    }
                }
            }
        }

        let target_full_path = resolve_contained_path(opts.game_dir, &patch.path)?;

        let ancestry_opts = if keybind {
            PhysicalAncestryOptions {
                enforce_ownership: false,
                expected_category: Some(PathOwnershipCategory::ProtectedPlayerData),
                disallow_symlinks: true,
            }
        } else {
            PhysicalAncestryOptions {
                enforce_ownership: true,
                expected_category: None,
                disallow_symlinks: true,
            }
        };
        if let Err(ancestry_err) =
            check_physical_ancestry_sync(opts.game_dir, &target_full_path, &ancestry_opts)
        {
            if keybind {
                deferred_count += 1;
                continue;
            }
            return Err(ancestry_err.into());
        }

        if !target_full_path.exists() {
            if patch.missing_file == MissingFilePolicy::Defer {
                deferred_count += 1;
                continue;
            }
            let adapter = AdapterRegistry::get(&patch.adapter)?;
            if !adapter.can_create() {
                bail!(
                    "[Config Patch] ✗ {}: adapter '{}' does not support creating new files",
                    patch.id,
                    patch.adapter
                );
            }
            let res = adapter.apply("", &patch.operations)?;
            adapter.validate(&res.output)?;
            atomic_write_config(&target_full_path, &res.output)?;
            applied_count += 1;
            if patch.mode == ConfigPatchMode::Once {
                applied_state.insert(
                    patch.id.clone(),
                    AppliedConfigPatchState {
                        revision: patch.revision,
                        applied_at: now_iso_stub(),
                    },
                );
            }
            continue;
        }

        if keybind {
            let Ok(source) = read_bounded_config_text(&target_full_path) else {
                deferred_count += 1;
                continue;
            };
            if source.contains('\0') || source.contains('\u{FFFD}') {
                deferred_count += 1;
                continue;
            }
            let updates: Vec<KeybindUpdate> = patch
                .operations
                .iter()
                .filter_map(|op| match op {
                    ConfigOperation::Set { path, value } if !path.is_empty() => {
                        Some(KeybindUpdate {
                            key: path[0].as_str(),
                            value: value.as_str().unwrap_or_default().to_string(),
                        })
                    }
                    _ => None,
                })
                .collect();
            let plan = plan_keybind_rewrite(&source, &updates);
            if plan.malformed_key.is_some() || plan.missing_version_for_append.is_some() {
                deferred_count += 1;
                continue;
            }
            if !plan.changed {
                unchanged_count += 1;
            } else {
                atomic_write_config(&target_full_path, &plan.output)?;
                let written = fs::read_to_string(&target_full_path)?;
                let check = plan_keybind_rewrite(&written, &updates);
                if check.malformed_key.is_some()
                    || check.missing_version_for_append.is_some()
                    || check.changed
                {
                    bail!(
                        "[Config Patch] ✗ {}: post-patch verification failed",
                        patch.id
                    );
                }
                applied_count += 1;
            }
            applied_state.insert(
                patch.id.clone(),
                AppliedConfigPatchState {
                    revision: patch.revision,
                    applied_at: now_iso_stub(),
                },
            );
            continue;
        }

        let adapter = AdapterRegistry::get(&patch.adapter)?;
        let source = read_bounded_config_text(&target_full_path)
            .with_context(|| format!("failed to read target '{}'", patch.path))?;
        adapter.validate(&source)?;
        let res = adapter.apply(&source, &patch.operations)?;
        adapter.validate(&res.output)?;

        if !res.changed {
            unchanged_count += 1;
            if patch.mode == ConfigPatchMode::Once {
                applied_state.insert(
                    patch.id.clone(),
                    AppliedConfigPatchState {
                        revision: patch.revision,
                        applied_at: now_iso_stub(),
                    },
                );
            }
            continue;
        }

        atomic_write_config(&target_full_path, &res.output)?;

        // Post-patch idempotency verification
        let written = fs::read_to_string(&target_full_path)?;
        adapter.validate(&written)?;
        let reapply = adapter.apply(&written, &patch.operations)?;
        if reapply.changed {
            bail!(
                "[Config Patch] ✗ {}: post-patch verification failed: reconciliation was not idempotent",
                patch.id
            );
        }

        applied_count += 1;
        if patch.mode == ConfigPatchMode::Once {
            applied_state.insert(
                patch.id.clone(),
                AppliedConfigPatchState {
                    revision: patch.revision,
                    applied_at: now_iso_stub(),
                },
            );
        }
    }

    Ok(ReconcileResult {
        applied_state,
        applied_count,
        unchanged_count,
        deferred_count,
    })
}
