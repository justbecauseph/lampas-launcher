use std::fs;
use std::sync::Mutex;

use serde_json::json;
use tempfile::TempDir;

use lampas_launcher_core::policy_config::{
    ConfigManager, DevelopmentPortalPolicy, LauncherLogger, LauncherOperationType,
    MAX_RAW_LOG_BYTES, OperationCoordinator, OperationError, PortalPolicy, PortalPolicyError,
    TransportKind, TransportPolicyOptions, assert_subordinate_root, canonicalize_relative_path,
    classify_java_args, fetch_with_redirect_policy, get_user_data_dir, is_options_keybind_patch,
    is_path_protected, is_preserved_seed_file, is_private_ip_literal, normalize_portal_url,
    parse_java_args, portal_fetch, sanitize_log_text, validate_client_manifest,
    validate_installation_state, validate_release_descriptor, validate_transport_url,
};
use lampas_launcher_core::types::{SelectedChannel, UpdateSettingsDto};

static TEST_ENV_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn privacy_sanitizes_all_secret_classes() {
    let url_res = sanitize_log_text("GET https://user:pass@dev.lampas.town/cb?code=abc#frag");
    assert_eq!(url_res, "GET https://dev.lampas.town/cb?redacted");

    let hdr_res = sanitize_log_text("Authorization: Bearer secret123\nCookie: sid=xyz");
    assert!(hdr_res.contains("Authorization: [REDACTED]"));
    assert!(hdr_res.contains("Cookie: [REDACTED]"));

    let jwt =
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwMTIzNDU2Nzg5MCJ9.sig123456";
    assert_eq!(sanitize_log_text(jwt), "[JWT_REDACTED]");

    let json_res = sanitize_log_text(r#"{"minecraftAccessToken": "tok123", "name": "mark"}"#);
    assert!(json_res.contains(r#""minecraftAccessToken": "[REDACTED]""#));
    assert!(json_res.contains(r#""name": "mark""#));

    let cli_res = sanitize_log_text("java --accessToken=mysecret --other ok");
    assert_eq!(cli_res, "java --accessToken [REDACTED] --other ok");

    let kv_res = sanitize_log_text("refresh_token=abc123&foo=bar");
    assert_eq!(kv_res, "refresh_token=[REDACTED]&foo=bar");

    let huge = "a".repeat(MAX_RAW_LOG_BYTES + 1);
    assert_eq!(sanitize_log_text(&huge), "[Oversized log record discarded]");
}

#[test]
fn logger_rotates_and_sanitizes() {
    let dir = TempDir::new().unwrap();
    let logger = LauncherLogger::init(dir.path()).unwrap();
    logger.set_max_file_bytes(1024);

    for i in 0..40 {
        logger.info(&format!(
            "line {i} Bearer secret_token_value_12345 padding_for_rotation_testing_abcdef"
        ));
    }
    logger.close().unwrap();

    let current = fs::read_to_string(dir.path().join("launcher.log")).unwrap();
    assert!(!current.contains("secret_token_value_12345"));
    assert!(current.contains("Bearer [REDACTED]"));
    assert!(dir.path().join("launcher.previous.log").exists());
    assert_eq!(logger.metrics().dropped_count, 0);
}

#[test]
fn path_policy_rejects_traversal_ads_dos_and_protects_player_data() {
    assert_eq!(
        canonicalize_relative_path("mods\\fabric-api.jar").unwrap(),
        "mods/fabric-api.jar"
    );
    for bad in [
        "",
        "../secret",
        "mods/../saves",
        "/etc/passwd",
        "C:\\Windows\\System32",
        "mods/CON",
        "mods/nul.txt",
        "mods/file:stream",
        "mods/trailing.",
        "mods/trailing ",
        "mods/__proto__/x",
        "mods/foo\0bar",
    ] {
        assert!(
            canonicalize_relative_path(bad).is_err(),
            "expected '{bad}' to be rejected"
        );
    }

    assert!(is_path_protected("saves/world/level.dat"));
    assert!(is_path_protected("mods/../options.txt"));
    assert!(is_path_protected(".lampas/installation.json"));
    assert!(!is_path_protected("mods/sodium.jar"));

    assert!(is_preserved_seed_file("options.txt", "PRESERVE"));
    assert!(is_preserved_seed_file("servers.dat", "PRESERVE"));
    assert!(!is_preserved_seed_file("OPTIONS.TXT", "PRESERVE"));
    assert!(!is_preserved_seed_file("options.txt", "MANAGED"));

    let valid_kb = json!({
        "path": "options.txt",
        "adapter": "properties",
        "mode": "once",
        "missingFile": "defer",
        "operations": [{ "op": "set", "path": ["key_key.jump"], "value": "key.keyboard.space" }]
    });
    assert!(is_options_keybind_patch(&valid_kb));

    let invalid_kb = json!({
        "path": "options.txt",
        "adapter": "properties",
        "mode": "enforce",
        "missingFile": "defer",
        "operations": [{ "op": "set", "path": ["key_key.jump"], "value": "key.keyboard.space" }]
    });
    assert!(!is_options_keybind_patch(&invalid_kb));

    let root = TempDir::new().unwrap();
    let sub = assert_subordinate_root(root.path(), &root.path().join(".lampas")).unwrap();
    assert!(sub.ends_with(".lampas"));
    assert!(assert_subordinate_root(root.path(), &root.path().join("..").join("escape")).is_err());
}

#[test]
fn portal_and_transport_policy_enforce_origins_and_ssrf() {
    let _g = TEST_ENV_LOCK.lock().unwrap();
    PortalPolicy::reset_for_testing();

    assert_eq!(
        normalize_portal_url(Some("http://dev.lampas.town")).unwrap(),
        "https://dev.lampas.town"
    );
    assert!(normalize_portal_url(Some("https://dev.lampas.town/path")).is_err());
    assert!(normalize_portal_url(Some("https://dev.lampas.town?x=1")).is_err());
    assert!(normalize_portal_url(Some("https://evil.example.com")).is_err());
    assert!(normalize_portal_url(Some("http://127.0.0.1:3000")).is_err());

    PortalPolicy::configure_development_policy(Some(DevelopmentPortalPolicy {
        allow_loopback: true,
        allowed_remote_hosts: vec![],
    }));
    assert_eq!(
        normalize_portal_url(Some("http://127.0.0.1:3000")).unwrap(),
        "http://127.0.0.1:3000"
    );
    PortalPolicy::reset_for_testing();

    assert!(
        validate_transport_url(
            "https://cdn.modrinth.com/data/foo.jar",
            &TransportPolicyOptions::new(TransportKind::Artifact)
        )
        .is_ok()
    );
    assert!(
        validate_transport_url(
            "https://sessionserver.mojang.com/session/minecraft/profile/11111111222233334444555566667777",
            &TransportPolicyOptions::new(TransportKind::Cosmetic)
        )
        .is_ok()
    );
    assert!(
        validate_transport_url(
            "https://textures.minecraft.net/texture/0123456789abcdef",
            &TransportPolicyOptions::new(TransportKind::Cosmetic)
        )
        .is_ok()
    );
    assert!(
        validate_transport_url(
            "https://mc-heads.net/avatar/11111111222233334444555566667777/64",
            &TransportPolicyOptions::new(TransportKind::Cosmetic)
        )
        .is_err()
    );
    assert!(
        validate_transport_url(
            "https://evil.textures.minecraft.net/texture/0123456789abcdef",
            &TransportPolicyOptions::new(TransportKind::Cosmetic)
        )
        .is_err()
    );
    assert!(
        validate_transport_url(
            "https://evil.sessionserver.mojang.com/session/minecraft/profile/11111111222233334444555566667777",
            &TransportPolicyOptions::new(TransportKind::Cosmetic)
        )
        .is_err()
    );
    assert!(
        validate_transport_url(
            "https://169.254.169.254/latest/meta-data",
            &TransportPolicyOptions::new(TransportKind::Artifact)
        )
        .is_err()
    );
    assert!(
        validate_transport_url(
            "https://[::1]/secret",
            &TransportPolicyOptions::new(TransportKind::Artifact)
        )
        .is_err()
    );
    assert!(
        validate_transport_url(
            "https://[::ffff:127.0.0.1]/secret",
            &TransportPolicyOptions::new(TransportKind::Artifact)
        )
        .is_err()
    );
    assert!(
        validate_transport_url(
            "https://[::ffff:169.254.169.254]/latest/meta-data",
            &TransportPolicyOptions::new(TransportKind::Artifact)
        )
        .is_err()
    );
    assert!(
        validate_transport_url(
            "https://100.64.0.1/secret",
            &TransportPolicyOptions::new(TransportKind::Artifact)
        )
        .is_err()
    );
    assert!(
        validate_transport_url(
            "https://100.127.255.254/secret",
            &TransportPolicyOptions::new(TransportKind::Artifact)
        )
        .is_err()
    );
    assert!(is_private_ip_literal("[::ffff:10.0.0.1]"));
    assert!(is_private_ip_literal("[::ffff:100.64.0.1]"));
    assert!(is_private_ip_literal("100.64.0.1"));
    assert!(is_private_ip_literal("100.127.255.254"));
    assert!(!is_private_ip_literal("100.128.0.1"));
    let _ = fetch_with_redirect_policy;
}

#[test]
fn metadata_policy_validates_release_manifest_and_state() {
    let release_val = json!({
        "schemaVersion": 1,
        "pack": "Lampas 2",
        "version": "2.6.92",
        "minecraft": "26.2",
        "loader": { "type": "fabric", "version": "0.20.1" },
        "minimumLauncherVersion": "1.9.0",
        "protocol": 3,
        "created": "2026-12-08T02:58:00Z",
        "clientManifest": "/api/v1/releases/2.6.92/client-manifest",
        "serverManifest": "/api/v1/releases/2.6.92/server-manifest"
    });
    let release = validate_release_descriptor(&release_val).unwrap();

    let mut bad_release = release_val.clone();
    bad_release["unknownField"] = json!(true);
    assert!(validate_release_descriptor(&bad_release).is_err());

    let manifest_val = json!({
        "schemaVersion": 2,
        "pack": "Lampas 2",
        "version": "2.6.92",
        "target": "client",
        "minecraft": "26.2",
        "loader": { "type": "fabric", "version": "0.20.1" },
        "protocol": 3,
        "mods": [{ "id": "sodium" }],
        "files": [{
            "path": "mods/sodium.jar",
            "hashes": { "sha256": "a".repeat(64) },
            "size": 1024,
            "policy": "MANAGED"
        }],
        "configPatches": [{
            "id": "sodium-cfg",
            "revision": 1,
            "path": "config/sodium-options.json",
            "adapter": "json",
            "mode": "once",
            "missingFile": "create",
            "modId": "sodium",
            "operations": []
        }]
    });
    assert!(validate_client_manifest(&manifest_val, &release).is_ok());

    let mut bad_mod_patch = manifest_val.clone();
    bad_mod_patch["configPatches"][0]["modId"] = json!("missing-mod");
    assert!(validate_client_manifest(&bad_mod_patch, &release).is_err());

    // manifest.mods[].optional validation (Option 2 contract + backwards compat)
    let mut valid_optional = manifest_val.clone();
    valid_optional["mods"] = json!([
        { "id": "sodium", "side": "client", "optional": true },
        { "id": "yggdrasil-client", "side": "client", "optional": false },
        { "id": "legacy-client", "side": "client" },
        { "id": "alina", "side": "both", "optional": false },
        { "id": "srv-only", "side": "server", "optional": false }
    ]);
    assert!(validate_client_manifest(&valid_optional, &release).is_ok());

    let mut bad_opt_both = manifest_val.clone();
    bad_opt_both["mods"] = json!([
        { "id": "sodium", "side": "both", "optional": true }
    ]);
    assert!(validate_client_manifest(&bad_opt_both, &release).is_err());

    let mut bad_opt_server = manifest_val.clone();
    bad_opt_server["mods"] = json!([
        { "id": "sodium", "side": "server", "optional": true }
    ]);
    assert!(validate_client_manifest(&bad_opt_server, &release).is_err());

    let mut bad_opt_no_side = manifest_val.clone();
    bad_opt_no_side["mods"] = json!([
        { "id": "sodium", "optional": true }
    ]);
    assert!(validate_client_manifest(&bad_opt_no_side, &release).is_err());

    let mut bad_opt_type = manifest_val.clone();
    bad_opt_type["mods"] = json!([
        { "id": "sodium", "side": "client", "optional": "yes" }
    ]);
    assert!(validate_client_manifest(&bad_opt_type, &release).is_err());

    let mut bad_side = manifest_val.clone();
    bad_side["mods"] = json!([
        { "id": "sodium", "side": "unknown" }
    ]);
    assert!(validate_client_manifest(&bad_side, &release).is_err());

    let state_val = json!({
        "pack": "Lampas 2",
        "version": "2.6.92",
        "installedAt": "2026-12-08T03:00:00Z",
        "files": {
            "mods/sodium.jar": {
                "sha256": "b".repeat(64),
                "size": 1024,
                "policy": "MANAGED"
            }
        }
    });
    let state = validate_installation_state(&state_val, std::path::Path::new(".")).unwrap();
    assert_eq!(state.files.len(), 1);
}

#[test]
fn java_args_policy_blocks_privileged_and_allows_tuning() {
    let ok_tokens = parse_java_args("-XX:+UseG1GC -XX:MaxGCPauseMillis=50 -Dfile.encoding=UTF-8");
    let ok = classify_java_args(&ok_tokens);
    assert!(!ok.is_privileged);
    assert!(!ok.has_launch_target_override);

    let bad_tokens = parse_java_args(
        "-javaagent:evil.jar -agentpath:native.dll -agentlib:jdwp -XX:OnError=calc -XX:OnOutOfMemoryError=sh -Xbootclasspath/a:x.jar --patch-module java.base=x -cp foo.jar -jar bar.jar -Dlampas.launcher.session=fake @argfile.txt",
    );
    let bad = classify_java_args(&bad_tokens);
    assert!(bad.is_privileged);
    assert!(bad.has_launch_target_override);
    assert!(bad.privileged_reasons.len() >= 10);
}

#[test]
fn config_manager_and_operations_enforce_invariants() {
    let _g = TEST_ENV_LOCK.lock().unwrap();
    let dir = TempDir::new().unwrap();
    unsafe {
        std::env::set_var("LAMPAS_USER_DATA_DIR", dir.path());
    }
    ConfigManager::reset_for_testing();
    OperationCoordinator::reset_for_testing();

    assert_eq!(get_user_data_dir(), dir.path());
    let loaded = ConfigManager::load();
    assert_eq!(loaded.selected_channel, SelectedChannel::Stable);

    let updated = ConfigManager::set(UpdateSettingsDto {
        allocated_ram_gb: Some(128.0),
        tray_on_game_start: Some(true),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(updated.allocated_ram_gb, 64.0);
    assert_eq!(updated.tray_on_game_start, Some(true));
    assert_eq!(updated.close_on_game_start, Some(false));

    let updated2 = ConfigManager::set(UpdateSettingsDto {
        close_on_game_start: Some(true),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(updated2.close_on_game_start, Some(true));
    assert_eq!(updated2.tray_on_game_start, Some(false));

    let raw_saved = fs::read_to_string(ConfigManager::config_path()).unwrap();
    assert!(!raw_saved.contains("minecraftAccessToken"));

    let scope = OperationCoordinator::acquire(LauncherOperationType::Sync, None).unwrap();
    assert!(matches!(
        OperationCoordinator::acquire(LauncherOperationType::Repair, None),
        Err(OperationError::Busy { .. })
    ));
    scope.release();

    OperationCoordinator::set_game_running(true);
    assert!(
        OperationCoordinator::assert_can_update_settings(&UpdateSettingsDto {
            tray_on_game_start: Some(false),
            ..Default::default()
        })
        .is_ok()
    );
    assert!(matches!(
        OperationCoordinator::assert_can_update_settings(&UpdateSettingsDto {
            allocated_ram_gb: Some(10.0),
            ..Default::default()
        }),
        Err(OperationError::GameRunningConflict(_))
    ));

    OperationCoordinator::block_mutations("corrupt journal");
    assert!(matches!(
        OperationCoordinator::acquire(LauncherOperationType::Launch, None),
        Err(OperationError::Blocked(_))
    ));
    OperationCoordinator::reset_for_testing();
    ConfigManager::reset_for_testing();
    unsafe {
        std::env::remove_var("LAMPAS_USER_DATA_DIR");
    }
}

#[test]
fn privacy_redacts_oauth_and_client_secret_vectors() {
    let raw = "GET https://alice:s3cr3t@portal.lampas.town/cb?code=abc123&state=xyz \
               Authorization: Bearer my-bearer-tok \
               client_secret=supersecret access_token=tok1 refresh_token=ref1 \
               --client-secret cli_sec --accessToken mc_tok";
    let clean = sanitize_log_text(raw);
    assert!(!clean.contains("s3cr3t"));
    assert!(!clean.contains("abc123"));
    assert!(!clean.contains("my-bearer-tok"));
    assert!(!clean.contains("supersecret"));
    assert!(!clean.contains("tok1"));
    assert!(!clean.contains("ref1"));
    assert!(!clean.contains("cli_sec"));
    assert!(!clean.contains("mc_tok"));
}

#[test]
fn discord_presence_defaults_off_and_updates_while_game_runs() {
    let _g = TEST_ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    unsafe {
        std::env::set_var("LAMPAS_USER_DATA_DIR", dir.path());
    }
    ConfigManager::reset_for_testing();
    OperationCoordinator::reset_for_testing();

    let initial = ConfigManager::load();
    assert_eq!(initial.discord_presence, Some(false));
    assert!(!ConfigManager::to_renderer_dto(&initial).discord_presence);

    OperationCoordinator::set_game_running(true);
    assert!(
        OperationCoordinator::assert_can_update_settings(&UpdateSettingsDto {
            discord_presence: Some(true),
            ..Default::default()
        })
        .is_ok()
    );

    let updated = ConfigManager::set(UpdateSettingsDto {
        discord_presence: Some(true),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(updated.discord_presence, Some(true));
    assert!(ConfigManager::to_renderer_dto(&updated).discord_presence);

    ConfigManager::reset_for_testing();
    let reloaded = ConfigManager::load();
    assert_eq!(reloaded.discord_presence, Some(true));

    OperationCoordinator::reset_for_testing();
    ConfigManager::reset_for_testing();
    unsafe {
        std::env::remove_var("LAMPAS_USER_DATA_DIR");
    }
}

#[test]
fn privacy_redacts_colon_separated_secrets() {
    for input in [
        "access_token: abc123",
        "refresh_token : abc123",
        "client_secret:abc123",
        "api_key: abc123",
        "password: abc123",
        "code_verifier: abc123",
        "token: abc123",
    ] {
        let out = sanitize_log_text(input);
        assert!(!out.contains("abc123"), "leaked secret in '{out}'");
        assert!(out.contains("[REDACTED]"));
    }
    // Prose such as "code: 404" is not a secret.
    assert_eq!(sanitize_log_text("error code: 404"), "error code: 404");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // serializes process-wide PortalPolicy reset across await
async fn portal_fetch_validates_destination_before_sending() {
    let _g = TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    PortalPolicy::reset_for_testing();
    for bad in [
        "https://evil.example.com/api/v1/auth/verify",
        "http://dev.lampas.town/api/v1/auth/verify",
        "https://user:pw@dev.lampas.town/api/v1/auth/verify",
        "http://127.0.0.1:9/api/v1/auth/verify",
        "ftp://dev.lampas.town/x",
    ] {
        let res = portal_fetch(bad, reqwest::Method::GET, None, None).await;
        assert!(
            matches!(res, Err(PortalPolicyError::Policy(_))),
            "expected policy rejection for {bad}"
        );
    }
}

#[test]
fn metadata_policy_rejects_unsafe_urls_and_fields() {
    let _g = TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    PortalPolicy::reset_for_testing();

    let release_val = json!({
        "schemaVersion": 1,
        "pack": "Lampas 2",
        "version": "2.6.92",
        "minecraft": "26.2",
        "loader": { "type": "fabric", "version": "0.20.1" },
        "minimumLauncherVersion": "1.9.0",
        "protocol": 3,
        "created": "2026-12-08T02:58:00Z",
        "clientManifest": "https://dev.lampas.town/api/v1/releases/2.6.92/client-manifest",
        "serverManifest": "https://dev.lampas.town/api/v1/releases/2.6.92/server-manifest"
    });
    let release = validate_release_descriptor(&release_val).unwrap();

    for bad_url in [
        "https://user:pw@dev.lampas.town/api/v1/releases/2.6.92/client-manifest",
        "http://dev.lampas.town/api/v1/releases/2.6.92/client-manifest",
        "http://127.0.0.1:3000/api/v1/releases/2.6.92/client-manifest",
        "https://evil.example.com/api/v1/releases/2.6.92/client-manifest",
        "https://dev.lampas.town/api/v1/releases/2.6.92/client-manifest ",
        "https://dev.lampas.town/api/v1/releases/2.6.92/ client-manifest",
    ] {
        let mut bad = release_val.clone();
        bad["clientManifest"] = json!(bad_url);
        assert!(
            validate_release_descriptor(&bad).is_err(),
            "expected '{bad_url}' to be rejected"
        );
    }

    let mut mixed_origin = release_val.clone();
    mixed_origin["serverManifest"] =
        json!("https://other.lampas.town/api/v1/releases/2.6.92/server-manifest");
    assert!(validate_release_descriptor(&mixed_origin).is_err());

    let mut bad_launch = release_val.clone();
    bad_launch["launch"] = json!({ "autoConnect": "yes" });
    assert!(validate_release_descriptor(&bad_launch).is_err());
    let mut bad_pack = release_val.clone();
    bad_pack["launch"] = json!({ "requiredResourcePacks": [{
        "id": "p", "filename": "../p.zip", "path": "resourcepacks/p.zip",
        "sha256": "a".repeat(64)
    }]});
    assert!(validate_release_descriptor(&bad_pack).is_err());
    let mut good_launch = release_val.clone();
    good_launch["launch"] = json!({
        "autoConnect": true,
        "server": "play.lampas.town:25565",
        "requiredResourcePacks": [{
            "id": "p", "filename": "p.zip", "path": "resourcepacks/p.zip",
            "sha256": "a".repeat(64)
        }]
    });
    assert!(validate_release_descriptor(&good_launch).is_ok());
    let mut bad_server_pack = release_val.clone();
    bad_server_pack["serverResourcePack"] = json!({ "url": "javascript:alert(1)" });
    assert!(validate_release_descriptor(&bad_server_pack).is_err());

    let manifest_val = json!({
        "schemaVersion": 2,
        "pack": "Lampas 2",
        "version": "2.6.92",
        "target": "client",
        "minecraft": "26.2",
        "loader": { "type": "fabric", "version": "0.20.1" },
        "protocol": 3,
        "mods": [{
            "id": "sodium",
            "filename": "sodium.jar",
            "iconUrl": "https://cdn.modrinth.com/icon.png",
            "sourceUrl": "https://modrinth.com/mod/sodium",
            "description": "Renderer"
        }],
        "files": [{
            "path": "mods/sodium.jar",
            "hashes": { "sha256": "a".repeat(64) },
            "size": 1024,
            "policy": "MANAGED",
            "download": {
                "url": "https://cdn.modrinth.com/data/sodium.jar",
                "provider": "modrinth"
            },
            "side": "client",
            "required": true,
            "modId": "sodium",
            "source": "modrinth"
        }]
    });
    assert!(validate_client_manifest(&manifest_val, &release).is_ok());

    type ManifestMutation = fn(&mut serde_json::Value);
    let mutations: &[ManifestMutation] = &[
        |m| m["files"][0]["download"]["url"] = json!("https://user:pw@cdn.modrinth.com/x.jar"),
        |m| m["files"][0]["download"]["url"] = json!("http://cdn.modrinth.com/x.jar"),
        |m| m["files"][0]["download"]["url"] = json!("file:///etc/passwd"),
        |m| m["files"][0]["download"]["url"] = json!("https://cdn.modrinth.com/x y.jar"),
        |m| m["files"][0]["download"]["provider"] = json!(42),
        |m| m["files"][0]["download"]["extra"] = json!("nope"),
        |m| m["files"][0]["download"] = json!(123),
        |m| m["files"][0]["download"] = json!("http://cdn.modrinth.com/x.jar"),
        |m| m["files"][0]["side"] = json!("everywhere"),
        |m| m["files"][0]["required"] = json!("yes"),
        |m| m["files"][0]["modId"] = json!(7),
        |m| m["files"][0]["source"] = json!(["modrinth"]),
        |m| m["mods"][0]["iconUrl"] = json!("javascript:alert(1)"),
        |m| m["mods"][0]["sourceUrl"] = json!("https://u:p@modrinth.com/mod/x"),
        |m| m["mods"][0]["filename"] = json!("../sodium.jar"),
        |m| m["mods"][0]["description"] = json!(42),
    ];
    for (idx, mutate) in mutations.iter().enumerate() {
        let mut bad = manifest_val.clone();
        mutate(&mut bad);
        assert!(
            validate_client_manifest(&bad, &release).is_err(),
            "mutation {idx} should be rejected"
        );
    }

    // Legacy bare HTTPS string download remains accepted.
    let mut bare_download = manifest_val.clone();
    bare_download["files"][0]["download"] = json!("https://cdn.modrinth.com/data/sodium.jar");
    assert!(validate_client_manifest(&bare_download, &release).is_ok());

    // Optional fields stay optional (including explicit nulls).
    let mut minimal = manifest_val.clone();
    minimal["mods"] = json!([{ "id": "sodium", "iconUrl": null, "description": null }]);
    minimal["files"][0]
        .as_object_mut()
        .unwrap()
        .retain(|k, _| matches!(k.as_str(), "path" | "hashes" | "size" | "policy"));
    assert!(validate_client_manifest(&minimal, &release).is_ok());
}

#[cfg(unix)]
#[test]
fn subordinate_root_rejects_dangling_symlinks() {
    use std::os::unix::fs::symlink;

    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let game = root.path().join("game");
    fs::create_dir_all(&game).unwrap();

    // Dangling symlink as the subordinate root itself.
    symlink(outside.path().join("missing"), game.join("mods")).unwrap();
    assert!(assert_subordinate_root(&game, &game.join("mods")).is_err());

    // Dangling symlink as an ancestor of a not-yet-existing subordinate root.
    symlink(
        outside.path().join("missing-parent"),
        game.join("shaderpacks"),
    )
    .unwrap();
    assert!(assert_subordinate_root(&game, &game.join("shaderpacks").join("inner")).is_err());

    // A plain missing root under the game dir is still accepted.
    assert!(assert_subordinate_root(&game, &game.join("fresh")).is_ok());
}
