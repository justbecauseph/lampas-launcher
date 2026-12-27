use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder, ImageFormat, Rgba, RgbaImage};
use lampas_launcher_core::auth_services::auth::{BrowserOpener, LauncherAuth};
use lampas_launcher_core::auth_services::callback_page::{
    escape_html, render_error_html, render_success_html,
};
use lampas_launcher_core::auth_services::cosmetics::{
    AVATAR_OUTPUT_SIZE, CosmeticImageBroker, SupportedImageMime, detect_image_shape,
    render_minecraft_head_png, validate_avatar_identity, validate_mojang_texture_url,
};
use lampas_launcher_core::auth_services::credential_store::{
    CredentialStore, StoredCredentialRecord,
};
use lampas_launcher_core::auth_services::server_status::ServerStatusClient;
use lampas_launcher_core::auth_services::session_manager::SessionManager;
use lampas_launcher_core::auth_services::update_check::{
    LauncherUpdateChecker, interpret_latest_release, interpret_store_catalog,
};
use lampas_launcher_core::policy_config::{DevelopmentPortalPolicy, PortalPolicy};
use lampas_launcher_core::types::{MinecraftServerState, UpdateSource};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

static POLICY_LOCK: Mutex<()> = Mutex::new(());

/// Serializes tests that touch the process-wide Portal policy and restores
/// `PortalPolicy::reset_for_testing()` when dropped.
struct PolicyGuard {
    _lock: MutexGuard<'static, ()>,
}

impl PolicyGuard {
    fn loopback_enabled() -> Self {
        let guard = Self::disabled();
        PortalPolicy::configure_development_policy(Some(DevelopmentPortalPolicy {
            allow_loopback: true,
            allowed_remote_hosts: vec![],
        }));
        guard
    }

    fn disabled() -> Self {
        let lock = POLICY_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        PortalPolicy::reset_for_testing();
        Self { _lock: lock }
    }
}

impl Drop for PolicyGuard {
    fn drop(&mut self) {
        PortalPolicy::reset_for_testing();
    }
}

fn sample_user(id: &str) -> lampas_launcher_core::types::UserProfile {
    lampas_launcher_core::types::UserProfile {
        id: id.to_string(),
        name: "PlayerOne".to_string(),
        discord_id: None,
        discord_tag: None,
        minecraft_uuid: Some("11111111222233334444555566667777".to_string()),
        minecraft_username: Some("PlayerOne".to_string()),
        minecraft_access_token: Some("mc-user-secret".to_string()),
        is_admin: false,
        is_tech: false,
        roles: vec![],
        allowed_channels: vec![],
    }
}

fn sample_record(portal_url: &str) -> StoredCredentialRecord {
    StoredCredentialRecord {
        version: 1,
        schema_version: Some(1),
        portal_url: portal_url.to_string(),
        portal_account_id: Some("acct-1".to_string()),
        portal_username: Some("Tester".to_string()),
        minecraft_uuid: Some("11111111222233334444555566667777".to_string()),
        minecraft_username: Some("Tester".to_string()),
        account_id: "acct-1".to_string(),
        account_username: "Tester".to_string(),
        token: "jwt-token-secret".to_string(),
        refresh_token: Some("refresh-secret".to_string()),
        minecraft_access_token: Some("mc-secret".to_string()),
        created_at: 1000,
        updated_at: 2000,
    }
}

#[test]
fn credential_store_round_trip_and_clear() {
    let dir = TempDir::new().unwrap();
    let store = CredentialStore::new(dir.path().to_path_buf());
    let rec = sample_record("https://dev.lampas.town");

    let save_res = store.save_credentials(&rec);
    assert!(save_res.success);
    #[cfg(windows)]
    assert!(!save_res.session_only);

    let loaded = store.load_credentials().expect("should load saved record");
    assert_eq!(loaded.token, "jwt-token-secret");
    assert_eq!(loaded.refresh_token.as_deref(), Some("refresh-secret"));
    assert_eq!(loaded.portal_url, "https://dev.lampas.town");

    #[cfg(windows)]
    {
        assert!(dir.path().join("Local State").exists());
        let enc_bytes = std::fs::read(dir.path().join("credentials.enc")).unwrap();
        assert!(enc_bytes.starts_with(b"v10"));
    }

    let clear_res = store.clear_credentials();
    assert!(clear_res.success);
    assert!(store.load_credentials().is_none());
}

#[test]
fn credential_store_session_only_never_writes_disk() {
    let dir = TempDir::new().unwrap();
    let store = CredentialStore::new(dir.path().to_path_buf()).with_session_only(true);
    let rec = sample_record("https://dev.lampas.town");

    let res = store.save_credentials(&rec);
    assert!(res.success);
    assert!(res.session_only);
    assert!(!dir.path().join("credentials.enc").exists());
    assert!(store.load_credentials().is_some());
    let _ = store.clear_credentials();
}

