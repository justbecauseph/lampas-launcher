use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use lampas_launcher_core::config_patch::{
    ConfigOperation, ConfigPatch, ConfigPatchMode, MissingFilePolicy, PathSegment,
};
use lampas_launcher_core::sync_storage::{
    ClientManifest, DirectoryMoveJournal, GameDirectoryManager, HashAlgorithm, JournalPhase,
    LauncherSync, ManifestDownloadInfo, ManifestFileEntry, ManifestFileHashes, ManifestModEntry,
    SeedPlacementOutcome, SyncBlockReason, SyncOptions, SyncSafety, TransferError,
    build_mod_catalog, download_verified, place_seed_file_if_absent, remove_game_files,
    search_mod_catalog,
};
use lampas_launcher_core::types::{InstallationState, LoaderSpec, ReleaseDescriptor};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

async fn spawn_mock_http<F>(handler: F) -> (String, tokio::task::JoinHandle<()>)
where
    F: Fn(String) -> (u16, Vec<u8>) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handler = Arc::new(handler);
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let h = Arc::clone(&handler);
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                let (status, body) = h(path);
                let reason = match status {
                    200 => "OK",
                    404 => "Not Found",
                    503 => "Service Unavailable",
                    _ => "Error",
                };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
            });
        }
    });
    (format!("http://127.0.0.1:{}", addr.port()), handle)
}

fn temp_dir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "lampas-sync-storage-test-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

