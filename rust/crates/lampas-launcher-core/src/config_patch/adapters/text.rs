use anyhow::{Result, bail};

use crate::config_patch::types::{ConfigOperation, ConfigPatchAdapter, PatchResult};

pub struct TextConfigAdapter;

impl ConfigPatchAdapter for TextConfigAdapter {
    fn can_create(&self) -> bool {
        false
    }

    fn validate(&self, source: &str) -> Result<()> {
        if source.contains('\0') {
            bail!("Invalid text file: null bytes detected");
        }
        Ok(())
    }

    fn apply(&self, source: &str, operations: &[ConfigOperation]) -> Result<PatchResult> {
        self.validate(source)?;
        let mut current = source.to_string();
        let mut changed = false;
        let mut details = Vec::new();

        for op in operations {
            let (search, replacement, expected_matches) = match op {
                ConfigOperation::ReplaceLiteral {
                    search,
                    replacement,
                    expected_matches,
                } => (search, replacement, *expected_matches),
                ConfigOperation::Set { .. } => {
                    bail!("Text adapter only supports 'replaceLiteral' operations, got 'set'");
                }
                ConfigOperation::Remove { .. } => {
                    bail!("Text adapter only supports 'replaceLiteral' operations, got 'remove'");
                }
            };

            if search.is_empty() {
                bail!("replaceLiteral requires a non-empty 'search' string");
            }
            if expected_matches < 1 {
                bail!("replaceLiteral requires 'expectedMatches' to be an integer >= 1");
            }

            let count = current.matches(search.as_str()).count();

            if count == 0 {
                if replacement.is_empty() {
                    continue;
                }
                let rep_count = current.matches(replacement.as_str()).count();
                if rep_count >= expected_matches {
                    continue;
                }
                bail!(
                    "replaceLiteral expected {expected_matches} matches for '{search}', but found 0 (and replacement not present)"
                );
            }

            if count != expected_matches {
                bail!(
                    "replaceLiteral expected {expected_matches} matches for '{search}', but found {count}"
                );
            }

            current = current.replace(search.as_str(), replacement.as_str());
            changed = true;
            let suffix = if count > 1 { "es" } else { "" };
            details.push(format!(
                "'{search}' → '{replacement}' ({count} match{suffix})"
            ));
        }

        Ok(PatchResult {
            changed,
            output: current,
            details,
        })
    }
}
