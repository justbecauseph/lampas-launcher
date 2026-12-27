use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{Instant, UNIX_EPOCH};

use anyhow::Result;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::policy_config::sanitize_log_text;
use crate::sync_storage::{
    ClientManifest, GameDirectoryManager, LauncherSync, ManifestDownloadInfo, ManifestFileEntry,
    ManifestFileHashes, ManifestModEntry, SyncOptions, build_mod_catalog, search_mod_catalog,
};
use crate::types::{InstallationState, InstalledFileEntry, LoaderSpec, ReleaseDescriptor};

fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

pub async fn run_all_benchmarks() -> Result<()> {
    let bench_root = std::env::temp_dir().join(format!("lampas-rust-bench-{}", std::process::id()));
    let _ = fs::remove_dir_all(&bench_root);
    fs::create_dir_all(&bench_root)?;

    let res = async {
        let (warm_ms, repair_ms) = bench_sync_and_repair(&bench_root).await?;
        let (rename_ms, exdev_ms) = bench_directory_move(&bench_root).await?;
        let log_storm_ms = bench_log_storm(&bench_root)?;
        let catalog_search_ms = bench_catalog_search()?;

        println!(
            "RUST_BENCHMARK_RESULTS:\n  1. warm_sync_100_files_ms: {warm_ms:.2}\n  2. full_repair_100_files_ms: {repair_ms:.2}\n  3. dir_move_150_files_rename_ms: {rename_ms:.2}\n     dir_move_150_files_exdev_ms: {exdev_ms:.2}\n  4. log_storm_20000_entries_ms: {log_storm_ms:.2}\n  5. mod_catalog_2000_x40_search_ms: {catalog_search_ms:.2}"
        );
        Ok::<_, anyhow::Error>(())
    }
    .await;

    let _ = fs::remove_dir_all(&bench_root);
    res
}

async fn bench_sync_and_repair(bench_root: &Path) -> Result<(f64, f64)> {
    let game_dir = bench_root.join("sync-game");
    let mods_dir = game_dir.join("mods");
    let lampas_dir = game_dir.join(".lampas");
    fs::create_dir_all(&mods_dir)?;
    fs::create_dir_all(&lampas_dir)?;

    let mut manifest_files = Vec::with_capacity(100);
    let mut state_files = BTreeMap::new();
    for i in 0..100usize {
        let filename = format!("mod-{i:03}.jar");
        let rel = format!("mods/{filename}");
        let content = format!("mock-content-for-benchmark-file-{i}").into_bytes();
        let sha = sha256_hex(&content);
        let fp = mods_dir.join(&filename);
        fs::write(&fp, &content)?;
        let meta = fs::metadata(&fp)?;
        let mtime_ms = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64()
            * 1000.0;

        manifest_files.push(ManifestFileEntry {
            path: rel.clone(),
            hashes: ManifestFileHashes {
                sha256: sha.clone(),
                sha1: None,
            },
            size: content.len() as u64,
            download: ManifestDownloadInfo {
                url: format!("/blobs/{sha}"),
                provider: Some("lampas".to_string()),
            },
            policy: "MANAGED".to_string(),
            side: None,
        });
        state_files.insert(
            rel,
            InstalledFileEntry {
                sha256: sha,
                size: content.len() as u64,
                policy: "MANAGED".to_string(),
                mtime_ms: Some(mtime_ms),
                verified_at: None,
            },
        );
    }

    let state = InstallationState {
        pack: "Lampas 2".to_string(),
        version: "2.0.0".to_string(),
        installed_at: "2026-01-01T00:00:00.000Z".to_string(),
        sync_generation: None,
        release_version: Some("2.0.0".to_string()),
        managed_resource_packs: None,
        applied_config_patches: Some(BTreeMap::new()),
        files: state_files,
        extra: BTreeMap::new(),
    };
    fs::write(
        lampas_dir.join("installation.json"),
        serde_json::to_vec(&state)?,
    )?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let srv = tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 512];
                let _ = s.read(&mut buf).await;
                let _ = s
                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                    .await;
            });
        }
    });

    let release = ReleaseDescriptor {
        minecraft: "26.2".to_string(),
        loader: LoaderSpec {
            loader_type: "fabric".to_string(),
            version: "0.20.1".to_string(),
        },
        schema_version: 1,
        pack: "Lampas 2".to_string(),
        version: "2.0.0".to_string(),
        minimum_launcher_version: "1.9.0".to_string(),
        protocol: 3,
        git_commit: None,
        created: "2026-01-01T00:00:00.000Z".to_string(),
        client_manifest: "/manifest".to_string(),
        server_manifest: "/server".to_string(),
        total_mods: Some(100),
        total_files: Some(100),
        launch: None,
        sync_generation: None,
    };
    let manifest = ClientManifest {
        schema_version: Some(2),
        protocol: Some(3),
        pack: "Lampas 2".to_string(),
        version: "2.0.0".to_string(),
        minecraft: Some("26.2".to_string()),
        loader: Some(release.loader.clone()),
        files: manifest_files,
        mods: Vec::new(),
        config_patches: Vec::new(),
    };

    let client = reqwest::Client::new();
    let base_url = format!("http://127.0.0.1:{port}");
    let disabled = HashSet::new();
    let custom = HashSet::new();

    let t0 = Instant::now();
    let _ = LauncherSync::sync_pack(
        &client,
        SyncOptions {
            game_dir: &game_dir,
            release: &release,
            manifest: &manifest,
            base_url: &base_url,
            full_repair: false,
            disabled_mod_ids: &disabled,
            custom_mod_filenames: &custom,
            custom_shader_packs: Vec::new(),
            custom_resource_packs: Vec::new(),
            defer_clear_integrity_hold: false,
            progress_cb: None,
        },
    )
    .await?;
    let warm_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let t1 = Instant::now();
    let _ = LauncherSync::sync_pack(
        &client,
        SyncOptions {
            game_dir: &game_dir,
            release: &release,
            manifest: &manifest,
            base_url: &base_url,
            full_repair: true,
            disabled_mod_ids: &disabled,
            custom_mod_filenames: &custom,
            custom_shader_packs: Vec::new(),
            custom_resource_packs: Vec::new(),
            defer_clear_integrity_hold: false,
            progress_cb: None,
        },
    )
    .await?;
    let repair_ms = t1.elapsed().as_secs_f64() * 1000.0;

    srv.abort();
    Ok((warm_ms, repair_ms))
}

