pub mod config_manager;
pub mod java_args_policy;
pub mod logger;
pub mod metadata_policy;
pub mod operations;
pub mod path_policy;
pub mod portal_policy;
pub mod privacy;
pub mod transport_policy;

pub use config_manager::{ConfigManager, get_user_data_dir};
pub use java_args_policy::{
    JavaArgClassification, classify_java_args, is_launch_target_token, is_ordinary_tuning_option,
    is_privileged_java_arg, parse_java_args,
};
pub use logger::{LauncherLogger, LoggerMetrics};
pub use metadata_policy::{
    MANIFEST_SCHEMA_VERSION, MAX_SUPPORTED_PROTOCOL, MetadataPolicyError, RELEASE_SCHEMA_VERSION,
    is_transient_metadata_fetch_failure, validate_client_manifest, validate_installation_state,
    validate_release_descriptor,
};
pub use operations::{
    ActiveOperationInfo, LAUNCHER_ONLY_SETTING_KEYS, LauncherOperationType, OperationCoordinator,
    OperationError, OperationScope,
};
pub use path_policy::{
    PathContainmentError, PathOwnershipCategory, assert_subordinate_root,
    canonicalize_relative_path, check_physical_ancestry_sync, get_canonical_disk_path,
    get_ownership_category, is_options_keybind_patch, is_path_protected, is_preserved_seed_file,
    is_safe_relative_path, is_valid_digest_string, normalize_path_key, resolve_and_contain_path,
    validate_digest_string,
};
pub use portal_policy::{
    DevelopmentPortalPolicy, PortalPolicy, PortalPolicyError, is_approved_remote_host,
    is_exact_loopback_host, normalize_portal_url, portal_fetch, validate_web_url,
};
pub use privacy::{DISCARDED_LOG_RECORD, MAX_RAW_LOG_BYTES, is_secret_field, sanitize_log_text};
pub use transport_policy::{
    TransportKind, TransportPolicyError, TransportPolicyOptions,
    fetch_with_client_and_redirect_policy, fetch_with_redirect_policy, is_private_ip_literal,
    validate_transport_url,
};
