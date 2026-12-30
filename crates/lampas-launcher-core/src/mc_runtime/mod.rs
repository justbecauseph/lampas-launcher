//! Java runtime, Minecraft 26.2 + Fabric bootstrap, and process runner subsystem.

pub mod client_content;
pub mod fabric_meta;
pub mod game_log_stream;
pub mod game_runner;
pub mod game_session;
pub mod game_start_watcher;
pub mod internal;
pub mod java_runtime;
pub mod launch_secrets;
pub mod minecraft_bootstrap;
pub mod music_audio_helper;
pub mod version_meta;
pub mod window_maximizer;

pub use client_content::{
    ClientModManager, PackFormat, ResourcePackManager, ShaderPackManager,
    assert_resource_pack_archive, declared_pack_formats, game_resource_pack_format,
    is_resource_pack_selected, is_valid_server_address, read_selected_resource_packs,
    reconcile_required_resource_packs, reconcile_resource_packs, resource_pack_compatibility,
    resource_pack_identifier, set_resource_pack_selected, verify_required_resource_packs,
};
pub use fabric_meta::{
    FabricLibraryDefinition, FabricMetaResolver, FabricMetaResolverOptions, FabricRuntimeMetadata,
    ParsedMavenCoordinate, maven_to_path, parse_maven_coordinate, validate_fabric_runtime_metadata,
};
pub use game_log_stream::{
    BoundedLogBatchTransport, LogBatchTransportOptions, ProcessLogFramer, ProcessLogFramerOptions,
    TransportMetrics,
};
pub use game_runner::{
    GameLaunchRequest, GameRunner, LaunchArgumentOptions, LaunchArgumentParts, LaunchIdentity,
    TokenProblem, build_launch_argument_parts, launch_sign_in_message, minecraft_token_problem,
    resolve_launch_identity, spawn_detached_process,
};
pub use game_session::{
    GAME_SESSION_FILENAME, GameSessionRecord, GameSessionVerdict, ProcessProbe,
    SESSION_MARKER_PROPERTY, SystemProcessProbe, classify_game_session, clear_game_session,
    find_adoptable_game, get_game_session_path, new_game_session_id, read_game_session,
    session_marker_arg, write_game_session,
};
pub use game_start_watcher::{GameStartWatcher, is_game_started_line};
pub use internal::{
    DISCARDED_LOG_RECORD, HashAlgorithm, RuntimeError, canonicalize_relative_path,
    classify_java_args, parse_java_args, sanitize_log_text,
};
pub use java_runtime::{
    JavaEntryType, JavaRuntimeManager, ValidatedJavaRuntimeManifestEntry, parse_java_major_version,
    validate_java_runtime_manifest,
};
pub use launch_secrets::{
    LaunchArgfile, quote_argfile_token, scrub_jvm_crash_files, sweep_stale_launch_argfiles,
    write_launch_argfile,
};
pub use minecraft_bootstrap::{
    MAX_NATIVE_ARCHIVE_BYTES, MAX_NATIVE_ENTRY_BYTES, MAX_NATIVE_EXPANDED_BYTES,
    MinecraftBootstrap, NativeExtractionBudget, PrepareGameEnvironmentOptions,
    PreparedGameEnvironment, VerificationMode, extract_native_archive_bounded, is_library_allowed,
    is_library_allowed_host,
};
pub use music_audio_helper::{
    MUSIC_AUDIO_HELPER_FILENAME, MUSIC_AUDIO_PORT_PROPERTY, MUSIC_AUDIO_TOKEN_ENV,
    MusicAudioHelperSession, generate_helper_token, parse_port_line, resolve_helper_exe,
    resolve_helper_exe_near, spawn_music_audio_helper,
};
pub use version_meta::{
    EMBEDDED_VERSION_META_26_2_JSON, MavenCoordinate, VersionMeta262, load_version_meta_26_2,
    resolve_runtime_definition, validate_runtime_definition,
};
pub use window_maximizer::{MaximizeExit, WindowMaximizerHandle, maximize_game_window};