#[tokio::test]
async fn download_verified_retries_size_mismatch_but_not_hash_mismatch() {
    let root = temp_dir("dl-retry");
    let good_body = b"hello-lampas-artifact-payload".to_vec();
    let good_hash = sha256_hex(&good_body);
    let bad_same_size = vec![b'X'; good_body.len()];

    let size_attempts = Arc::new(AtomicUsize::new(0));
    let hash_attempts = Arc::new(AtomicUsize::new(0));
    let size_att_c = Arc::clone(&size_attempts);
    let hash_att_c = Arc::clone(&hash_attempts);
    let good_c = good_body.clone();
    let bad_c = bad_same_size.clone();

    let (base_url, server) = spawn_mock_http(move |path| match path.as_str() {
        "/flaky-size" => {
            let n = size_att_c.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                (200, b"short".to_vec())
            } else {
                (200, good_c.clone())
            }
        }
        "/corrupt-hash" => {
            hash_att_c.fetch_add(1, Ordering::SeqCst);
            (200, bad_c.clone())
        }
        _ => (404, b"not found".to_vec()),
    })
    .await;

    let client = reqwest::Client::new();

    // 1. Size mismatch retries and succeeds on attempt 2
    let dest1 = root.join("flaky.bin");
    let (sz, sha) = download_verified(
        &client,
        &format!("{base_url}/flaky-size"),
        &dest1,
        HashAlgorithm::Sha256,
        &good_hash,
        Some(good_body.len() as u64),
        1024 * 1024,
        3,
    )
    .await
    .unwrap();
    assert_eq!(sz, good_body.len() as u64);
    assert_eq!(sha, good_hash);
    assert_eq!(size_attempts.load(Ordering::SeqCst), 2);

    // 2. Right size + wrong hash fails IMMEDIATELY on attempt 1 (0 retries!)
    let dest2 = root.join("corrupt.bin");
    let err = download_verified(
        &client,
        &format!("{base_url}/corrupt-hash"),
        &dest2,
        HashAlgorithm::Sha256,
        &good_hash,
        Some(good_body.len() as u64),
        1024 * 1024,
        5,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, TransferError::Integrity { .. }),
        "got {err:?}"
    );
    assert_eq!(hash_attempts.load(Ordering::SeqCst), 1);
    assert!(!dest2.exists());

    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn download_verified_follows_approved_302_and_blocks_unapproved_redirect() {
    use lampas_launcher_core::policy_config::{
        TransportKind, TransportPolicyOptions, validate_transport_url,
    };

    // Portal dev blob URL and t3.storageapi.dev presigned target are both approved artifact URLs
    assert!(
        validate_transport_url(
            "https://dev.lampas.town/api/v1/blobs/ee9b342dfdf0913dae4b8f3d7bd7cf45263243ccf08df993055f1cac729e6ee7",
            &TransportPolicyOptions::new(TransportKind::Artifact)
        )
        .is_ok()
    );
    assert!(
        validate_transport_url(
            "https://t3.storageapi.dev/lampas-blobs/blobs/ee/ee9b342dfdf0913dae4b8f3d7bd7cf45263243ccf08df993055f1cac729e6ee7",
            &TransportPolicyOptions::new(TransportKind::Artifact)
        )
        .is_ok()
    );

    let root = temp_dir("dl-redirect");
    let good_body = b"redirected-blob-payload".to_vec();
    let good_hash = sha256_hex(&good_body);
    let evil_attempts = Arc::new(AtomicUsize::new(0));
    let evil_c = Arc::clone(&evil_attempts);
    let body_c = good_body.clone();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let body_c = body_c.clone();
            let evil_c = Arc::clone(&evil_c);
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let resp = match path {
                    "/api/v1/blobs/good" => {
                        "HTTP/1.1 302 Found\r\nLocation: /storage/good\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    }
                    "/storage/good" => {
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body_c.len()
                        );
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.write_all(&body_c).await;
                        return;
                    }
                    "/api/v1/blobs/evil" => {
                        evil_c.fetch_add(1, Ordering::SeqCst);
                        "HTTP/1.1 302 Found\r\nLocation: https://evil.example.com/payload.jar\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    }
                    _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string(),
                };
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    let client = reqwest::Client::new();
    let base_url = format!("http://127.0.0.1:{port}");

    // 1. Approved 302 redirect succeeds and verifies SHA-256
    let dest_ok = root.join("ok.bin");
    let (sz, sha) = download_verified(
        &client,
        &format!("{base_url}/api/v1/blobs/good"),
        &dest_ok,
        HashAlgorithm::Sha256,
        &good_hash,
        Some(good_body.len() as u64),
        1024 * 1024,
        3,
    )
    .await
    .unwrap();
    assert_eq!(sz, good_body.len() as u64);
    assert_eq!(sha, good_hash);

    // 2. Unapproved 302 target fails immediately with TransferError::Policy (0 retries)
    let dest_evil = root.join("evil.bin");
    let err = download_verified(
        &client,
        &format!("{base_url}/api/v1/blobs/evil"),
        &dest_evil,
        HashAlgorithm::Sha256,
        &good_hash,
        Some(good_body.len() as u64),
        1024 * 1024,
        5,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, TransferError::Policy { .. }), "got {err:?}");
    assert_eq!(evil_attempts.load(Ordering::SeqCst), 1);
    assert!(!dest_evil.exists());

    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn seed_file_places_once_and_keeps_existing() {
    let root = temp_dir("seed");
    let target = root.join("options.txt");
    assert_eq!(
        place_seed_file_if_absent(&target, b"version:4903\n").unwrap(),
        SeedPlacementOutcome::Placed
    );
    assert_eq!(
        place_seed_file_if_absent(&target, b"overwrite").unwrap(),
        SeedPlacementOutcome::Kept
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "version:4903\n");
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn sync_pack_fast_repair_safety_and_catalog() {
    let root = temp_dir("sync");
    let game_dir = root.join("game");
    fs::create_dir_all(game_dir.join("mods")).unwrap();
    fs::create_dir_all(game_dir.join("saves/world")).unwrap();
    fs::write(game_dir.join("saves/world/level.dat"), b"player-save").unwrap();
    fs::write(game_dir.join("mods/obsolete.jar"), b"old-mod").unwrap();
    fs::write(game_dir.join("mods/custom.jar"), b"custom-mod").unwrap();

    let mod_bytes = b"fabric-mod-jar-bytes".to_vec();
    let mod_hash = sha256_hex(&mod_bytes);
    let seed_bytes = b"version:4903\n".to_vec();
    let seed_hash = sha256_hex(&seed_bytes);
    let cfg_bytes = b"{\n  \"enabled\": true\n}\n".to_vec();
    let cfg_hash = sha256_hex(&cfg_bytes);

    let m_c = mod_bytes.clone();
    let s_c = seed_bytes.clone();
    let c_c = cfg_bytes.clone();
    let (base_url, server) = spawn_mock_http(move |path| match path.as_str() {
        "/blobs/mod" => (200, m_c.clone()),
        "/blobs/seed" => (200, s_c.clone()),
        "/blobs/cfg" => (200, c_c.clone()),
        _ => (404, Vec::new()),
    })
    .await;

    let release = ReleaseDescriptor {
        minecraft: "26.2".to_string(),
        loader: LoaderSpec {
            loader_type: "fabric".to_string(),
            version: "0.20.1".to_string(),
        },
        schema_version: 1,
        pack: "Lampas 2".to_string(),
        version: "2.6.92".to_string(),
        minimum_launcher_version: "1.9.0".to_string(),
        protocol: 3,
        git_commit: None,
        created: "2026-12-15T00:00:00.000Z".to_string(),
        client_manifest: "/api/v1/releases/2.6.92/client-manifest".to_string(),
        server_manifest: "/api/v1/releases/2.6.92/server-manifest".to_string(),
        total_mods: Some(1),
        total_files: Some(3),
        launch: None,
        sync_generation: Some("gen-1".to_string()),
    };

    let manifest = ClientManifest {
        schema_version: Some(2),
        protocol: None,
        pack: "Lampas 2".to_string(),
        version: "2.6.92".to_string(),
        minecraft: Some("26.2".to_string()),
        loader: Some(release.loader.clone()),
        files: vec![
            ManifestFileEntry {
                path: "mods/core.jar".to_string(),
                hashes: ManifestFileHashes {
                    sha256: mod_hash.clone(),
                    sha1: None,
                },
                size: mod_bytes.len() as u64,
                download: ManifestDownloadInfo {
                    url: "/blobs/mod".to_string(),
                    provider: Some("lampas".to_string()),
                },
                policy: "MANAGED".to_string(),
                side: None,
            },
            ManifestFileEntry {
                path: "options.txt".to_string(),
                hashes: ManifestFileHashes {
                    sha256: seed_hash,
                    sha1: None,
                },
                size: seed_bytes.len() as u64,
                download: ManifestDownloadInfo {
                    url: "/blobs/seed".to_string(),
                    provider: Some("lampas".to_string()),
                },
                policy: "PRESERVE".to_string(),
                side: None,
            },
            ManifestFileEntry {
                path: "config/core.json".to_string(),
                hashes: ManifestFileHashes {
                    sha256: cfg_hash,
                    sha1: None,
                },
                size: cfg_bytes.len() as u64,
                download: ManifestDownloadInfo {
                    url: "/blobs/cfg".to_string(),
                    provider: Some("lampas".to_string()),
                },
                policy: "PRESERVE".to_string(),
                side: None,
            },
        ],
        mods: vec![ManifestModEntry {
            id: "core-mod".to_string(),
            name: Some("Core Mod".to_string()),
            filename: Some("core.jar".to_string()),
            description: Some("Essential gameplay mod".to_string()),
            side: None,
            categories: None,
            kind: None,
            optional: Some(false),
            size: Some(mod_bytes.len() as u64),
            icon_url: None,
            source_url: None,
        }],
        config_patches: vec![ConfigPatch {
            id: "patch-core".to_string(),
            revision: 1,
            path: "config/core.json".to_string(),
            adapter: "json".to_string(),
            mode: ConfigPatchMode::Enforce,
            missing_file: MissingFilePolicy::Defer,
            mod_id: None,
            operations: vec![ConfigOperation::Set {
                path: vec![PathSegment::Key("patched".to_string())],
                value: serde_json::json!(true),
            }],
        }],
    };

    let mut custom_mods = HashSet::new();
    custom_mods.insert("custom.jar".to_string());
    let disabled = HashSet::new();
    let client = reqwest::Client::new();

    let recorded_statuses = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded_c = Arc::clone(&recorded_statuses);
    let res = LauncherSync::sync_pack(
        &client,
        SyncOptions {
            game_dir: &game_dir,
            release: &release,
            manifest: &manifest,
            base_url: &base_url,
            full_repair: false,
            disabled_mod_ids: &disabled,
            custom_mod_filenames: &custom_mods,
            custom_shader_packs: Vec::new(),
            custom_resource_packs: Vec::new(),
            defer_clear_integrity_hold: false,
            progress_cb: Some(Arc::new(move |p| {
                recorded_c.lock().unwrap().push(p.status);
            })),
        },
    )
    .await
    .unwrap();
    assert!(res.success);
    {
        let statuses = recorded_statuses.lock().unwrap();
        assert!(
            statuses.contains(&lampas_launcher_core::types::SyncStatus::Downloading),
            "expected Downloading progress callbacks, got {statuses:?}"
        );
        assert!(
            statuses.contains(&lampas_launcher_core::types::SyncStatus::Staging),
            "expected Staging progress callbacks, got {statuses:?}"
        );
    }
    assert!(game_dir.join("mods/core.jar").exists());
    assert!(!game_dir.join("mods/obsolete.jar").exists());
    assert!(game_dir.join("mods/custom.jar").exists());
    assert!(game_dir.join("saves/world/level.dat").exists());
    assert!(game_dir.join("options.txt").exists());
    assert!(
        fs::read_to_string(game_dir.join("config/core.json"))
            .unwrap()
            .contains("\"patched\": true")
    );

    // Verify options.txt is omitted from installation.json.files
    let state: InstallationState = serde_json::from_str(
        &fs::read_to_string(game_dir.join(".lampas/installation.json")).unwrap(),
    )
    .unwrap();
    assert!(!state.files.contains_key("options.txt"));
    assert!(state.files.contains_key("mods/core.jar"));

    // Integrity block prevents fast sync, cleared by full_repair
    SyncSafety::record_block(&game_dir, SyncBlockReason::Integrity, "test", "now").unwrap();
    assert!(
        LauncherSync::sync_pack(
            &client,
            SyncOptions {
                game_dir: &game_dir,
                release: &release,
                manifest: &manifest,
                base_url: &base_url,
                full_repair: false,
                disabled_mod_ids: &disabled,
                custom_mod_filenames: &custom_mods,
                custom_shader_packs: Vec::new(),
                custom_resource_packs: Vec::new(),
                defer_clear_integrity_hold: false,
                progress_cb: None,
            },
        )
        .await
        .is_err()
    );
    assert!(
        LauncherSync::sync_pack(
            &client,
            SyncOptions {
                game_dir: &game_dir,
                release: &release,
                manifest: &manifest,
                base_url: &base_url,
                full_repair: true,
                disabled_mod_ids: &disabled,
                custom_mod_filenames: &custom_mods,
                custom_shader_packs: Vec::new(),
                custom_resource_packs: Vec::new(),
                defer_clear_integrity_hold: false,
                progress_cb: None,
            },
        )
        .await
        .is_ok()
    );
    assert!(!SyncSafety::has_integrity_block(&game_dir));

    let catalog = build_mod_catalog(&manifest, &disabled, &[]);
    assert_eq!(search_mod_catalog(&catalog, "essential").len(), 1);
    assert_eq!(search_mod_catalog(&catalog, "nonexistent").len(), 0);

    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn directory_move_cross_drive_and_recovery_cases() {
    let root = temp_dir("move");
    let user_data = root.join("userData");
    let source = root.join("src-game");
    let target = root.join("dst-game");
    fs::create_dir_all(&user_data).unwrap();
    fs::create_dir_all(source.join(".lampas")).unwrap();
    fs::create_dir_all(source.join("empty-folder")).unwrap();
    fs::write(source.join(".lampas/installation.json"), b"{}").unwrap();
    fs::write(source.join("mods.txt"), b"hello-move").unwrap();

    // Store build validation blocks APPDATA
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let app_target = PathBuf::from(appdata).join(".minecraft-lampas-test");
        let v = GameDirectoryManager::validate_target(&app_target, Some(&source), true);
        assert!(!v.valid);
    }

    // 6-phase cross-drive move
    let res = GameDirectoryManager::move_game_directory(&user_data, &source, &target, true, None)
        .await
        .unwrap();
    assert!(res.success);
    assert!(!source.exists());
    assert!(target.join(".lampas/installation.json").exists());
    assert!(target.join("empty-folder").is_dir());
    assert!(!GameDirectoryManager::journal_path(&user_data).exists());

    // Recovery: corrupt journal -> quarantined + recovery-hold.json
    fs::write(
        GameDirectoryManager::journal_path(&user_data),
        b"{broken-json",
    )
    .unwrap();
    assert!(GameDirectoryManager::recover_interrupted_move(&user_data).is_err());
    assert!(GameDirectoryManager::recovery_hold_path(&user_data).exists());
    assert!(!GameDirectoryManager::journal_path(&user_data).exists());

    // Clear hold and test copying-phase recovery cleans staging
    fs::remove_file(GameDirectoryManager::recovery_hold_path(&user_data)).unwrap();
    let staging = root.join(".lampas-moving-crash");
    fs::create_dir_all(&staging).unwrap();
    fs::write(
        staging.join(".lampas_staging_marker.json"),
        serde_json::to_vec(&serde_json::json!({
            "version": 2,
            "operationId": "op-1",
            "source": target.to_string_lossy(),
            "target": root.join("never-promoted").to_string_lossy(),
        }))
        .unwrap(),
    )
    .unwrap();
    let journal = DirectoryMoveJournal {
        version: Some(2),
        operation_id: "op-1".to_string(),
        source: target.to_string_lossy().to_string(),
        target: root.join("never-promoted").to_string_lossy().to_string(),
        staging: Some(staging.to_string_lossy().to_string()),
        phase: JournalPhase::Copying,
        staging_verified: false,
        started_at: "2026-12-15T00:00:00.000Z".to_string(),
    };
    fs::write(
        GameDirectoryManager::journal_path(&user_data),
        serde_json::to_vec(&journal).unwrap(),
    )
    .unwrap();
    let recovered = GameDirectoryManager::recover_interrupted_move(&user_data)
        .unwrap()
        .unwrap();
    assert_eq!(recovered, target.to_string_lossy().to_string());
    assert!(!staging.exists());

    // Game files removal preserves preexisting entries and non-launcher entries in user-picked folders
    fs::write(target.join("user-note.txt"), b"keep-me").unwrap();
    let rem = remove_game_files(&target, &["user-note.txt".to_string()]).unwrap();
    assert!(!rem.folder_removed);
    assert_eq!(rem.leftover_entries, 3);
    assert!(target.join("user-note.txt").exists());
    assert!(target.join("empty-folder").exists());
    assert!(target.join("mods.txt").exists());
    assert!(!target.join(".lampas").exists());

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn sync_pack_reconciles_required_resource_packs_into_options_txt_and_state() {
    use lampas_launcher_core::mc_runtime::read_selected_resource_packs;
    use lampas_launcher_core::types::{ReleaseLaunchConfig, RequiredResourcePack};

    let root = temp_dir("sync-req-rp");
    let game_dir = root.join("game");
    fs::create_dir_all(&game_dir).unwrap();

    let rp1_bytes = b"PK-better-leaves-zip-payload".to_vec();
    let rp1_hash = sha256_hex(&rp1_bytes);
    let rp2_bytes = b"PK-vocal-villagers-zip-payload".to_vec();
    let rp2_hash = sha256_hex(&rp2_bytes);
    let options_seed = b"version:4903\nresourcePacks:[\"vanilla\",\"punchy:punchy\"]\n".to_vec();
    let options_hash = sha256_hex(&options_seed);

    let r1_c = rp1_bytes.clone();
    let r2_c = rp2_bytes.clone();
    let opt_c = options_seed.clone();
    let (base_url, server) = spawn_mock_http(move |path| match path.as_str() {
        "/blobs/rp1" => (200, r1_c.clone()),
        "/blobs/rp2" => (200, r2_c.clone()),
        "/blobs/options" => (200, opt_c.clone()),
        _ => (404, Vec::new()),
    })
    .await;

    let rp1 = RequiredResourcePack {
        id: "better-leaves".to_string(),
        filename: "Better-Leaves-9.6.zip".to_string(),
        path: "resourcepacks/Better-Leaves-9.6.zip".to_string(),
        sha256: rp1_hash.clone(),
        sha1: None,
    };
    let rp2 = RequiredResourcePack {
        id: "vvi".to_string(),
        filename: "§a§lVocal Villagers §r§71.5.zip".to_string(),
        path: "resourcepacks/§a§lVocal Villagers §r§71.5.zip".to_string(),
        sha256: rp2_hash.clone(),
        sha1: None,
    };

    let mut release = ReleaseDescriptor {
        minecraft: "26.2".to_string(),
        loader: LoaderSpec {
            loader_type: "fabric".to_string(),
            version: "0.20.1".to_string(),
        },
        schema_version: 1,
        pack: "Lampas 2".to_string(),
        version: "2.7.13".to_string(),
        minimum_launcher_version: "1.9.0".to_string(),
        protocol: 3,
        git_commit: None,
        created: "2026-12-15T00:00:00.000Z".to_string(),
        client_manifest: "/api/v1/releases/2.7.13/client-manifest".to_string(),
        server_manifest: "/api/v1/releases/2.7.13/server-manifest".to_string(),
        total_mods: Some(0),
        total_files: Some(3),
        sync_generation: None,
        launch: Some(ReleaseLaunchConfig {
            auto_connect: Some(true),
            server: Some("play.lampas.town:25576".to_string()),
            required_resource_packs: Some(vec![rp1.clone(), rp2.clone()]),
        }),
    };

    let manifest = ClientManifest {
        schema_version: Some(2),
        protocol: None,
        pack: "Lampas 2".to_string(),
        version: "2.7.13".to_string(),
        minecraft: Some("26.2".to_string()),
        loader: None,
        mods: vec![],
        files: vec![
            ManifestFileEntry {
                path: rp1.path.clone(),
                hashes: ManifestFileHashes {
                    sha256: rp1_hash.clone(),
                    sha1: None,
                },
                size: rp1_bytes.len() as u64,
                policy: "MANAGED".to_string(),
                side: None,
                download: ManifestDownloadInfo {
                    url: "/blobs/rp1".to_string(),
                    provider: Some("lampas".to_string()),
                },
            },
            ManifestFileEntry {
                path: rp2.path.clone(),
                hashes: ManifestFileHashes {
                    sha256: rp2_hash.clone(),
                    sha1: None,
                },
                size: rp2_bytes.len() as u64,
                policy: "MANAGED".to_string(),
                side: None,
                download: ManifestDownloadInfo {
                    url: "/blobs/rp2".to_string(),
                    provider: Some("lampas".to_string()),
                },
            },
            ManifestFileEntry {
                path: "options.txt".to_string(),
                hashes: ManifestFileHashes {
                    sha256: options_hash,
                    sha1: None,
                },
                size: options_seed.len() as u64,
                policy: "PRESERVE".to_string(),
                side: None,
                download: ManifestDownloadInfo {
                    url: "/blobs/options".to_string(),
                    provider: Some("lampas".to_string()),
                },
            },
        ],
        config_patches: vec![],
    };

    let custom_mods = HashSet::new();
    let disabled = HashSet::new();
    let client = reqwest::Client::new();

    LauncherSync::sync_pack(
        &client,
        SyncOptions {
            game_dir: &game_dir,
            release: &release,
            manifest: &manifest,
            base_url: &base_url,
            full_repair: false,
            disabled_mod_ids: &disabled,
            custom_mod_filenames: &custom_mods,
            custom_shader_packs: Vec::new(),
            custom_resource_packs: Vec::new(),
            defer_clear_integrity_hold: false,
            progress_cb: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(
        read_selected_resource_packs(&game_dir).unwrap(),
        Some(vec![
            "vanilla".to_string(),
            "punchy:punchy".to_string(),
            "file/Better-Leaves-9.6.zip".to_string(),
            "file/§a§lVocal Villagers §r§71.5.zip".to_string(),
        ])
    );

    let state: InstallationState = serde_json::from_str(
        &fs::read_to_string(game_dir.join(".lampas/installation.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        state.managed_resource_packs,
        Some(vec![
            "Better-Leaves-9.6.zip".to_string(),
            "§a§lVocal Villagers §r§71.5.zip".to_string(),
        ])
    );

    // Second sync removing Better-Leaves removes only the old managed entry while keeping user + remaining pack
    release.launch = Some(ReleaseLaunchConfig {
        auto_connect: Some(true),
        server: Some("play.lampas.town:25576".to_string()),
        required_resource_packs: Some(vec![rp2.clone()]),
    });
    LauncherSync::sync_pack(
        &client,
        SyncOptions {
            game_dir: &game_dir,
            release: &release,
            manifest: &manifest,
            base_url: &base_url,
            full_repair: false,
            disabled_mod_ids: &disabled,
            custom_mod_filenames: &custom_mods,
            custom_shader_packs: Vec::new(),
            custom_resource_packs: Vec::new(),
            defer_clear_integrity_hold: false,
            progress_cb: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(
        read_selected_resource_packs(&game_dir).unwrap(),
        Some(vec![
            "vanilla".to_string(),
            "punchy:punchy".to_string(),
            "file/§a§lVocal Villagers §r§71.5.zip".to_string(),
        ])
    );

    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn remove_game_files_cleans_fabric_data_and_minecraft_entries_while_keeping_custom_files() {
    use lampas_launcher_core::sync_storage::remove_game_files_for_folder;

    // 1. Custom folder with empty preexisting_entries: preserves unrelated user files, removes Fabric `data/`
    let root = temp_dir("remove-fabric-data");
    let custom_dir = root.join("custom");
    fs::create_dir_all(custom_dir.join(".lampas")).unwrap();
    fs::write(custom_dir.join(".lampas/installation.json"), b"{}").unwrap();
    fs::create_dir_all(custom_dir.join("data")).unwrap();
    fs::write(
        custom_dir.join("data/fabric_default_resource_packs.json"),
        br#"{"values":["continuity:default"]}"#,
    )
    .unwrap();
    fs::create_dir_all(custom_dir.join(".fabric/remappedJars")).unwrap();
    fs::create_dir_all(custom_dir.join("downloads")).unwrap();
    fs::write(custom_dir.join("downloads/temp.bin"), b"1").unwrap();
    fs::create_dir_all(custom_dir.join("mods")).unwrap();
    fs::write(custom_dir.join("mods/mod.jar"), b"jar").unwrap();
    fs::write(custom_dir.join("options.txt"), b"version:4903\n").unwrap();
    fs::write(custom_dir.join("options.txt.lampas-backup"), b"bak").unwrap();
    fs::write(custom_dir.join("servers.dat_old"), b"old").unwrap();
    fs::write(custom_dir.join("my-unrelated-file.txt"), b"keep").unwrap();

    let rem = remove_game_files(&custom_dir, &[]).unwrap();
    assert!(!rem.folder_removed);
    assert_eq!(rem.leftover_entries, 1);
    assert!(!custom_dir.join("data").exists());
    assert!(!custom_dir.join(".fabric").exists());
    assert!(!custom_dir.join("downloads").exists());
    assert!(!custom_dir.join("mods").exists());
    assert!(!custom_dir.join("options.txt").exists());
    assert!(!custom_dir.join("options.txt.lampas-backup").exists());
    assert!(!custom_dir.join("servers.dat_old").exists());
    assert!(!custom_dir.join(".lampas").exists());
    assert!(custom_dir.join("my-unrelated-file.txt").exists());

    // 2. Custom folder with non-empty preexisting_entries keeps both preexisting and unknown entries
    let custom_pre = root.join("custom-pre");
    fs::create_dir_all(custom_pre.join(".lampas")).unwrap();
    fs::create_dir_all(custom_pre.join("data")).unwrap();
    fs::write(
        custom_pre.join("data/fabric_default_resource_packs.json"),
        br#"{"values":[]}"#,
    )
    .unwrap();
    fs::write(custom_pre.join("user-note.txt"), b"keep1").unwrap();
    fs::write(custom_pre.join("other-file.txt"), b"keep2").unwrap();
    let rem_pre = remove_game_files(&custom_pre, &["user-note.txt".to_string()]).unwrap();
    assert!(!rem_pre.folder_removed);
    assert_eq!(rem_pre.leftover_entries, 2);
    assert!(!custom_pre.join("data").exists());
    assert!(!custom_pre.join(".lampas").exists());
    assert!(custom_pre.join("user-note.txt").exists());
    assert!(custom_pre.join("other-file.txt").exists());

    // 3. Default folder deletes everything and removes the folder itself
    let default_dir = root.join("default-folder");
    fs::create_dir_all(default_dir.join(".lampas")).unwrap();
    fs::create_dir_all(default_dir.join("data")).unwrap();
    fs::write(
        default_dir.join("data/fabric_default_resource_packs.json"),
        br#"{"values":[]}"#,
    )
    .unwrap();
    fs::write(default_dir.join("custom-extra.txt"), b"remove-me").unwrap();
    let rem_def = remove_game_files_for_folder(&default_dir, true, &[]).unwrap();
    assert!(rem_def.folder_removed);
    assert!(!default_dir.exists());

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn sync_pack_clears_stale_fabric_default_pack_tracker_only_when_options_lacks_resource_packs()
{
    use lampas_launcher_core::mc_runtime::{
        read_selected_resource_packs, reconcile_required_resource_packs,
    };
    use lampas_launcher_core::types::{ReleaseLaunchConfig, RequiredResourcePack};

    let root = temp_dir("fabric-tracker-reset");
    let game_dir = root.join("game");
    fs::create_dir_all(game_dir.join("data")).unwrap();

    let rp_bytes = b"PK-better-leaves-zip-payload".to_vec();
    let rp_hash = sha256_hex(&rp_bytes);
    // Minimal seed without `resourcePacks:` line (same shape as pack/client/options.txt)
    let options_seed = b"version:4903\nonboardAccessibility:false\n".to_vec();
    let options_hash = sha256_hex(&options_seed);

    let rp_c = rp_bytes.clone();
    let opt_c = options_seed.clone();
    let (base_url, server) = spawn_mock_http(move |path| match path.as_str() {
        "/blobs/rp" => (200, rp_c.clone()),
        "/blobs/options" => (200, opt_c.clone()),
        _ => (404, Vec::new()),
    })
    .await;

    let rp = RequiredResourcePack {
        id: "better-leaves".to_string(),
        filename: "Better-Leaves-9.6.zip".to_string(),
        path: "resourcepacks/Better-Leaves-9.6.zip".to_string(),
        sha256: rp_hash.clone(),
        sha1: None,
    };
    let release = ReleaseDescriptor {
        minecraft: "26.2".to_string(),
        loader: LoaderSpec {
            loader_type: "fabric".to_string(),
            version: "0.20.1".to_string(),
        },
        schema_version: 1,
        pack: "Lampas 2".to_string(),
        version: "2.7.13".to_string(),
        minimum_launcher_version: "1.9.0".to_string(),
        protocol: 3,
        git_commit: None,
        created: "2026-12-15T00:00:00.000Z".to_string(),
        client_manifest: "/api/v1/releases/2.7.13/client-manifest".to_string(),
        server_manifest: "/api/v1/releases/2.7.13/server-manifest".to_string(),
        total_mods: Some(0),
        total_files: Some(2),
        sync_generation: None,
        launch: Some(ReleaseLaunchConfig {
            auto_connect: Some(true),
            server: Some("play.lampas.town:25576".to_string()),
            required_resource_packs: Some(vec![rp.clone()]),
        }),
    };
    let manifest = ClientManifest {
        schema_version: Some(2),
        protocol: None,
        pack: "Lampas 2".to_string(),
        version: "2.7.13".to_string(),
        minecraft: Some("26.2".to_string()),
        loader: None,
        mods: vec![],
        files: vec![
            ManifestFileEntry {
                path: rp.path.clone(),
                hashes: ManifestFileHashes {
                    sha256: rp_hash,
                    sha1: None,
                },
                size: rp_bytes.len() as u64,
                policy: "MANAGED".to_string(),
                side: None,
                download: ManifestDownloadInfo {
                    url: "/blobs/rp".to_string(),
                    provider: Some("lampas".to_string()),
                },
            },
            ManifestFileEntry {
                path: "options.txt".to_string(),
                hashes: ManifestFileHashes {
                    sha256: options_hash,
                    sha1: None,
                },
                size: options_seed.len() as u64,
                policy: "PRESERVE".to_string(),
                side: None,
                download: ManifestDownloadInfo {
                    url: "/blobs/options".to_string(),
                    provider: Some("lampas".to_string()),
                },
            },
        ],
        config_patches: vec![],
    };

    // Case 1: Fresh/reset options.txt seed (no `resourcePacks:` line) + stale tracker -> cleared
    let tracker_json = game_dir.join("data/fabric_default_resource_packs.json");
    let tracker_dat = game_dir.join("data/fabricDefaultResourcePacks.dat");
    fs::write(
        &tracker_json,
        br#"{"values":["continuity:default","punchy:punchy"]}"#,
    )
    .unwrap();
    fs::write(&tracker_dat, b"legacy").unwrap();

    let custom_mods = HashSet::new();
    let disabled = HashSet::new();
    let client = reqwest::Client::new();

    LauncherSync::sync_pack(
        &client,
        SyncOptions {
            game_dir: &game_dir,
            release: &release,
            manifest: &manifest,
            base_url: &base_url,
            full_repair: false,
            disabled_mod_ids: &disabled,
            custom_mod_filenames: &custom_mods,
            custom_shader_packs: Vec::new(),
            custom_resource_packs: Vec::new(),
            defer_clear_integrity_hold: false,
            progress_cb: None,
        },
    )
    .await
    .unwrap();

    assert!(
        !tracker_json.exists(),
        "stale fabric_default_resource_packs.json should be cleared when options.txt lacked resourcePacks:"
    );
    assert!(
        !tracker_dat.exists(),
        "stale fabricDefaultResourcePacks.dat should be cleared when options.txt lacked resourcePacks:"
    );
    assert_eq!(
        read_selected_resource_packs(&game_dir).unwrap(),
        Some(vec![
            "vanilla".to_string(),
            "file/Better-Leaves-9.6.zip".to_string(),
        ])
    );

    // Case 2: Subsequent sync where options.txt already has valid `resourcePacks:` -> tracker preserved
    fs::write(
        &tracker_json,
        br#"{"values":["continuity:default","punchy:punchy"]}"#,
    )
    .unwrap();
    LauncherSync::sync_pack(
        &client,
        SyncOptions {
            game_dir: &game_dir,
            release: &release,
            manifest: &manifest,
            base_url: &base_url,
            full_repair: false,
            disabled_mod_ids: &disabled,
            custom_mod_filenames: &custom_mods,
            custom_shader_packs: Vec::new(),
            custom_resource_packs: Vec::new(),
            defer_clear_integrity_hold: false,
            progress_cb: None,
        },
    )
    .await
    .unwrap();
    assert!(
        tracker_json.exists(),
        "fabric_default_resource_packs.json must be preserved when options.txt already has resourcePacks:"
    );

    // Case 3: Malformed `resourcePacks:` reconstruction -> backup written, line reconstructed, tracker cleared
    fs::write(
        game_dir.join("options.txt"),
        "version:4903\nresourcePacks:[MALFORMED{{\n",
    )
    .unwrap();
    reconcile_required_resource_packs(&game_dir, &[rp], &[])
        .await
        .unwrap();
    assert!(game_dir.join("options.txt.lampas-backup").exists());
    assert!(!tracker_json.exists());
    assert_eq!(
        read_selected_resource_packs(&game_dir).unwrap(),
        Some(vec![
            "vanilla".to_string(),
            "file/Better-Leaves-9.6.zip".to_string(),
        ])
    );

    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn cross_drive_move_streams_ordered_progress_phases() {
    use lampas_launcher_core::sync_storage::GameDirectoryManager;
    use lampas_launcher_core::types::{DirectoryMovePhase, DirectoryMoveProgress};

    let root = temp_dir("move-progress");
    let user_data = root.join("userData");
    let source = root.join("src-game");
    let target = root.join("dst-game");
    fs::create_dir_all(&user_data).unwrap();
    fs::create_dir_all(source.join("mods")).unwrap();
    fs::write(source.join("mods/a.jar"), b"mod-a-bytes").unwrap();
    fs::write(source.join("mods/b.jar"), b"mod-b-bytes").unwrap();

    let events: Arc<std::sync::Mutex<Vec<DirectoryMoveProgress>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let events_cb = Arc::clone(&events);
    let cb = move |p: DirectoryMoveProgress| {
        events_cb.lock().unwrap().push(p);
    };

    let res =
        GameDirectoryManager::move_game_directory(&user_data, &source, &target, true, Some(&cb))
            .await
            .unwrap();
    assert!(res.success);

    let recorded = events.lock().unwrap();
    assert!(
        recorded.len() >= 6,
        "expected Preparing, Moving, Verifying, Cleaning, Complete updates, got {}",
        recorded.len()
    );
    assert_eq!(
        recorded.first().unwrap().phase,
        DirectoryMovePhase::Preparing
    );
    assert_eq!(recorded.last().unwrap().phase, DirectoryMovePhase::Complete);
    assert_eq!(recorded.last().unwrap().percent, 100.0);

    let phases: Vec<DirectoryMovePhase> = recorded.iter().map(|e| e.phase).collect();
    assert!(phases.contains(&DirectoryMovePhase::Preparing));
    assert!(phases.contains(&DirectoryMovePhase::Moving));
    assert!(phases.contains(&DirectoryMovePhase::Verifying));
    assert!(phases.contains(&DirectoryMovePhase::Cleaning));
    assert!(phases.contains(&DirectoryMovePhase::Complete));
    assert!(
        recorded
            .iter()
            .any(|e| e.phase == DirectoryMovePhase::Moving && e.current_file.is_some()),
        "expected current_file during Moving phase"
    );

    let mut prev_pct = -1.0f64;
    for ev in recorded.iter() {
        assert!(
            ev.percent >= prev_pct,
            "percent must be monotonic: {} < {}",
            ev.percent,
            prev_pct
        );
        prev_pct = ev.percent;
    }

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn sync_pack_omits_and_removes_disabled_optional_client_mods() {
    use lampas_launcher_core::types::ModSide;

    let root = temp_dir("sync-disabled-opt");
    let game_dir = root.join("game");
    fs::create_dir_all(&game_dir).unwrap();

    let core_bytes = b"core-mod-jar".to_vec();
    let core_hash = sha256_hex(&core_bytes);
    let opt_bytes = b"opt-client-mod-jar".to_vec();
    let opt_hash = sha256_hex(&opt_bytes);

    let core_c = core_bytes.clone();
    let opt_c = opt_bytes.clone();
    let (base_url, server) = spawn_mock_http(move |path| match path.as_str() {
        "/blobs/core" => (200, core_c.clone()),
        "/blobs/opt" => (200, opt_c.clone()),
        _ => (404, Vec::new()),
    })
    .await;

    let release = ReleaseDescriptor {
        minecraft: "26.2".to_string(),
        loader: LoaderSpec {
            loader_type: "fabric".to_string(),
            version: "0.20.1".to_string(),
        },
        schema_version: 1,
        pack: "Lampas 2".to_string(),
        version: "2.8.0".to_string(),
        minimum_launcher_version: "1.9.0".to_string(),
        protocol: 3,
        git_commit: None,
        created: "2026-12-15T00:00:00.000Z".to_string(),
        client_manifest: "/api/v1/releases/2.8.0/client-manifest".to_string(),
        server_manifest: "/api/v1/releases/2.8.0/server-manifest".to_string(),
        total_mods: Some(2),
        total_files: Some(2),
        launch: None,
        sync_generation: None,
    };

    let manifest = ClientManifest {
        schema_version: Some(2),
        protocol: Some(3),
        pack: "Lampas 2".to_string(),
        version: "2.8.0".to_string(),
        minecraft: Some("26.2".to_string()),
        loader: Some(release.loader.clone()),
        files: vec![
            ManifestFileEntry {
                path: "mods/core.jar".to_string(),
                hashes: ManifestFileHashes {
                    sha256: core_hash,
                    sha1: None,
                },
                size: core_bytes.len() as u64,
                download: ManifestDownloadInfo {
                    url: "/blobs/core".to_string(),
                    provider: Some("lampas".to_string()),
                },
                policy: "MANAGED".to_string(),
                side: None,
            },
            ManifestFileEntry {
                path: "mods/opt-client.jar".to_string(),
                hashes: ManifestFileHashes {
                    sha256: opt_hash,
                    sha1: None,
                },
                size: opt_bytes.len() as u64,
                download: ManifestDownloadInfo {
                    url: "/blobs/opt".to_string(),
                    provider: Some("lampas".to_string()),
                },
                policy: "MANAGED".to_string(),
                side: None,
            },
        ],
        mods: vec![
            ManifestModEntry {
                id: "core-mod".to_string(),
                name: Some("Core Mod".to_string()),
                filename: Some("core.jar".to_string()),
                description: None,
                side: Some(ModSide::Both),
                categories: None,
                kind: None,
                optional: Some(false),
                size: Some(core_bytes.len() as u64),
                icon_url: None,
                source_url: None,
            },
            ManifestModEntry {
                id: "opt-client-mod".to_string(),
                name: Some("Optional Client Mod".to_string()),
                filename: Some("opt-client.jar".to_string()),
                description: None,
                side: Some(ModSide::Client),
                categories: None,
                kind: None,
                optional: Some(true),
                size: Some(opt_bytes.len() as u64),
                icon_url: None,
                source_url: None,
            },
        ],
        config_patches: vec![],
    };

    let custom_mods = HashSet::new();
    let mut disabled = HashSet::new();
    let client = reqwest::Client::new();

    // First sync: both installed
    LauncherSync::sync_pack(
        &client,
        SyncOptions {
            game_dir: &game_dir,
            release: &release,
            manifest: &manifest,
            base_url: &base_url,
            full_repair: false,
            disabled_mod_ids: &disabled,
            custom_mod_filenames: &custom_mods,
            custom_shader_packs: Vec::new(),
            custom_resource_packs: Vec::new(),
            defer_clear_integrity_hold: false,
            progress_cb: None,
        },
    )
    .await
    .unwrap();
    assert!(game_dir.join("mods/core.jar").exists());
    assert!(game_dir.join("mods/opt-client.jar").exists());

    // Second sync: disable optional client mod + try disabling required core-mod (ignored)
    disabled.insert("opt-client-mod".to_string());
    disabled.insert("core-mod".to_string());
    LauncherSync::sync_pack(
        &client,
        SyncOptions {
            game_dir: &game_dir,
            release: &release,
            manifest: &manifest,
            base_url: &base_url,
            full_repair: false,
            disabled_mod_ids: &disabled,
            custom_mod_filenames: &custom_mods,
            custom_shader_packs: Vec::new(),
            custom_resource_packs: Vec::new(),
            defer_clear_integrity_hold: false,
            progress_cb: None,
        },
    )
    .await
    .unwrap();
    assert!(game_dir.join("mods/core.jar").exists());
    assert!(!game_dir.join("mods/opt-client.jar").exists());

    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn sync_pack_preserves_custom_shader_and_resource_packs_during_obsolete_cleanup() {
    use lampas_launcher_core::types::InstalledFileEntry;
    use std::collections::BTreeMap;

    let root = temp_dir("sync-custom-packs");
    let game_dir = root.join("game");
    fs::create_dir_all(game_dir.join(".lampas")).unwrap();
    fs::create_dir_all(game_dir.join("shaderpacks")).unwrap();
    fs::create_dir_all(game_dir.join("resourcepacks")).unwrap();

    fs::write(game_dir.join("shaderpacks/CustomShader.zip"), b"shader").unwrap();
    fs::write(game_dir.join("resourcepacks/CustomRP.zip"), b"rp").unwrap();
    fs::write(game_dir.join("shaderpacks/OldOfficialShader.zip"), b"old").unwrap();

    // Seed previous installation state where all three were recorded as MANAGED
    let mut prev_files = BTreeMap::new();
    for rel in [
        "shaderpacks/CustomShader.zip",
        "resourcepacks/CustomRP.zip",
        "shaderpacks/OldOfficialShader.zip",
    ] {
        prev_files.insert(
            rel.to_string(),
            InstalledFileEntry {
                sha256: "00".repeat(32),
                size: 3,
                policy: "MANAGED".to_string(),
                mtime_ms: None,
                verified_at: None,
            },
        );
    }
    let prev_state = InstallationState {
        pack: "Lampas 2".to_string(),
        version: "2.7.0".to_string(),
        installed_at: "2026-12-15T00:00:00.000Z".to_string(),
        sync_generation: None,
        release_version: Some("2.7.0".to_string()),
        managed_resource_packs: None,
        applied_config_patches: None,
        files: prev_files,
        extra: BTreeMap::new(),
    };
    fs::write(
        game_dir.join(".lampas/installation.json"),
        serde_json::to_vec(&prev_state).unwrap(),
    )
    .unwrap();

    let (base_url, server) = spawn_mock_http(|_| (404, Vec::new())).await;
    let release = ReleaseDescriptor {
        minecraft: "26.2".to_string(),
        loader: LoaderSpec {
            loader_type: "fabric".to_string(),
            version: "0.20.1".to_string(),
        },
        schema_version: 1,
        pack: "Lampas 2".to_string(),
        version: "2.8.0".to_string(),
        minimum_launcher_version: "1.9.0".to_string(),
        protocol: 3,
        git_commit: None,
        created: "2026-12-15T00:00:00.000Z".to_string(),
        client_manifest: "/api/v1/releases/2.8.0/client-manifest".to_string(),
        server_manifest: "/api/v1/releases/2.8.0/server-manifest".to_string(),
        total_mods: Some(0),
        total_files: Some(0),
        launch: None,
        sync_generation: None,
    };
    let manifest = ClientManifest {
        schema_version: Some(2),
        protocol: None,
        pack: "Lampas 2".to_string(),
        version: "2.8.0".to_string(),
        minecraft: Some("26.2".to_string()),
        loader: None,
        files: vec![],
        mods: vec![],
        config_patches: vec![],
    };

    let custom_mods = HashSet::new();
    let disabled = HashSet::new();
    let client = reqwest::Client::new();

    LauncherSync::sync_pack(
        &client,
        SyncOptions {
            game_dir: &game_dir,
            release: &release,
            manifest: &manifest,
            base_url: &base_url,
            full_repair: false,
            disabled_mod_ids: &disabled,
            custom_mod_filenames: &custom_mods,
            custom_shader_packs: vec!["CustomShader.zip".to_string()],
            custom_resource_packs: vec!["CustomRP.zip".to_string()],
            defer_clear_integrity_hold: false,
            progress_cb: None,
        },
    )
    .await
    .unwrap();

    assert!(game_dir.join("shaderpacks/CustomShader.zip").exists());
    assert!(game_dir.join("resourcepacks/CustomRP.zip").exists());
    assert!(!game_dir.join("shaderpacks/OldOfficialShader.zip").exists());

    server.abort();
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn directory_move_succeeds_cleanly_when_source_does_not_exist() {
    let root = temp_dir("move-missing-source");
    let user_data = root.join("userData");
    let source = root.join("missing-src-game");
    let target = root.join("new-dst-game");
    fs::create_dir_all(&user_data).unwrap();
    assert!(!source.exists());

    let hook_called = Arc::new(AtomicUsize::new(0));
    let hook_c = Arc::clone(&hook_called);
    let res = GameDirectoryManager::move_game_directory_with_hook(
        &user_data,
        &source,
        &target,
        false,
        None,
        move || {
            hook_c.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
    )
    .await
    .unwrap();

    assert!(res.success);
    assert!(target.is_dir());
    assert_eq!(hook_called.load(Ordering::SeqCst), 1);
    assert!(!GameDirectoryManager::journal_path(&user_data).exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn build_mod_catalog_classifies_optional_and_required_mods() {
    use lampas_launcher_core::sync_storage::is_optional_manifest_mod;
    use lampas_launcher_core::types::ModSide;

    let make_mod = |id: &str, side: Option<ModSide>, optional: Option<bool>| ManifestModEntry {
        id: id.to_string(),
        name: Some(id.to_string()),
        filename: Some(format!("{id}.jar")),
        description: None,
        side,
        categories: None,
        kind: None,
        optional,
        size: Some(1024),
        icon_url: None,
        source_url: None,
    };

    let legacy_client = make_mod("legacy-client", Some(ModSide::Client), None);
    let legacy_both = make_mod("legacy-both", Some(ModSide::Both), None);
    let legacy_server = make_mod("legacy-server", Some(ModSide::Server), None);
    let legacy_none = make_mod("legacy-none", None, None);
    let explicit_opt_client = make_mod("explicit-opt-client", Some(ModSide::Client), Some(true));
    let explicit_req_client = make_mod("explicit-req-client", Some(ModSide::Client), Some(false));
    let invalid_opt_both = make_mod("invalid-opt-both", Some(ModSide::Both), Some(true));
    let invalid_opt_server = make_mod("invalid-opt-server", Some(ModSide::Server), Some(true));
    let invalid_opt_none = make_mod("invalid-opt-none", None, Some(true));

    assert!(is_optional_manifest_mod(&legacy_client));
    assert!(!is_optional_manifest_mod(&legacy_both));
    assert!(!is_optional_manifest_mod(&legacy_server));
    assert!(!is_optional_manifest_mod(&legacy_none));
    assert!(is_optional_manifest_mod(&explicit_opt_client));
    assert!(!is_optional_manifest_mod(&explicit_req_client));
    assert!(!is_optional_manifest_mod(&invalid_opt_both));
    assert!(!is_optional_manifest_mod(&invalid_opt_server));
    assert!(!is_optional_manifest_mod(&invalid_opt_none));

    let manifest = ClientManifest {
        schema_version: Some(2),
        protocol: Some(3),
        pack: "Lampas 2".to_string(),
        version: "2.7.24".to_string(),
        minecraft: Some("26.2".to_string()),
        loader: None,
        files: Vec::new(),
        mods: vec![
            legacy_client,
            legacy_both,
            legacy_server,
            legacy_none,
            explicit_opt_client,
            explicit_req_client,
            invalid_opt_both,
            invalid_opt_server,
            invalid_opt_none,
        ],
        config_patches: Vec::new(),
    };

    let disabled: HashSet<String> = [
        "legacy-client",
        "legacy-both",
        "explicit-opt-client",
        "explicit-req-client",
        "invalid-opt-both",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    let catalog = build_mod_catalog(&manifest, &disabled, &[]);
    let by_id = |id: &str| {
        catalog
            .iter()
            .find(|item| item.entry.id == id)
            .map(|item| &item.entry)
            .unwrap()
    };

    assert!(by_id("legacy-client").can_disable);
    assert!(!by_id("legacy-client").enabled);

    assert!(!by_id("legacy-both").can_disable);
    assert!(by_id("legacy-both").enabled);

    assert!(!by_id("legacy-server").can_disable);
    assert!(!by_id("legacy-none").can_disable);

    assert!(by_id("explicit-opt-client").can_disable);
    assert!(!by_id("explicit-opt-client").enabled);

    assert!(!by_id("explicit-req-client").can_disable);
    assert!(by_id("explicit-req-client").enabled);

    assert!(!by_id("invalid-opt-both").can_disable);
    assert!(by_id("invalid-opt-both").enabled);

    assert!(!by_id("invalid-opt-server").can_disable);
    assert!(!by_id("invalid-opt-none").can_disable);
}

#[tokio::test]
async fn sync_pack_omits_disabled_client_mod_without_optional_field_and_keeps_required_client_mod()
{
    use lampas_launcher_core::types::ModSide;

    let root = temp_dir("sync-legacy-client-opt");
    let game_dir = root.join("game");
    fs::create_dir_all(&game_dir).unwrap();

    let both_bytes = b"both-mod-jar".to_vec();
    let both_hash = sha256_hex(&both_bytes);
    let legacy_opt_bytes = b"legacy-client-mod-jar".to_vec();
    let legacy_opt_hash = sha256_hex(&legacy_opt_bytes);
    let req_client_bytes = b"required-client-mod-jar".to_vec();
    let req_client_hash = sha256_hex(&req_client_bytes);

    let both_c = both_bytes.clone();
    let legacy_c = legacy_opt_bytes.clone();
    let req_c = req_client_bytes.clone();
    let (base_url, server) = spawn_mock_http(move |path| match path.as_str() {
        "/blobs/both" => (200, both_c.clone()),
        "/blobs/legacy-opt" => (200, legacy_c.clone()),
        "/blobs/req-client" => (200, req_c.clone()),
        _ => (404, Vec::new()),
    })
    .await;

    let release = ReleaseDescriptor {
        minecraft: "26.2".to_string(),
        loader: LoaderSpec {
            loader_type: "fabric".to_string(),
            version: "0.20.1".to_string(),
        },
        schema_version: 1,
        pack: "Lampas 2".to_string(),
        version: "2.7.24".to_string(),
        minimum_launcher_version: "1.9.0".to_string(),
        protocol: 3,
        git_commit: None,
        created: "2026-12-18T00:00:00.000Z".to_string(),
        client_manifest: "/api/v1/releases/2.7.24/client-manifest".to_string(),
        server_manifest: "/api/v1/releases/2.7.24/server-manifest".to_string(),
        total_mods: Some(3),
        total_files: Some(3),
        launch: None,
        sync_generation: None,
    };

    let manifest = ClientManifest {
        schema_version: Some(2),
        protocol: Some(3),
        pack: "Lampas 2".to_string(),
        version: "2.7.24".to_string(),
        minecraft: Some("26.2".to_string()),
        loader: Some(release.loader.clone()),
        files: vec![
            ManifestFileEntry {
                path: "mods/both.jar".to_string(),
                hashes: ManifestFileHashes {
                    sha256: both_hash,
                    sha1: None,
                },
                size: both_bytes.len() as u64,
                download: ManifestDownloadInfo {
                    url: "/blobs/both".to_string(),
                    provider: Some("lampas".to_string()),
                },
                policy: "MANAGED".to_string(),
                side: None,
            },
            ManifestFileEntry {
                path: "mods/legacy-opt.jar".to_string(),
                hashes: ManifestFileHashes {
                    sha256: legacy_opt_hash,
                    sha1: None,
                },
                size: legacy_opt_bytes.len() as u64,
                download: ManifestDownloadInfo {
                    url: "/blobs/legacy-opt".to_string(),
                    provider: Some("lampas".to_string()),
                },
                policy: "MANAGED".to_string(),
                side: None,
            },
            ManifestFileEntry {
                path: "mods/req-client.jar".to_string(),
                hashes: ManifestFileHashes {
                    sha256: req_client_hash,
                    sha1: None,
                },
                size: req_client_bytes.len() as u64,
                download: ManifestDownloadInfo {
                    url: "/blobs/req-client".to_string(),
                    provider: Some("lampas".to_string()),
                },
                policy: "MANAGED".to_string(),
                side: None,
            },
        ],
        mods: vec![
            ManifestModEntry {
                id: "both-mod".to_string(),
                name: Some("Both Mod".to_string()),
                filename: Some("both.jar".to_string()),
                description: None,
                side: Some(ModSide::Both),
                categories: None,
                kind: None,
                optional: None,
                size: Some(both_bytes.len() as u64),
                icon_url: None,
                source_url: None,
            },
            ManifestModEntry {
                id: "legacy-client-mod".to_string(),
                name: Some("Legacy Client Mod".to_string()),
                filename: Some("legacy-opt.jar".to_string()),
                description: None,
                side: Some(ModSide::Client),
                categories: None,
                kind: None,
                optional: None,
                size: Some(legacy_opt_bytes.len() as u64),
                icon_url: None,
                source_url: None,
            },
            ManifestModEntry {
                id: "req-client-mod".to_string(),
                name: Some("Required Client Mod".to_string()),
                filename: Some("req-client.jar".to_string()),
                description: None,
                side: Some(ModSide::Client),
                categories: None,
                kind: None,
                optional: Some(false),
                size: Some(req_client_bytes.len() as u64),
                icon_url: None,
                source_url: None,
            },
        ],
        config_patches: vec![],
    };

    let custom_mods = HashSet::new();
    let disabled: HashSet<String> = ["both-mod", "legacy-client-mod", "req-client-mod"]
        .into_iter()
        .map(String::from)
        .collect();
    let client = reqwest::Client::new();

    LauncherSync::sync_pack(
        &client,
        SyncOptions {
            game_dir: &game_dir,
            release: &release,
            manifest: &manifest,
            base_url: &base_url,
            full_repair: false,
            disabled_mod_ids: &disabled,
            custom_mod_filenames: &custom_mods,
            custom_shader_packs: Vec::new(),
            custom_resource_packs: Vec::new(),
            defer_clear_integrity_hold: false,
            progress_cb: None,
        },
    )
    .await
    .unwrap();

    assert!(game_dir.join("mods/both.jar").exists());
    assert!(game_dir.join("mods/req-client.jar").exists());
    assert!(!game_dir.join("mods/legacy-opt.jar").exists());

    server.abort();
    let _ = fs::remove_dir_all(&root);
}

fn regression_release() -> ReleaseDescriptor {
    ReleaseDescriptor {
        minecraft: "26.2".to_string(),
        loader: LoaderSpec {
            loader_type: "fabric".to_string(),
            version: "0.20.1".to_string(),
        },
        schema_version: 1,
        pack: "Lampas 2".to_string(),
        version: "2.8.0".to_string(),
        minimum_launcher_version: "1.9.0".to_string(),
        protocol: 3,
        git_commit: None,
        created: "2026-12-15T00:00:00.000Z".to_string(),
        client_manifest: "/api/v1/releases/2.8.0/client-manifest".to_string(),
        server_manifest: "/api/v1/releases/2.8.0/server-manifest".to_string(),
        total_mods: Some(0),
        total_files: Some(1),
        launch: None,
        sync_generation: None,
    }
}

fn regression_manifest(release: &ReleaseDescriptor, path: &str, sha256: &str) -> ClientManifest {
    ClientManifest {
        schema_version: Some(2),
        protocol: Some(3),
        pack: "Lampas 2".to_string(),
        version: "2.8.0".to_string(),
        minecraft: Some("26.2".to_string()),
        loader: Some(release.loader.clone()),
        files: vec![ManifestFileEntry {
            path: path.to_string(),
            hashes: ManifestFileHashes {
                sha256: sha256.to_string(),
                sha1: None,
            },
            size: 4,
            download: ManifestDownloadInfo {
                url: "/blobs/x".to_string(),
                provider: None,
            },
            policy: "MANAGED".to_string(),
            side: None,
        }],
        mods: vec![],
        config_patches: vec![],
    }
}

async fn run_regression_sync(
    game_dir: &std::path::Path,
    manifest: &ClientManifest,
    release: &ReleaseDescriptor,
) -> anyhow::Result<()> {
    let disabled = HashSet::new();
    let custom = HashSet::new();
    LauncherSync::sync_pack(
        &reqwest::Client::new(),
        SyncOptions {
            game_dir,
            release,
            manifest,
            base_url: "http://127.0.0.1:1",
            full_repair: false,
            disabled_mod_ids: &disabled,
            custom_mod_filenames: &custom,
            custom_shader_packs: Vec::new(),
            custom_resource_packs: Vec::new(),
            defer_clear_integrity_hold: false,
            progress_cb: None,
        },
    )
    .await
    .map(|_| ())
}

#[tokio::test]
async fn sync_pack_rejects_reserved_lampas_manifest_paths_and_bad_digests() {
    let root = temp_dir("sync-reserved");
    let game_dir = root.join("game");
    fs::create_dir_all(&game_dir).unwrap();
    let release = regression_release();
    let good = sha256_hex(b"abcd");

    for bad_path in [
        ".lampas/installation.json",
        ".LAMPAS/release.json",
        ".lampas",
        ".lampas-moving-x/file",
        "mods/../x",
        "mods//x.jar",
    ] {
        let manifest = regression_manifest(&release, bad_path, &good);
        assert!(
            run_regression_sync(&game_dir, &manifest, &release)
                .await
                .is_err(),
            "path {bad_path} must be rejected"
        );
    }

    for bad_digest in ["", "zz", "../../escape", &good[..63]] {
        let manifest = regression_manifest(&release, "mods/a.jar", bad_digest);
        assert!(
            run_regression_sync(&game_dir, &manifest, &release)
                .await
                .is_err(),
            "digest '{bad_digest}' must be rejected"
        );
    }
    assert!(!game_dir.join(".lampas/cache").exists());
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn sync_pack_does_not_delete_reserved_paths_listed_in_installation_state() {
    let root = temp_dir("sync-state-reserved");
    let game_dir = root.join("game");
    fs::create_dir_all(game_dir.join(".lampas")).unwrap();
    fs::create_dir_all(game_dir.join("saves/world")).unwrap();
    fs::write(game_dir.join("saves/world/level.dat"), b"keep").unwrap();
    fs::write(game_dir.join(".lampas/keep.txt"), b"keep").unwrap();
    let state = serde_json::json!({
        "pack": "Lampas 2",
        "version": "2.7.0",
        "installedAt": "2026-12-01T00:00:00.000Z",
        "files": {
            ".lampas/keep.txt": {"sha256": "00", "size": 4, "policy": "MANAGED"},
            "saves/world/level.dat": {"sha256": "00", "size": 4, "policy": "MANAGED"},
            "../outside.txt": {"sha256": "00", "size": 4, "policy": "MANAGED"}
        }
    });
    fs::write(
        game_dir.join(".lampas/installation.json"),
        serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();
    fs::write(root.join("outside.txt"), b"keep").unwrap();

    let release = regression_release();
    let mut manifest = regression_manifest(&release, "mods/a.jar", &sha256_hex(b"abcd"));
    manifest.files.clear();
    run_regression_sync(&game_dir, &manifest, &release)
        .await
        .unwrap();

    assert!(game_dir.join(".lampas/keep.txt").exists());
    assert!(game_dir.join("saves/world/level.dat").exists());
    assert!(root.join("outside.txt").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn recovery_refuses_unsafe_staging_and_keeps_unmarked_staging() {
    let root = temp_dir("recover-unsafe");
    let user_data = root.join("userData");
    let source = root.join("src-game");
    let target = root.join("dst-game");
    fs::create_dir_all(&user_data).unwrap();
    fs::create_dir_all(&source).unwrap();

    let write_journal = |staging: &std::path::Path| {
        let journal = DirectoryMoveJournal {
            version: Some(2),
            operation_id: "op-x".to_string(),
            source: source.to_string_lossy().to_string(),
            target: target.to_string_lossy().to_string(),
            staging: Some(staging.to_string_lossy().to_string()),
            phase: JournalPhase::Copying,
            staging_verified: false,
            started_at: "2026-12-15T00:00:00.000Z".to_string(),
        };
        fs::write(
            GameDirectoryManager::journal_path(&user_data),
            serde_json::to_vec(&journal).unwrap(),
        )
        .unwrap();
    };

    // Staging without the `.lampas-moving-` prefix (e.g. a user folder) is never deleted.
    let victim = root.join("important-folder");
    fs::create_dir_all(&victim).unwrap();
    fs::write(victim.join("data.txt"), b"keep").unwrap();
    write_journal(&victim);
    assert!(GameDirectoryManager::recover_interrupted_move(&user_data).is_err());
    assert!(victim.join("data.txt").exists());
    assert!(GameDirectoryManager::recovery_hold_path(&user_data).exists());
    fs::remove_file(GameDirectoryManager::recovery_hold_path(&user_data)).unwrap();

    // Correct name but no marker: the directory is left alone and the journal is cleared.
    let unmarked = root.join(".lampas-moving-unmarked");
    fs::create_dir_all(&unmarked).unwrap();
    fs::write(unmarked.join("data.txt"), b"keep").unwrap();
    write_journal(&unmarked);
    GameDirectoryManager::recover_interrupted_move(&user_data)
        .unwrap()
        .unwrap();
    assert!(unmarked.join("data.txt").exists());

    // Marker with a different operation id is not trusted either.
    fs::write(
        unmarked.join(".lampas_staging_marker.json"),
        serde_json::to_vec(&serde_json::json!({
            "version": 2,
            "operationId": "other-op",
            "source": source.to_string_lossy(),
            "target": target.to_string_lossy(),
        }))
        .unwrap(),
    )
    .unwrap();
    write_journal(&unmarked);
    GameDirectoryManager::recover_interrupted_move(&user_data)
        .unwrap()
        .unwrap();
    assert!(unmarked.exists());

    // Relative journal paths are quarantined.
    let rel_journal = serde_json::json!({
        "version": 2,
        "operationId": "op-rel",
        "source": "relative/src",
        "target": "relative/dst",
        "phase": "finalizing",
        "stagingVerified": true,
        "startedAt": "2026-12-15T00:00:00.000Z",
    });
    fs::write(
        GameDirectoryManager::journal_path(&user_data),
        serde_json::to_vec(&rel_journal).unwrap(),
    )
    .unwrap();
    assert!(GameDirectoryManager::recover_interrupted_move(&user_data).is_err());
    assert!(GameDirectoryManager::recovery_hold_path(&user_data).exists());
    fs::remove_file(GameDirectoryManager::recovery_hold_path(&user_data)).unwrap();

    // Staging path containing '..' is quarantined.
    let parent_escape_staging = root.join("sub").join("..").join(".lampas-moving-escape");
    write_journal(&parent_escape_staging);
    assert!(GameDirectoryManager::recover_interrupted_move(&user_data).is_err());
    assert!(GameDirectoryManager::recovery_hold_path(&user_data).exists());
    fs::remove_file(GameDirectoryManager::recovery_hold_path(&user_data)).unwrap();

    // Cleaning phase refuses to delete a source directory missing .lampas.
    fs::create_dir_all(target.join(".lampas")).unwrap();
    fs::write(source.join("keep.txt"), b"keep").unwrap();
    let cleaning_journal = DirectoryMoveJournal {
        version: Some(2),
        operation_id: "op-clean".to_string(),
        source: source.to_string_lossy().to_string(),
        target: target.to_string_lossy().to_string(),
        staging: None,
        phase: JournalPhase::Cleaning,
        staging_verified: true,
        started_at: "2026-12-15T00:00:00.000Z".to_string(),
    };
    fs::write(
        GameDirectoryManager::journal_path(&user_data),
        serde_json::to_vec(&cleaning_journal).unwrap(),
    )
    .unwrap();
    assert!(GameDirectoryManager::recover_interrupted_move(&user_data).is_err());
    assert!(source.join("keep.txt").exists());
    assert!(GameDirectoryManager::recovery_hold_path(&user_data).exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sync_safety_ignores_oversized_file_and_drops_cache_when_file_removed() {
    let root = temp_dir("sync-safety-cache");
    let game_dir = root.join("game");
    fs::create_dir_all(&game_dir).unwrap();

    SyncSafety::record_block(
        &game_dir,
        SyncBlockReason::Integrity,
        "test",
        "2026-12-15T00:00:00.000Z",
    )
    .unwrap();
    assert!(SyncSafety::has_integrity_block(&game_dir));

    fs::remove_file(SyncSafety::file_path(&game_dir)).unwrap();
    assert!(
        !SyncSafety::has_integrity_block(&game_dir),
        "stale in-memory block must not outlive the removed file"
    );

    let big_dir = root.join("big");
    fs::create_dir_all(big_dir.join(".lampas")).unwrap();
    let mut big = String::from("{\"schemaVersion\":1,\"reason\":\"INTEGRITY\",\"message\":\"");
    big.push_str(&"a".repeat(128 * 1024));
    big.push_str("\",\"recordedAt\":\"x\"}");
    fs::write(SyncSafety::file_path(&big_dir), big).unwrap();
    assert!(SyncSafety::get_block(&big_dir).is_none());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn place_seed_file_if_absent_leaves_no_temp_file_behind() {
    let root = temp_dir("seed-clean");
    let dest = root.join("options.txt");
    assert_eq!(
        place_seed_file_if_absent(&dest, b"x=1").unwrap(),
        SeedPlacementOutcome::Placed
    );
    assert_eq!(
        place_seed_file_if_absent(&dest, b"x=2").unwrap(),
        SeedPlacementOutcome::Kept
    );
    let leftovers: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains("seed-tmp"))
        .collect();
    assert!(leftovers.is_empty());
    let _ = fs::remove_dir_all(&root);
}