#[test]
fn session_manager_scrubs_legacy_config_and_enforces_portal_origin() {
    let dir = TempDir::new().unwrap();
    let store = Arc::new(CredentialStore::new(dir.path().to_path_buf()));
    let cfg_path = dir.path().join("config.json");
    std::fs::write(
        &cfg_path,
        serde_json::to_string_pretty(&serde_json::json!({
            "portalUrl": "https://dev.lampas.town",
            "selectedChannel": "stable",
            "token": "legacy-tok",
            "refreshToken": "legacy-ref",
            "minecraftAccessToken": "legacy-mc",
            "sessionPortalUrl": "https://dev.lampas.town"
        }))
        .unwrap(),
    )
    .unwrap();

    let mgr = SessionManager::new(store.clone(), "https://dev.lampas.town").unwrap();
    let session = mgr
        .initialize(Some(&cfg_path))
        .unwrap()
        .expect("legacy session should migrate");
    assert_eq!(session.token, "legacy-tok");

    // Verify legacy keys were scrubbed from config.json
    let scrubbed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
    let obj = scrubbed.as_object().unwrap();
    assert!(!obj.contains_key("token"));
    assert!(!obj.contains_key("refreshToken"));
    assert!(!obj.contains_key("minecraftAccessToken"));
    assert!(!obj.contains_key("sessionPortalUrl"));
    assert_eq!(
        obj.get("portalUrl").and_then(|v| v.as_str()),
        Some("https://dev.lampas.town")
    );

    // Portal change clears session
    let clear = mgr.set_active_portal_url("https://lampas.town").unwrap();
    assert!(clear.success);
    assert!(mgr.active_session().is_none());
}

#[test]
fn callback_page_escapes_html_and_renders_maraha() {
    assert_eq!(
        escape_html("<script>\"'&"),
        "&lt;script&gt;&quot;&#39;&amp;"
    );
    let err_html = render_error_html("<img src=x onerror=alert(1)>");
    assert!(err_html.contains("&lt;img src=x onerror=alert(1)&gt;"));
    assert!(!err_html.contains("<img src=x"));
    let ok_html = render_success_html();
    assert!(ok_html.contains("role=\"status\""));
}

#[tokio::test]
async fn auth_loopback_pkce_guards_and_exchange() {
    let _policy = PolicyGuard::loopback_enabled();
    // Mock portal /api/v1/auth/exchange, /api/v1/auth/verify, /api/v1/auth/refresh
    let portal_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let portal_port = portal_listener.local_addr().unwrap().port();
    let portal_url = format!("http://127.0.0.1:{portal_port}");

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = portal_listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            let body = if first_line.starts_with("POST /api/v1/auth/verify") {
                serde_json::json!({
                    "user": {
                        "id": "u1",
                        "name": "PlayerOne",
                        "minecraftUuid": "11111111222233334444555566667777",
                        "minecraftUsername": "PlayerOne",
                        "isAdmin": false,
                        "isTech": false,
                        "roles": ["member"],
                        "allowedChannels": ["stable"]
                    }
                })
                .to_string()
            } else {
                serde_json::json!({
                    "user": {
                        "id": "u1",
                        "name": "PlayerOne",
                        "minecraftUuid": "11111111222233334444555566667777",
                        "minecraftUsername": "PlayerOne",
                        "isAdmin": false,
                        "isTech": false,
                        "roles": ["member"],
                        "allowedChannels": ["stable"]
                    },
                    "token": "exchanged-jwt",
                    "refreshToken": "exchanged-refresh",
                    "minecraftAccessToken": "mc-jwt-top-level"
                })
                .to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    let opener: BrowserOpener = Arc::new(|raw_url: &str| {
        let u = url::Url::parse(raw_url).unwrap();
        assert_eq!(u.path(), "/auth/launcher");
        let params: std::collections::HashMap<String, String> =
            u.query_pairs().into_owned().collect();
        let port: u16 = params.get("port").unwrap().parse().unwrap();
        assert!(params.contains_key("code_challenge"));
        let state = params.get("state").unwrap().clone();

        Box::pin(async move {
            // 1. POST -> 405
            let client = reqwest::Client::new();
            let r_post = client
                .post(format!("http://127.0.0.1:{port}/callback"))
                .send()
                .await
                .unwrap();
            assert_eq!(r_post.status().as_u16(), 405);

            // 2. Wrong path -> 404
            let r_404 = client
                .get(format!("http://127.0.0.1:{port}/wrong"))
                .send()
                .await
                .unwrap();
            assert_eq!(r_404.status().as_u16(), 404);

            // 3. Valid callback -> 200
            let r_ok = client
                .get(format!(
                    "http://127.0.0.1:{port}/callback?code=abc123&state={state}"
                ))
                .send()
                .await
                .unwrap();
            assert_eq!(r_ok.status().as_u16(), 200);
            assert_eq!(
                r_ok.headers()
                    .get("x-frame-options")
                    .and_then(|v| v.to_str().ok()),
                Some("DENY")
            );
            assert_eq!(
                r_ok.headers()
                    .get("x-content-type-options")
                    .and_then(|v| v.to_str().ok()),
                Some("nosniff")
            );
            assert_eq!(
                r_ok.headers()
                    .get("referrer-policy")
                    .and_then(|v| v.to_str().ok()),
                Some("no-referrer")
            );
            assert_eq!(
                r_ok.headers()
                    .get("cache-control")
                    .and_then(|v| v.to_str().ok()),
                Some("no-store")
            );
            let csp = r_ok
                .headers()
                .get("content-security-policy")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            assert!(csp.contains("default-src 'none'"));

            // 4. Replay -> 409
            let r_dup = client
                .get(format!(
                    "http://127.0.0.1:{port}/callback?code=abc123&state={state}"
                ))
                .send()
                .await
                .unwrap();
            assert_eq!(r_dup.status().as_u16(), 409);
            Ok(())
        })
    });

    let auth = LauncherAuth::with_browser_opener(opener);
    let res = auth.login(&portal_url).await.unwrap();
    assert_eq!(res.token, "exchanged-jwt");
    assert_eq!(res.user.name, "PlayerOne");
    assert_eq!(
        res.user.minecraft_access_token.as_deref(),
        Some("mc-jwt-top-level")
    );

    let verified = auth.verify_session(&portal_url, &res.token).await.unwrap();
    assert!(verified.valid);
    assert_eq!(verified.user.unwrap().id, "u1");

    let refreshed = auth
        .refresh_session(&portal_url, Some(&res.token), "exchanged-refresh")
        .await
        .unwrap();
    assert!(refreshed.valid);
    assert_eq!(
        refreshed.user.unwrap().minecraft_access_token.as_deref(),
        Some("mc-jwt-top-level")
    );
}

#[tokio::test]
async fn session_manager_coalesces_concurrent_refreshes() {
    let _policy = PolicyGuard::loopback_enabled();
    let dir = TempDir::new().unwrap();
    let store = Arc::new(CredentialStore::new(dir.path().to_path_buf()));

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let portal_url = format!("http://127.0.0.1:{port}");

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            hits_clone.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            let body = serde_json::json!({
                "user": {
                    "id": "u1",
                    "name": "PlayerOne",
                    "minecraftUuid": "11111111222233334444555566667777",
                    "minecraftUsername": "PlayerOne",
                    "isAdmin": false,
                    "isTech": false,
                    "roles": ["member"],
                    "allowedChannels": ["stable"]
                },
                "token": "new-jwt",
                "refreshToken": "new-refresh"
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    let mgr = Arc::new(SessionManager::new(store, &portal_url).unwrap());
    mgr.save_login_result(
        &portal_url,
        &lampas_launcher_core::types::UserProfile {
            id: "u1".to_string(),
            name: "PlayerOne".to_string(),
            discord_id: None,
            discord_tag: None,
            minecraft_uuid: Some("11111111222233334444555566667777".to_string()),
            minecraft_username: Some("PlayerOne".to_string()),
            minecraft_access_token: None,
            is_admin: false,
            is_tech: false,
            roles: vec!["member".to_string()],
            allowed_channels: vec!["stable".to_string()],
        },
        "old-jwt",
        Some("old-refresh"),
    )
    .unwrap();

    let auth = Arc::new(LauncherAuth::new());
    let (r1, r2, r3, r4) = tokio::join!(
        mgr.coalesced_refresh(&auth),
        mgr.coalesced_refresh(&auth),
        mgr.coalesced_refresh(&auth),
        mgr.coalesced_refresh(&auth),
    );
    assert!(r1.unwrap().valid);
    assert!(r2.unwrap().valid);
    assert!(r3.unwrap().valid);
    assert!(r4.unwrap().valid);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cosmetics_validates_png_and_clears_on_logout() {
    let _policy = PolicyGuard::loopback_enabled();
    // 1x1 valid PNG bytes
    let png_1x1: Vec<u8> = vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 10, 73, 68, 65, 84, 120, 156, 99, 0, 1, 0, 0, 5, 0, 1,
        13, 10, 45, 180, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    assert_eq!(
        detect_image_shape(&png_1x1),
        Some((SupportedImageMime::Png, 1, 1))
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let png_clone = png_1x1.clone();

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf).await;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                png_clone.len()
            );
            let _ = stream.write_all(header.as_bytes()).await;
            let _ = stream.write_all(&png_clone).await;
        }
    });

    let broker = CosmeticImageBroker::new(true);
    let url = format!("http://127.0.0.1:{port}/icon.png");
    let img = broker.get_or_fetch("mod:test", &url).await.unwrap();
    assert_eq!(img.width, 1);
    assert_eq!(img.height, 1);
    assert_eq!(img.mime_type, "image/png");
    assert_eq!(broker.cache_stats().0, 1);

    broker.set_external_images(false);
    assert_eq!(broker.cache_stats(), (0, 0));
    assert!(broker.get_or_fetch("mod:test", &url).await.is_none());
}