async fn bench_directory_move(bench_root: &Path) -> Result<(f64, f64)> {
    let user_data = bench_root.join("move-ud");
    let dir_a = bench_root.join("move-a");
    let dir_b = bench_root.join("move-b");
    let dir_c = bench_root.join("move-c");
    fs::create_dir_all(&user_data)?;
    fs::create_dir_all(dir_a.join(".lampas"))?;
    fs::write(dir_a.join(".lampas/installation.json"), b"{}")?;
    for i in 0..150usize {
        fs::write(
            dir_a.join(format!("file-{i:03}.dat")),
            vec![(i % 251) as u8; 4096],
        )?;
    }

    let t0 = Instant::now();
    let _ =
        GameDirectoryManager::move_game_directory(&user_data, &dir_a, &dir_b, false, None).await?;
    let rename_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let t1 = Instant::now();
    let _ =
        GameDirectoryManager::move_game_directory(&user_data, &dir_b, &dir_c, true, None).await?;
    let exdev_ms = t1.elapsed().as_secs_f64() * 1000.0;

    Ok((rename_ms, exdev_ms))
}

fn bench_log_storm(bench_root: &Path) -> Result<f64> {
    let log_path = bench_root.join("storm.log");
    let mut file = fs::File::create(&log_path)?;

    let t0 = Instant::now();
    for i in 0..20_000usize {
        let line = format!(
            "[INFO] #{i} token=eyJhbGciOiJIUzI1NiJ9.payload.sig url=https://portal.lampas.town/cb?code=secret_{i}\n"
        );
        let clean = sanitize_log_text(&line);
        file.write_all(clean.as_bytes())?;
    }
    file.flush()?;
    Ok(t0.elapsed().as_secs_f64() * 1000.0)
}

fn bench_catalog_search() -> Result<f64> {
    let mods: Vec<ManifestModEntry> = (0..2000usize)
        .map(|i| ManifestModEntry {
            id: format!("mod-{i:04}"),
            name: Some(format!("Lampas Test Mod {i}")),
            filename: Some(format!("lampas-mod-{i:04}.jar")),
            description: Some(if i % 50 == 0 {
                "Special shader optimization utility".to_string()
            } else {
                "Standard gameplay content module".to_string()
            }),
            side: None,
            categories: None,
            kind: None,
            optional: Some(true),
            size: Some(1024),
            icon_url: None,
            source_url: None,
        })
        .collect();
    let manifest = ClientManifest {
        schema_version: Some(2),
        protocol: None,
        pack: "Lampas 2".to_string(),
        version: "2.0.0".to_string(),
        minecraft: None,
        loader: None,
        files: Vec::new(),
        mods,
        config_patches: Vec::new(),
    };
    let disabled = HashSet::new();
    let catalog = build_mod_catalog(&manifest, &disabled, &[]);

    let t0 = Instant::now();
    for q in 0..40usize {
        let query = if q % 2 == 0 { "shader" } else { "mod-0500" };
        let hits = search_mod_catalog(&catalog, query);
        std::hint::black_box(hits.len());
    }
    Ok(t0.elapsed().as_secs_f64() * 1000.0)
}
