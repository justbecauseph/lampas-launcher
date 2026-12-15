use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigPatchMode {
    Enforce,
    Once,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MissingFilePolicy {
    Defer,
    Create,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PathSegment {
    Key(String),
    Index(usize),
}

impl PathSegment {
    pub fn as_str(&self) -> String {
        match self {
            PathSegment::Key(s) => s.clone(),
            PathSegment::Index(i) => i.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum ConfigOperation {
    Set {
        path: Vec<PathSegment>,
        value: Value,
    },
    Remove {
        path: Vec<PathSegment>,
    },
    ReplaceLiteral {
        search: String,
        replacement: String,
        #[serde(rename = "expectedMatches")]
        expected_matches: usize,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigPatch {
    pub id: String,
    pub revision: u64,
    pub path: String,
    pub adapter: String,
    pub mode: ConfigPatchMode,
    pub missing_file: MissingFilePolicy,
    #[serde(default)]
    pub mod_id: Option<String>,
    pub operations: Vec<ConfigOperation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedConfigPatchState {
    pub revision: u64,
    pub applied_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchResult {
    pub changed: bool,
    pub output: String,
    pub details: Vec<String>,
}

pub trait ConfigPatchAdapter: Send + Sync {
    fn can_create(&self) -> bool;
    fn validate(&self, source: &str) -> anyhow::Result<()>;
    fn apply(&self, source: &str, operations: &[ConfigOperation]) -> anyhow::Result<PatchResult>;
}