#[tokio::test]
async fn server_status_client_parses_status_and_rejects_redirects() {
    let _policy = PolicyGuard::loopback_enabled();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let portal_url = format!("http://127.0.0.1:{port}");

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf).await;
            let body = serde_json::json!({
                "server": { "state": "online", "managementConnected": true },
                "players": { "online": 1, "list": [{ "uuid": "u1", "username": "Mark" }] },
                "presence": { "freshness": "live", "updatedAt": "2026-12-15T00:00:00Z" }
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    let client = ServerStatusClient::default();
    let status = client.get_status(&portal_url, "tok").await.unwrap();
    assert_eq!(status.server.state, MinecraftServerState::Online);
    assert_eq!(status.players.online, Some(1));
    assert_eq!(status.players.list[0].username, "Mark");
}

#[test]
fn update_check_interprets_store_and_github_payloads() {
    let store_payload = serde_json::json!({
        "Products": [{
            "ProductId": "9P9WWSV7L7RS",
            "DisplaySkuAvailabilities": [{
                "Availabilities": [{ "Actions": ["Fulfill"] }],
                "Sku": {
                    "Properties": {
                        "Packages": [{
                            "PackageFullName": "59450PUPProgGuild.LampasLauncher_1.13.0.0_x64__bdagfy06snw12",
                            "Architectures": ["x64"]
                        }]
                    }
                }
            }]
        }]
    });
    let store_upd = interpret_store_catalog(&store_payload, "1.12.0", "x64").unwrap();
    assert_eq!(store_upd.source, UpdateSource::Store);
    assert_eq!(store_upd.version, "1.13.0");

    let gh_payload = serde_json::json!({
        "tag_name": "v1.13.0",
        "draft": false,
        "prerelease": false,
        "html_url": "https://github.com/justbecauseph/lampas-launcher/releases/tag/v1.13.0",
        "assets": [{
            "name": "LampasLauncher-Setup-1.13.0.exe",
            "browser_download_url": "https://github.com/justbecauseph/lampas-launcher/releases/download/v1.13.0/LampasLauncher-Setup-1.13.0.exe"
        }]
    });
    let gh_upd = interpret_latest_release(&gh_payload, "1.12.0", "windows", false).unwrap();
    assert_eq!(gh_upd.source, UpdateSource::Github);
    assert_eq!(gh_upd.version, "1.13.0");
    assert!(
        gh_upd
            .download_url
            .unwrap()
            .ends_with("LampasLauncher-Setup-1.13.0.exe")
    );

    let _checker = LauncherUpdateChecker::new("1.12.0");
}

#[test]
fn external_web_url_validation_blocks_dangerous_schemes_and_control_chars() {
    use lampas_launcher_core::auth_services::validate_external_web_url;

    let _policy = PolicyGuard::loopback_enabled();
    assert!(validate_external_web_url("https://portal.lampas.town/auth/launcher").is_ok());
    assert!(validate_external_web_url("http://127.0.0.1:8080/callback").is_ok());
    assert!(validate_external_web_url("http://localhost:3000").is_ok());

    assert!(validate_external_web_url("file:///C:/Windows/System32/cmd.exe").is_err());
    assert!(validate_external_web_url("javascript:alert(1)").is_err());
    assert!(validate_external_web_url("ms-msdt:id").is_err());
    assert!(validate_external_web_url("http://example.com/login").is_err());
    assert!(validate_external_web_url("https://user:pass@portal.lampas.town/").is_err());
    assert!(validate_external_web_url("https://portal.lampas.town/\ncmd").is_err());
}

#[tokio::test]
async fn auth_loopback_invalid_state_probe_does_not_abort_login() {
    let _policy = PolicyGuard::loopback_enabled();
    let portal_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let portal_port = portal_listener.local_addr().unwrap().port();
    let portal_url = format!("http://127.0.0.1:{portal_port}");

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = portal_listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let body = serde_json::json!({
                "user": {
                    "id": "u1",
                    "name": "PlayerOne",
                    "minecraftUuid": "11111111222233334444555566667777",
                    "minecraftUsername": "PlayerOne",
                    "isAdmin": false,
                    "isTech": false,
                    "roles": ["member"],
                    "allowedChannels": ["stable"]
                },
                "token": "exchanged-jwt",
                "refreshToken": "exchanged-refresh"
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    let opener: BrowserOpener = Arc::new(|raw_url: &str| {
        let u = url::Url::parse(raw_url).unwrap();
        let params: std::collections::HashMap<String, String> =
            u.query_pairs().into_owned().collect();
        let port: u16 = params.get("port").unwrap().parse().unwrap();
        let state = params.get("state").unwrap().clone();

        Box::pin(async move {
            let client = reqwest::Client::new();
            let r_bad = client
                .get(format!(
                    "http://127.0.0.1:{port}/callback?code=evil&state=wrong-state"
                ))
                .send()
                .await
                .unwrap();
            assert_eq!(r_bad.status().as_u16(), 400);

            let r_ok = client
                .get(format!(
                    "http://127.0.0.1:{port}/callback?code=good-code&state={state}"
                ))
                .send()
                .await
                .unwrap();
            assert_eq!(r_ok.status().as_u16(), 200);
            Ok(())
        })
    });

    let auth = LauncherAuth::with_browser_opener(opener);
    let res = auth.login(&portal_url).await.unwrap();
    assert_eq!(res.token, "exchanged-jwt");
}

#[test]
fn external_web_url_rejects_loopback_without_dev_policy() {
    use lampas_launcher_core::auth_services::validate_external_web_url;

    let _policy = PolicyGuard::disabled();
    assert!(validate_external_web_url("https://portal.lampas.town/").is_ok());
    assert!(validate_external_web_url("http://127.0.0.1:8080/callback").is_err());
    assert!(validate_external_web_url("http://localhost:3000").is_err());

    PortalPolicy::configure_development_policy(Some(DevelopmentPortalPolicy {
        allow_loopback: true,
        allowed_remote_hosts: vec![],
    }));
    assert!(validate_external_web_url("http://127.0.0.1:8080/callback").is_ok());
    PortalPolicy::set_production_override(Some(true));
    assert!(validate_external_web_url("http://127.0.0.1:8080/callback").is_err());
}

#[test]
fn portal_url_normalization_rejects_unapproved_hosts_and_loopback() {
    use lampas_launcher_core::auth_services::normalize_portal_url;

    let _policy = PolicyGuard::disabled();
    assert!(normalize_portal_url("").is_err());
    assert!(normalize_portal_url("   ").is_err());
    assert_eq!(
        normalize_portal_url("https://dev.lampas.town").unwrap(),
        "https://dev.lampas.town"
    );
    assert!(normalize_portal_url("https://evil.example.com").is_err());
    assert!(normalize_portal_url("http://127.0.0.1:3000").is_err());

    PortalPolicy::configure_development_policy(Some(DevelopmentPortalPolicy {
        allow_loopback: true,
        allowed_remote_hosts: vec![],
    }));
    assert_eq!(
        normalize_portal_url("http://127.0.0.1:3000").unwrap(),
        "http://127.0.0.1:3000"
    );
    assert!(normalize_portal_url("https://evil.example.com").is_err());
}

#[tokio::test]
async fn cosmetics_reject_unapproved_hosts_and_private_redirects() {
    let _policy = PolicyGuard::loopback_enabled();
    let broker = CosmeticImageBroker::new(true);
    assert!(
        broker
            .get_or_fetch("evil:host", "https://evil.example.com/icon.png")
            .await
            .is_none()
    );
    assert!(
        broker
            .get_or_fetch("evil:scheme", "http://dev.lampas.town/icon.png")
            .await
            .is_none()
    );

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            hits_clone.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf).await;
            let resp = "HTTP/1.1 302 Found\r\nLocation: http://10.0.0.1/internal.png\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });
    let url = format!("http://127.0.0.1:{port}/redirect.png");
    assert!(broker.get_or_fetch("redir:private", &url).await.is_none());
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    drop(_policy);
    let _policy = PolicyGuard::disabled();
    let broker = CosmeticImageBroker::new(true);
    assert!(broker.get_or_fetch("loop:off", &url).await.is_none());
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[test]
fn secrets_are_redacted_from_debug_output() {
    let rec = sample_record("https://dev.lampas.town");
    let dbg = format!("{rec:?}");
    assert!(dbg.contains("[REDACTED]"));
    for secret in ["jwt-token-secret", "refresh-secret", "mc-secret"] {
        assert!(!dbg.contains(secret), "debug leaked {secret}");
    }

    let user = sample_user("u1");
    let dbg = format!("{user:?}");
    assert!(!dbg.contains("mc-user-secret"));
    assert!(dbg.contains("[REDACTED]"));

    let dir = TempDir::new().unwrap();
    let store = Arc::new(CredentialStore::new(dir.path().to_path_buf()).with_session_only(true));
    let _policy = PolicyGuard::disabled();
    let mgr = SessionManager::new(store, "https://dev.lampas.town").unwrap();
    mgr.save_login_result(
        "https://dev.lampas.town",
        &user,
        "session-jwt-secret",
        Some("session-refresh-secret"),
    )
    .unwrap();
    let dbg = format!("{:?}", mgr.active_session().unwrap());
    for secret in [
        "session-jwt-secret",
        "session-refresh-secret",
        "mc-user-secret",
    ] {
        assert!(!dbg.contains(secret), "debug leaked {secret}");
    }
}

#[test]
fn save_login_result_advances_session_epoch() {
    let _policy = PolicyGuard::disabled();
    let dir = TempDir::new().unwrap();
    let store = Arc::new(CredentialStore::new(dir.path().to_path_buf()).with_session_only(true));
    let mgr = SessionManager::new(store, "https://dev.lampas.town").unwrap();
    let before = mgr.session_epoch();
    mgr.save_login_result("https://dev.lampas.town", &sample_user("u1"), "jwt", None)
        .unwrap();
    assert!(mgr.session_epoch() > before);
}

#[tokio::test]
async fn coalesced_refresh_errors_and_does_not_resurrect_after_logout() {
    let _policy = PolicyGuard::loopback_enabled();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let portal_url = format!("http://127.0.0.1:{port}");

    let (req_seen_tx, req_seen_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let _ = req_seen_tx.send(());
            let _ = release_rx.await;
            let body = serde_json::json!({
                "user": {
                    "id": "u1",
                    "name": "PlayerOne",
                    "minecraftUuid": "11111111222233334444555566667777",
                    "minecraftUsername": "PlayerOne",
                    "isAdmin": false,
                    "isTech": false,
                    "roles": [],
                    "allowedChannels": []
                },
                "token": "new-jwt",
                "refreshToken": "new-refresh"
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    let dir = TempDir::new().unwrap();
    let store = Arc::new(CredentialStore::new(dir.path().to_path_buf()).with_session_only(true));
    let mgr = Arc::new(SessionManager::new(store, &portal_url).unwrap());
    mgr.save_login_result(
        &portal_url,
        &sample_user("u1"),
        "old-jwt",
        Some("old-refresh"),
    )
    .unwrap();

    let auth = Arc::new(LauncherAuth::new());
    let mgr_task = mgr.clone();
    let auth_task = auth.clone();
    let refresh_handle = tokio::spawn(async move { mgr_task.coalesced_refresh(&auth_task).await });

    req_seen_rx.await.unwrap();
    mgr.logout().unwrap();
    let _ = release_tx.send(());

    let res = refresh_handle.await.unwrap();
    assert!(
        res.is_err(),
        "refresh completing after logout must fail, got {res:?}"
    );
    assert!(
        mgr.active_session().is_none(),
        "logout must not be undone by an in-flight refresh"
    );
}

fn encode_rgba_png(img: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            ExtendedColorType::Rgba8,
        )
        .unwrap();
    out
}

#[test]
fn avatar_identity_requires_valid_minecraft_uuid() {
    let mut u = sample_user("u1");
    u.minecraft_uuid = Some("11111111-2222-3333-4444-55556666ABCD".to_string());
    assert_eq!(
        validate_avatar_identity(Some(&u)).as_deref(),
        Some("1111111122223333444455556666abcd")
    );

    u.minecraft_uuid = Some("00000000-0000-0000-0000-000000000000".to_string());
    assert!(validate_avatar_identity(Some(&u)).is_none());

    u.minecraft_uuid = None;
    u.minecraft_username = Some("PlayerOne".to_string());
    assert!(validate_avatar_identity(Some(&u)).is_none());

    assert!(validate_avatar_identity(None).is_none());
}

#[test]
fn mojang_texture_url_validation_enforces_host_path_and_https_upgrade() {
    assert_eq!(
        validate_mojang_texture_url("http://textures.minecraft.net/texture/abcdef0123456789")
            .as_deref(),
        Some("https://textures.minecraft.net/texture/abcdef0123456789")
    );
    assert_eq!(
        validate_mojang_texture_url("https://textures.minecraft.net/texture/abcdef0123456789")
            .as_deref(),
        Some("https://textures.minecraft.net/texture/abcdef0123456789")
    );

    for rejected in [
        "https://mc-heads.net/avatar/11111111222233334444555566667777/64",
        "https://evil.textures.minecraft.net/texture/abcdef",
        "https://textures.minecraft.net:8443/texture/abcdef",
        "https://textures.minecraft.net/texture/../secret",
        "https://textures.minecraft.net/texture/not-hex!",
        "https://textures.minecraft.net/texture/abcdef?foo=bar",
        "https://textures.minecraft.net/other/abcdef",
        "https://user:pass@textures.minecraft.net/texture/abcdef",
    ] {
        assert!(
            validate_mojang_texture_url(rejected).is_none(),
            "expected '{rejected}' to be rejected"
        );
    }
}

#[test]
fn render_minecraft_head_composites_hat_and_handles_legacy_skins() {
    // 64x64 modern skin: red inner face at (8,8), semi-transparent blue hat at (40,8),
    // opaque green hat at (41,8).
    let mut modern = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 0]));
    for y in 8..16 {
        for x in 8..16 {
            modern.put_pixel(x, y, Rgba([200, 20, 20, 0])); // inner alpha forced opaque
        }
    }
    modern.put_pixel(40, 8, Rgba([0, 0, 200, 128])); // ~50% blue over red
    modern.put_pixel(41, 8, Rgba([10, 220, 30, 255])); // opaque green hat

    let rendered = render_minecraft_head_png(&encode_rgba_png(&modern)).unwrap();
    let decoded = image::load_from_memory_with_format(&rendered, ImageFormat::Png)
        .unwrap()
        .into_rgba8();
    assert_eq!(
        decoded.dimensions(),
        (AVATAR_OUTPUT_SIZE, AVATAR_OUTPUT_SIZE)
    );

    // Pixel (0,0) block (8x8) should be blended [0,0,200]@128 over opaque [200,20,20] -> [100,10,110,255].
    let blended = decoded.get_pixel(3, 3).0;
    assert_eq!(blended, [100, 10, 110, 255]);

    // Pixel (1,0) block (x=8..16, y=0..8) should be opaque green hat.
    assert_eq!(decoded.get_pixel(10, 2).0, [10, 220, 30, 255]);

    // Pixel (2,0) block (no hat) should be opaque red inner face.
    assert_eq!(decoded.get_pixel(18, 2).0, [200, 20, 20, 255]);

    // Legacy 64x32 skin with completely opaque hat area -> hat is ignored.
    let mut legacy_opaque = RgbaImage::from_pixel(64, 32, Rgba([0, 0, 0, 255]));
    legacy_opaque.put_pixel(8, 8, Rgba([12, 34, 56, 255]));
    legacy_opaque.put_pixel(40, 8, Rgba([255, 255, 255, 255]));
    let legacy_rendered = render_minecraft_head_png(&encode_rgba_png(&legacy_opaque)).unwrap();
    let legacy_decoded = image::load_from_memory_with_format(&legacy_rendered, ImageFormat::Png)
        .unwrap()
        .into_rgba8();
    assert_eq!(legacy_decoded.get_pixel(0, 0).0, [12, 34, 56, 255]);

    // Legacy 64x32 skin with at least one transparent hat pixel -> hat is rendered.
    let mut legacy_hat = RgbaImage::from_pixel(64, 32, Rgba([0, 0, 0, 0]));
    legacy_hat.put_pixel(8, 8, Rgba([12, 34, 56, 255]));
    legacy_hat.put_pixel(40, 8, Rgba([250, 240, 10, 255]));
    let legacy_hat_rendered = render_minecraft_head_png(&encode_rgba_png(&legacy_hat)).unwrap();
    let legacy_hat_decoded =
        image::load_from_memory_with_format(&legacy_hat_rendered, ImageFormat::Png)
            .unwrap()
            .into_rgba8();
    assert_eq!(legacy_hat_decoded.get_pixel(0, 0).0, [250, 240, 10, 255]);

    // Unsupported dimensions are rejected.
    let bad = RgbaImage::from_pixel(16, 16, Rgba([255, 0, 0, 255]));
    assert!(render_minecraft_head_png(&encode_rgba_png(&bad)).is_none());
}

#[tokio::test]
async fn mojang_avatar_fetches_renders_caches_and_negative_caches() {
    let _policy = PolicyGuard::loopback_enabled();

    let mut skin = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 0]));
    for y in 8..16 {
        for x in 8..16 {
            skin.put_pixel(x, y, Rgba([40, 120, 200, 255]));
        }
    }
    skin.put_pixel(40, 8, Rgba([220, 180, 30, 255]));
    let skin_png = encode_rgba_png(&skin);

    let profile_hits = Arc::new(AtomicUsize::new(0));
    let texture_hits = Arc::new(AtomicUsize::new(0));
    let profile_hits_clone = profile_hits.clone();
    let texture_hits_clone = texture_hits.clone();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let base_for_server = base.clone();
    let skin_png_clone = skin_png.clone();

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("");

            if path == "/session/minecraft/profile/11111111222233334444555566667777" {
                profile_hits_clone.fetch_add(1, Ordering::SeqCst);
                let textures_json = serde_json::json!({
                    "textures": {
                        "SKIN": {
                            "url": format!("{base_for_server}/texture/deadbeef12345678")
                        }
                    }
                })
                .to_string();
                let body = serde_json::json!({
                    "id": "11111111222233334444555566667777",
                    "name": "PlayerOne",
                    "properties": [{
                        "name": "textures",
                        "value": BASE64.encode(textures_json.as_bytes())
                    }]
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            } else if path == "/session/minecraft/profile/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" {
                profile_hits_clone.fetch_add(1, Ordering::SeqCst);
                let resp =
                    "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes()).await;
            } else if path == "/session/minecraft/profile/cccccccccccccccccccccccccccccccc" {
                profile_hits_clone.fetch_add(1, Ordering::SeqCst);
                let textures_json = serde_json::json!({ "textures": {} }).to_string();
                let body = serde_json::json!({
                    "id": "cccccccccccccccccccccccccccccccc",
                    "name": "DefaultSkinPlayer",
                    "properties": [{
                        "name": "textures",
                        "value": BASE64.encode(textures_json.as_bytes())
                    }]
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            } else if path == "/session/minecraft/profile/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" {
                profile_hits_clone.fetch_add(1, Ordering::SeqCst);
                let textures_json = serde_json::json!({
                    "textures": {
                        "SKIN": {
                            "url": "https://mc-heads.net/avatar/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/64"
                        }
                    }
                })
                .to_string();
                let body = serde_json::json!({
                    "id": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "properties": [{
                        "name": "textures",
                        "value": BASE64.encode(textures_json.as_bytes())
                    }]
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            } else if path == "/texture/deadbeef12345678" {
                texture_hits_clone.fetch_add(1, Ordering::SeqCst);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    skin_png_clone.len()
                );
                let _ = stream.write_all(header.as_bytes()).await;
                let _ = stream.write_all(&skin_png_clone).await;
            } else {
                let resp =
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        }
    });

    let profile_base = format!("{base}/session/minecraft/profile/");
    let broker = CosmeticImageBroker::new(true);
    let user = sample_user("u1");

    // 1. Valid custom skin fetches profile + texture, renders 64x64 head PNG, and caches it.
    let avatar = broker
        .get_avatar_from_profile_base(Some(&user), &profile_base)
        .await
        .unwrap();
    assert_eq!(avatar.width, AVATAR_OUTPUT_SIZE);
    assert_eq!(avatar.height, AVATAR_OUTPUT_SIZE);
    assert_eq!(avatar.mime_type, "image/png");
    let (_, decoded_bytes) = CosmeticImageBroker::decode_data_url(&avatar.data_url).unwrap();
    let img = image::load_from_memory_with_format(&decoded_bytes, ImageFormat::Png)
        .unwrap()
        .into_rgba8();
    assert_eq!(img.get_pixel(0, 0).0, [220, 180, 30, 255]); // hat pixel
    assert_eq!(img.get_pixel(12, 12).0, [40, 120, 200, 255]); // face pixel

    let _cached = broker
        .get_avatar_from_profile_base(Some(&user), &profile_base)
        .await
        .unwrap();
    assert_eq!(profile_hits.load(Ordering::SeqCst), 1);
    assert_eq!(texture_hits.load(Ordering::SeqCst), 1);

    // 2. 204 No Content (missing profile/skin) returns None and negative-caches.
    let mut missing_user = sample_user("u2");
    missing_user.minecraft_uuid = Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string());
    assert!(
        broker
            .get_avatar_from_profile_base(Some(&missing_user), &profile_base)
            .await
            .is_none()
    );
    assert!(
        broker
            .get_avatar_from_profile_base(Some(&missing_user), &profile_base)
            .await
            .is_none()
    );
    assert_eq!(profile_hits.load(Ordering::SeqCst), 2);

    // 2b. 200 OK with `"textures": {}` (Mojang default skin, no SKIN entry) returns None,
    // makes no texture request, and negative-caches on repeat lookup.
    let mut default_skin_user = sample_user("u2b");
    default_skin_user.minecraft_uuid = Some("cccccccccccccccccccccccccccccccc".to_string());
    assert!(
        broker
            .get_avatar_from_profile_base(Some(&default_skin_user), &profile_base)
            .await
            .is_none()
    );
    assert!(
        broker
            .get_avatar_from_profile_base(Some(&default_skin_user), &profile_base)
            .await
            .is_none()
    );
    assert_eq!(profile_hits.load(Ordering::SeqCst), 3);
    assert_eq!(texture_hits.load(Ordering::SeqCst), 1);

    // 3. Unapproved texture host in profile payload (e.g. mc-heads.net) is rejected.
    let mut hostile_user = sample_user("u3");
    hostile_user.minecraft_uuid = Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string());
    assert!(
        broker
            .get_avatar_from_profile_base(Some(&hostile_user), &profile_base)
            .await
            .is_none()
    );
    assert_eq!(texture_hits.load(Ordering::SeqCst), 1);

    // 4. Disabling external_images clears cache and blocks subsequent fetches.
    broker.set_external_images(false);
    assert_eq!(broker.cache_stats(), (0, 0));
    assert!(
        broker
            .get_avatar_from_profile_base(Some(&user), &profile_base)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn cosmetics_clear_and_drop_cancellation_preserve_new_in_flight_requests() {
    let _policy = PolicyGuard::loopback_enabled();

    let mut skin = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 0]));
    for y in 8..16 {
        for x in 8..16 {
            skin.put_pixel(x, y, Rgba([80, 160, 240, 255]));
        }
    }
    let skin_png = encode_rgba_png(&skin);

    let (first_seen_tx, first_seen_rx) = tokio::sync::oneshot::channel::<()>();
    let (second_seen_tx, second_seen_rx) = tokio::sync::oneshot::channel::<()>();
    let (drop_seen_tx, drop_seen_rx) = tokio::sync::oneshot::channel::<()>();
    let first_seen_tx = Arc::new(Mutex::new(Some(first_seen_tx)));
    let second_seen_tx = Arc::new(Mutex::new(Some(second_seen_tx)));
    let drop_seen_tx = Arc::new(Mutex::new(Some(drop_seen_tx)));

    let (release_second_tx, release_second_rx) = tokio::sync::oneshot::channel::<()>();
    let release_second_rx = Arc::new(tokio::sync::Mutex::new(Some(release_second_rx)));
    let (release_drop_tx, release_drop_rx) = tokio::sync::oneshot::channel::<()>();
    let release_drop_rx = Arc::new(tokio::sync::Mutex::new(Some(release_drop_rx)));

    let profile_count = Arc::new(AtomicUsize::new(0));
    let drop_count = Arc::new(AtomicUsize::new(0));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let base_srv = base.clone();
    let skin_png_srv = skin_png.clone();
    let profile_count_srv = profile_count.clone();
    let drop_count_srv = drop_count.clone();
    let first_seen_srv = first_seen_tx.clone();
    let second_seen_srv = second_seen_tx.clone();
    let drop_seen_srv = drop_seen_tx.clone();
    let release_second_srv = release_second_rx.clone();
    let release_drop_srv = release_drop_rx.clone();

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let base_srv = base_srv.clone();
            let skin_png_srv = skin_png_srv.clone();
            let profile_count_srv = profile_count_srv.clone();
            let drop_count_srv = drop_count_srv.clone();
            let first_seen_srv = first_seen_srv.clone();
            let second_seen_srv = second_seen_srv.clone();
            let drop_seen_srv = drop_seen_srv.clone();
            let release_second_srv = release_second_srv.clone();
            let release_drop_srv = release_drop_srv.clone();

            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("");

                if path == "/session/minecraft/profile/11111111222233334444555566667777" {
                    let seq = profile_count_srv.fetch_add(1, Ordering::SeqCst);
                    if seq == 0 {
                        if let Some(tx) = first_seen_srv.lock().unwrap().take() {
                            let _ = tx.send(());
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    } else if seq == 1 {
                        if let Some(tx) = second_seen_srv.lock().unwrap().take() {
                            let _ = tx.send(());
                        }
                        if let Some(rx) = release_second_srv.lock().await.take() {
                            let _ = rx.await;
                        }
                    }
                    let textures_json = serde_json::json!({
                        "textures": { "SKIN": { "url": format!("{base_srv}/texture/1234abcd") } }
                    })
                    .to_string();
                    let body = serde_json::json!({
                        "id": "11111111222233334444555566667777",
                        "properties": [{
                            "name": "textures",
                            "value": BASE64.encode(textures_json.as_bytes())
                        }]
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else if path == "/session/minecraft/profile/dddddddddddddddddddddddddddddddd" {
                    let seq = drop_count_srv.fetch_add(1, Ordering::SeqCst);
                    if seq == 0 {
                        if let Some(tx) = drop_seen_srv.lock().unwrap().take() {
                            let _ = tx.send(());
                        }
                        if let Some(rx) = release_drop_srv.lock().await.take() {
                            let _ = rx.await;
                        }
                    }
                    let textures_json = serde_json::json!({
                        "textures": { "SKIN": { "url": format!("{base_srv}/texture/1234abcd") } }
                    })
                    .to_string();
                    let body = serde_json::json!({
                        "id": "dddddddddddddddddddddddddddddddd",
                        "properties": [{
                            "name": "textures",
                            "value": BASE64.encode(textures_json.as_bytes())
                        }]
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else if path == "/texture/1234abcd" {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        skin_png_srv.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    let _ = stream.write_all(&skin_png_srv).await;
                }
            });
        }
    });

    let profile_base = format!("{base}/session/minecraft/profile/");
    let broker = Arc::new(CosmeticImageBroker::new(true));
    let user = sample_user("u1");

    // Part A: clear() while generation 0 is in flight, then immediately start generation 1
    // with a coalesced subscriber. Generation 0's teardown must not clobber generation 1.
    let b1 = Arc::clone(&broker);
    let u1 = user.clone();
    let pb1 = profile_base.clone();
    let gen0 = tokio::spawn(async move { b1.get_avatar_from_profile_base(Some(&u1), &pb1).await });

    first_seen_rx.await.unwrap();
    broker.clear();

    let b2 = Arc::clone(&broker);
    let u2 = user.clone();
    let pb2 = profile_base.clone();
    let gen1_leader =
        tokio::spawn(async move { b2.get_avatar_from_profile_base(Some(&u2), &pb2).await });

    second_seen_rx.await.unwrap();

    let b2_sub = Arc::clone(&broker);
    let u2_sub = user.clone();
    let pb2_sub = profile_base.clone();
    let gen1_follower = tokio::spawn(async move {
        b2_sub
            .get_avatar_from_profile_base(Some(&u2_sub), &pb2_sub)
            .await
    });

    assert!(gen0.await.unwrap().is_none());
    let _ = release_second_tx.send(());

    let leader_res = gen1_leader.await.unwrap();
    let follower_res = gen1_follower.await.unwrap();
    assert!(leader_res.is_some());
    assert!(follower_res.is_some());
    assert_eq!(profile_count.load(Ordering::SeqCst), 2);

    // Part B: Aborting/dropping a leader future cleans up its in_flight slot via Drop,
    // so a subsequent caller for the same key succeeds instead of hanging.
    let mut drop_user = sample_user("u_drop");
    drop_user.minecraft_uuid = Some("dddddddddddddddddddddddddddddddd".to_string());

    let bd1 = Arc::clone(&broker);
    let ud1 = drop_user.clone();
    let pbd1 = profile_base.clone();
    let aborted =
        tokio::spawn(async move { bd1.get_avatar_from_profile_base(Some(&ud1), &pbd1).await });

    drop_seen_rx.await.unwrap();
    aborted.abort();
    let _ = aborted.await;
    let _ = release_drop_tx.send(());

    let recovered = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        broker.get_avatar_from_profile_base(Some(&drop_user), &profile_base),
    )
    .await
    .expect("subsequent fetch must not hang on a leaked in_flight entry");
    assert!(recovered.is_some());
}
