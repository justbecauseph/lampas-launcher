//! Format- and comment-preserving config patch engine (Spike 1).

pub mod adapters;
pub mod keybind_lines;
pub mod reconciler;
pub mod registry;
pub mod types;

pub use reconciler::{ReconcileOptions, ReconcileResult, reconcile_config_patches};
pub use registry::AdapterRegistry;
pub use types::{
    AppliedConfigPatchState, ConfigOperation, ConfigPatch, ConfigPatchAdapter, ConfigPatchMode,
    MissingFilePolicy, PatchResult, PathSegment,
};
