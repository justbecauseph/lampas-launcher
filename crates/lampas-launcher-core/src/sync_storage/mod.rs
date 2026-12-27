//! Fast sync, full repair, file transfer, crash-safe move journal, and removal (Track 2).

pub mod file_transfer;
pub mod game_directory;
pub mod game_files_removal;
pub mod storage_usage;
pub mod sync_engine;
pub mod sync_safety;

pub use file_transfer::{
    HashAlgorithm, OperationSingleFlight, SeedPlacementOutcome, TRANSFER_LIMITS, TransferError,
    download_verified, place_seed_file_if_absent, replace_file_atomic, run_bounded_pool,
    stream_verified, write_atomic_file,
};
pub use game_directory::{
    DirectoryMoveJournal, GameDirectoryManager, JournalPhase, MoveReceipt, RecoveryHold,
    StagingMarker,
};
pub use game_files_removal::{
    RemovalPlan, plan_game_files_removal, plan_game_files_removal_for_folder, remove_game_files,
    remove_game_files_for_folder,
};
pub use storage_usage::{TOP_STORAGE_FOLDERS, resolve_safe_game_subfolder, scan_game_dir_storage};
pub use sync_engine::{
    CatalogSearchItem, ClientManifest, LauncherSync, MAX_SUPPORTED_PROTOCOL, ManifestDownloadInfo,
    ManifestFileEntry, ManifestFileHashes, ManifestModEntry, SyncOptions, build_mod_catalog,
    canonicalize_rel_path, get_installed_runtime, is_optional_manifest_mod, is_preserved_seed_file,
    is_protected_player_data, search_mod_catalog,
};
pub use sync_safety::{SyncBlockReason, SyncSafety, SyncSafetyRecord};
