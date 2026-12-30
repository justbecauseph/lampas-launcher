use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use lampas_launcher_core::mc_runtime::*;
use lampas_launcher_core::types::{
    GameLogEntry, GameLogLevel, LaunchBlockReason, LauncherConfig, ResourcePackCompatibility,
    SelectedChannel, UserProfile,
};

fn make_jwt(exp_secs: Option<u64>) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let payload_json = match exp_secs {
        Some(e) => format!(r#"{{"sub":"player","exp":{e}}}"#),
        None => r#"{"sub":"player"}"#.to_string(),
    };
    let payload = URL_SAFE_NO_PAD.encode(payload_json.as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(b"signature-bytes-padding-1234567890");
    format!("{header}.{payload}.{sig}")
}

fn make_test_user(uuid: Option<&str>, mc_token: Option<&str>) -> UserProfile {
    UserProfile {
        id: "u1".to_string(),
        name: "PlayerOne".to_string(),
        discord_id: None,
        discord_tag: None,
        minecraft_uuid: uuid.map(str::to_string),
        minecraft_username: Some("PlayerOne".to_string()),
        minecraft_access_token: mc_token.map(str::to_string),
        is_admin: false,
        is_tech: false,
        roles: vec![],
        allowed_channels: vec!["stable".to_string()],
    }
}

fn make_test_config(game_dir: &std::path::Path) -> LauncherConfig {
    LauncherConfig {
        portal_url: "https://lampas.town".to_string(),
        selected_channel: SelectedChannel::Stable,
        allocated_ram_gb: 8.0,
        game_dir: game_dir.to_string_lossy().into_owned(),
        game_dir_configured: Some(true),
        game_dir_preexisting_entries: None,
        java_path: None,
        java_args: None,
        disabled_client_mods: None,
        custom_client_mods: None,
        custom_shader_packs: None,
        custom_resource_packs: None,
        no_sync: None,
        external_images: None,
        discord_presence: None,
        close_on_game_start: None,
        tray_on_game_start: None,
        minimize_to_tray: None,
        skip_auto_join: None,
        separate_music_audio: None,
        token: None,
        refresh_token: None,
        minecraft_access_token: None,
        session_portal_url: None,
    }
}

fn write_zip(path: &std::path::Path, entries: &[(&str, &[u8])]) {
    let file = fs::File::create(path).unwrap();
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default();
    for (name, data) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn test_version_meta_26_2_parsing_and_library_rules() {
    let meta = load_version_meta_26_2().expect("embedded version-meta-26.2.json should parse");
    assert_eq!(meta.version, "26.2");
    assert_eq!(meta.asset_index.id, "32");
    assert!(!meta.libraries.is_empty());

    // ca.weblite:java-objc-bridge:1.1 is osx-only in version-meta-26.2.json
    let objc = meta
        .libraries
        .iter()
        .find(|l| l.name.starts_with("ca.weblite:java-objc-bridge"))
        .expect("java-objc-bridge present");
    assert!(is_library_allowed(objc, "darwin", "arm64"));
    assert!(!is_library_allowed(objc, "win32", "x64"));
    assert!(!is_library_allowed(objc, "linux", "x64"));

    // Native classifier filtering
    let win_native = MavenCoordinate {
        name: "org.lwjgl:lwjgl:3.3.3:natives-windows".to_string(),
        url: None,
        sha1: None,
        rules: None,
        downloads: None,
    };
    assert!(is_library_allowed(&win_native, "win32", "x64"));
    assert!(!is_library_allowed(&win_native, "win32", "arm64"));
    assert!(!is_library_allowed(&win_native, "linux", "x64"));

    let win_arm64 = MavenCoordinate {
        name: "org.lwjgl:lwjgl:3.3.3:natives-windows-arm64".to_string(),
        url: None,
        sha1: None,
        rules: None,
        downloads: None,
    };
    assert!(is_library_allowed(&win_arm64, "win32", "arm64"));
    assert!(!is_library_allowed(&win_arm64, "win32", "x64"));
}

#[test]
fn test_maven_coordinate_and_path() {
    let coord = parse_maven_coordinate("net.fabricmc:fabric-loader:0.19.3").unwrap();
    assert_eq!(
        maven_to_path(&coord).unwrap(),
        "net/fabricmc/fabric-loader/0.19.3/fabric-loader-0.19.3.jar"
    );
    assert!(parse_maven_coordinate("bad..group:art:1.0").is_err());
    assert!(parse_maven_coordinate("only:two").is_err());
}

#[test]
fn test_native_archive_zip_slip_and_zip_bomb_guards() {
    let tmp = TempDir::new().unwrap();

    // 1. Zip-slip rejection
    let slip_zip = tmp.path().join("slip.zip");
    write_zip(&slip_zip, &[("../evil.dll", b"MZ")]);
    let mut budget = NativeExtractionBudget::default();
    let err = extract_native_archive_bounded(&slip_zip, &mut budget).unwrap_err();
    assert!(
        err.to_string().contains(".."),
        "expected zip-slip error, got: {err}"
    );

    // 2. Zip-bomb / entry size cap rejection (> 16 MiB single entry)
    let big_zip = tmp.path().join("big.zip");
    let big_data = vec![0u8; (MAX_NATIVE_ENTRY_BYTES as usize) + 1024];
    write_zip(&big_zip, &[("huge.dll", &big_data)]);
    let mut budget2 = NativeExtractionBudget::default();
    let err2 = extract_native_archive_bounded(&big_zip, &mut budget2).unwrap_err();
    assert!(
        err2.to_string().contains("Transfer limit exceeded"),
        "expected transfer limit error, got: {err2}"
    );

    // 3. Valid native extraction
    let ok_zip = tmp.path().join("ok.zip");
    write_zip(
        &ok_zip,
        &[
            ("lwjgl.dll", b"native-bytes"),
            ("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0"),
        ],
    );
    let mut budget3 = NativeExtractionBudget::default();
    let extracted = extract_native_archive_bounded(&ok_zip, &mut budget3).unwrap();
    assert_eq!(extracted.len(), 1);
    assert_eq!(extracted["lwjgl.dll"].0, "lwjgl.dll");
}

#[test]
fn test_jwt_expiry_validation_and_launch_identity() {
    let now_ms: u64 = 1_700_000_000_000;
    // Valid token (exp 120s in future)
    let valid_jwt = make_jwt(Some(1_700_000_120));
    assert_eq!(minecraft_token_problem(Some(&valid_jwt), now_ms), None);

    // Within 60s skew (exp 30s in past) -> still accepted
    let skew_jwt = make_jwt(Some(1_699_999_970));
    assert_eq!(minecraft_token_problem(Some(&skew_jwt), now_ms), None);

    // Expired beyond 60s skew (exp 120s in past) -> Expired
    let expired_jwt = make_jwt(Some(1_699_999_880));
    assert_eq!(
        minecraft_token_problem(Some(&expired_jwt), now_ms),
        Some(TokenProblem::Expired)
    );

    // Missing / malformed -> Missing
    assert_eq!(
        minecraft_token_problem(Some("not-a-jwt"), now_ms),
        Some(TokenProblem::Missing)
    );

    // Unlinked account -> LaunchBlockReason::Link
    let unlinked = make_test_user(None, Some(&valid_jwt));
    assert_eq!(
        resolve_launch_identity(&unlinked, None, now_ms),
        Err(LaunchBlockReason::Link)
    );

    // Linked + valid -> Ok
    let linked = make_test_user(
        Some("12345678-1234-1234-1234-1234567890ab"),
        Some(&valid_jwt),
    );
    let id = resolve_launch_identity(&linked, None, now_ms).unwrap();
    assert_eq!(id.username, "PlayerOne");

    // Linked + expired -> LaunchBlockReason::Expired (no offline fallback)
    let expired_user = make_test_user(
        Some("12345678-1234-1234-1234-1234567890ab"),
        Some(&expired_jwt),
    );
    assert_eq!(
        resolve_launch_identity(&expired_user, None, now_ms),
        Err(LaunchBlockReason::Expired)
    );
}

#[test]
fn test_pack_mcmeta_88_0_compatibility() {
    let tmp = TempDir::new().unwrap();
    let game_fmt = game_resource_pack_format(Some("26.2"));
    assert_eq!(game_fmt, Some((88, 0)));

    let compat_zip = tmp.path().join("compat.zip");
    write_zip(
        &compat_zip,
        &[(
            "pack.mcmeta",
            br#"{"pack":{"description":"Test","min_format":[88,0],"max_format":[88,0]}}"#,
        )],
    );
    assert_eq!(
        resource_pack_compatibility(&compat_zip, game_fmt),
        ResourcePackCompatibility::Compatible
    );

    let old_zip = tmp.path().join("old.zip");
    write_zip(
        &old_zip,
        &[(
            "pack.mcmeta",
            br#"{"pack":{"description":"Old","pack_format":34}}"#,
        )],
    );
    assert_eq!(
        resource_pack_compatibility(&old_zip, game_fmt),
        ResourcePackCompatibility::Old
    );

    let new_zip = tmp.path().join("new.zip");
    write_zip(
        &new_zip,
        &[(
            "pack.mcmeta",
            br#"{"pack":{"description":"New","min_format":[90,0],"max_format":[91,0]}}"#,
        )],
    );
    assert_eq!(
        resource_pack_compatibility(&new_zip, game_fmt),
        ResourcePackCompatibility::New
    );
}

#[test]
fn test_options_txt_resource_packs_edits() {
    let tmp = TempDir::new().unwrap();
    let game_dir = tmp.path();
    fs::write(
        game_dir.join("options.txt"),
        "fov:0.0\nresourcePacks:[\"vanilla\",\"file/server.zip\"]\n",
    )
    .unwrap();

    // Turning on a custom pack places it below server.zip (before it in list)
    set_resource_pack_selected(
        game_dir,
        "custom.zip",
        true,
        &["server.zip".to_string()],
        true,
    )
    .unwrap();

    let selected = read_selected_resource_packs(game_dir).unwrap().unwrap();
    assert_eq!(
        selected,
        vec!["vanilla", "file/custom.zip", "file/server.zip"]
    );

    let options_text = fs::read_to_string(game_dir.join("options.txt")).unwrap();
    assert!(options_text.contains("incompatibleResourcePacks:[\"file/custom.zip\"]"));

    // Reconcile preserves user pack and removes old managed pack
    let reconciled = reconcile_resource_packs(
        &selected,
        &["file/new_server.zip".to_string()],
        &["file/server.zip".to_string()],
    );
    assert_eq!(
        reconciled,
        vec!["vanilla", "file/custom.zip", "file/new_server.zip"]
    );
}

#[test]
fn test_utf8_process_log_framer_and_bounded_batch_transport() {
    // 1. Split 4-byte UTF-8 emoji across two chunks + secret sanitization + 16 KiB line cap
    let entries = Arc::new(Mutex::new(Vec::<GameLogEntry>::new()));
    let entries_cb = Arc::clone(&entries);
    let mut framer = ProcessLogFramer::new(
        GameLogLevel::Info,
        move |entry| entries_cb.lock().unwrap().push(entry),
        Some(ProcessLogFramerOptions {
            max_line_length: 128,
        }),
    );

    let full_line = "Hello 🦀 --accessToken supersecret123\n";
    let bytes = full_line.as_bytes();
    // Split right in the middle of the 4-byte '🦀' (index 8)
    framer.push_chunk(&bytes[..8]);
    framer.push_chunk(&bytes[8..]);

    // Oversized line (> 128 bytes)
    let long_line = format!("{}\n", "A".repeat(200));
    framer.push_chunk(long_line.as_bytes());
    framer.finish_once();

    let collected = entries.lock().unwrap();
    assert_eq!(collected.len(), 2);
    assert!(collected[0].message.contains("🦀"));
    assert!(collected[0].message.contains("--accessToken [REDACTED]"));
    assert!(!collected[0].message.contains("supersecret123"));
    assert_eq!(collected[1].message, DISCARDED_LOG_RECORD);

    // 2. BoundedLogBatchTransport ring drop + ACK flow control
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let dispatched_cb = Arc::clone(&dispatched);
    let transport = BoundedLogBatchTransport::new(
        Arc::new(move |batch| {
            dispatched_cb.lock().unwrap().push(batch);
            true
        }),
        Some(LogBatchTransportOptions {
            interval_ms: 50,
            max_batch_size: 2,
            max_batch_bytes: 64 * 1024,
            max_queue_capacity: 3,
            max_queue_bytes: 2 * 1024 * 1024,
        }),
    );

    for i in 0..5 {
        transport.push(GameLogEntry {
            timestamp: "12:00:00".to_string(),
            level: GameLogLevel::Info,
            message: format!("msg-{i}"),
        });
    }
    // First batch of 2 dispatched immediately at push #2; remaining 3 in queue -> capacity 3 drops 0?
    // Wait: at push #2, 2 dispatched (in_flight=true); push #2, #3, #4 stay in queue (3 items, 0 dropped).
    // Push #5 drops oldest queued ("msg-2") so queue has msg-3, msg-4, msg-5? Wait: 0..5 is 5 items:
    // push 0 (q=1), push 1 (q=2 -> dispatch batch 1: msg-0, msg-1), push 2 (q=1), push 3 (q=2), push 4 (q=3).
    // Push 1 more to trigger drop:
    transport.push(GameLogEntry {
        timestamp: "12:00:00".to_string(),
        level: GameLogLevel::Info,
        message: "msg-5".to_string(),
    });
    assert_eq!(transport.dropped_count(), 1);
    transport.on_ack(1);
    assert_eq!(dispatched.lock().unwrap().len(), 2);
    assert_eq!(dispatched.lock().unwrap()[1].dropped, 1);

    // 3. GameStartWatcher
    let started_count = Arc::new(AtomicUsize::new(0));
    let sc = Arc::clone(&started_count);
    let watcher = GameStartWatcher::new(move || {
        sc.fetch_add(1, Ordering::SeqCst);
    });
    watcher.on_entry(&GameLogEntry {
        timestamp: "12:00:00".to_string(),
        level: GameLogLevel::Info,
        message: "[12:00:00] [Render thread/INFO]: Sound engine started".to_string(),
    });
    watcher.on_entry(&GameLogEntry {
        timestamp: "12:00:01".to_string(),
        level: GameLogLevel::Info,
        message: "[12:00:01] [Render thread/INFO]: Error starting SoundSystem".to_string(),
    });
    assert_eq!(started_count.load(Ordering::SeqCst), 1);
}

#[test]
fn test_launch_secrets_argfile_and_crash_scrubbing() {
    let tmp = TempDir::new().unwrap();
    let args = vec!["--accessToken".to_string(), "secret_tok".to_string()];
    let af = write_launch_argfile(&args, Some(tmp.path())).unwrap();
    assert!(af.path.exists());
    let content = fs::read_to_string(&af.path).unwrap();
    assert!(content.contains("\"secret_tok\""));
    af.dispose();
    assert!(!tmp.path().read_dir().unwrap().any(|_| true));

    let crash_dir = tmp.path().join("crash-reports");
    fs::create_dir_all(&crash_dir).unwrap();
    let crash_log = crash_dir.join("hs_err_pid1234.log");
    fs::write(
        &crash_log,
        "Command Line: --accessToken my_secret_jwt_token --userType msa\n",
    )
    .unwrap();
    let scrubbed = scrub_jvm_crash_files(tmp.path());
    assert_eq!(scrubbed, 1);
    let after = fs::read_to_string(&crash_log).unwrap();
    assert!(after.contains("--accessToken [REDACTED]"));
    assert!(!after.contains("my_secret_jwt_token"));
}

#[tokio::test]
async fn test_detached_spawn_session_adoption_and_kill() {
    let tmp = TempDir::new().unwrap();
    let user_data = tmp.path().join("userdata");
    let game_dir = tmp.path().join("game");
    fs::create_dir_all(&user_data).unwrap();
    fs::create_dir_all(&game_dir).unwrap();

    // Spawn a real detached long-lived child process carrying the session marker
    let session_id = new_game_session_id();
    let marker = session_marker_arg(&session_id);

    #[cfg(windows)]
    let mut child = {
        let cmd_exe = PathBuf::from(r"C:\Windows\System32\cmd.exe");
        // /c echo <marker> >nul & ping -n 30 127.0.0.1 >nul keeps the marker on cmd.exe's command line
        spawn_detached_process(
            &cmd_exe,
            &[
                "/c".to_string(),
                format!("echo {marker} >nul & ping -n 30 127.0.0.1 >nul"),
            ],
            &game_dir,
            false,
        )
        .unwrap()
    };
    #[cfg(unix)]
    let mut child = {
        spawn_detached_process(
            Path::new("/bin/sh"),
            &["-c".to_string(), format!("sleep 30 # {marker}")],
            &game_dir,
            false,
        )
        .unwrap()
    };

    let pid = child.id().expect("spawned child must have PID");
    let sys_probe = SystemProcessProbe;
    let start_ms = sys_probe.read_process_start_time_ms(pid);
    let exe_name = sys_probe.read_executable_name(pid);
    write_game_session(
        &user_data,
        &GameSessionRecord {
            version: 1,
            pid,
            session_id: session_id.clone(),
            started_at: "1700000000".to_string(),
            game_dir: game_dir.to_string_lossy().into_owned(),
            process_start_time_ms: start_ms,
            executable_name: exe_name,
        },
    )
    .unwrap();

    let runner = GameRunner::new(Arc::new(SystemProcessProbe)).with_timings(50, 50, 2);
    assert!(!runner.is_process_running());
    let exited = Arc::new(AtomicBool::new(false));
    let exited_cb = Arc::clone(&exited);

    let adopted = runner
        .adopt_running_game(
            &user_data,
            &game_dir,
            |_| {},
            move |_| {
                exited_cb.store(true, Ordering::SeqCst);
            },
        )
        .await;
    assert_eq!(
        adopted,
        Some(pid),
        "should adopt detached child with matching marker"
    );
    assert!(runner.is_game_running());
    assert!(runner.is_process_running());

    // Kill the adopted process and wait for exit callback
    runner.kill_game(3000).await;
    let _ = child.wait().await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        exited.load(Ordering::SeqCst),
        "adoption poll should detect exit"
    );
    assert!(!runner.is_game_running());
    assert!(!runner.is_process_running());
}

#[test]
fn test_client_content_managers_and_server_address() {
    assert!(is_valid_server_address("play.lampas.town"));
    assert!(is_valid_server_address("play.lampas.town:25565"));
    assert!(is_valid_server_address("[::1]:25565"));
    assert!(!is_valid_server_address("https://play.lampas.town"));
    assert!(!is_valid_server_address("play.lampas.town:99999"));

    let tmp = TempDir::new().unwrap();
    let game_dir = tmp.path().join("game");
    let src_dir = tmp.path().join("src");
    fs::create_dir_all(&game_dir).unwrap();
    fs::create_dir_all(&src_dir).unwrap();

    let jar_src = src_dir.join("cool-mod.jar");
    fs::write(&jar_src, b"PK\x03\x04fakejar").unwrap();

    let mut cfg = make_test_config(&game_dir);
    let added = ClientModManager::add(&mut cfg, &[jar_src]).unwrap();
    assert_eq!(added.len(), 1);
    assert!(added[0].enabled);
    assert!(game_dir.join("mods").join("cool-mod.jar").exists());

    let disabled = ClientModManager::set_enabled(&mut cfg, "cool-mod.jar", false).unwrap();
    assert!(!disabled[0].enabled);
    assert!(game_dir.join("mods").join("cool-mod.jar.disabled").exists());

    let removed = ClientModManager::remove(&mut cfg, "cool-mod.jar").unwrap();
    assert!(removed.is_empty());
    assert!(!game_dir.join("mods").join("cool-mod.jar.disabled").exists());
}

struct MockPidReuseProbe {
    alive: bool,
    cmdline: Option<String>,
    start_ms: Option<u64>,
    exe_name: Option<String>,
    terminated: AtomicBool,
}

impl ProcessProbe for MockPidReuseProbe {
    fn is_alive(&self, _pid: u32) -> bool {
        self.alive
    }
    fn read_command_line(&self, _pid: u32) -> Option<String> {
        self.cmdline.clone()
    }
    fn terminate(&self, _pid: u32, _force: bool) {
        self.terminated.store(true, Ordering::SeqCst);
    }
    fn read_process_start_time_ms(&self, _pid: u32) -> Option<u64> {
        self.start_ms
    }
    fn read_executable_name(&self, _pid: u32) -> Option<String> {
        self.exe_name.clone()
    }
}

#[test]
fn test_pid_reuse_mismatch_rejects_adoption() {
    let sid = "0123456789abcdef0123456789abcdef".to_string();
    let rec = GameSessionRecord {
        version: 1,
        pid: 4242,
        session_id: sid.clone(),
        started_at: "1700000000".to_string(),
        game_dir: "/tmp/game".to_string(),
        process_start_time_ms: Some(1_700_000_000_000),
        executable_name: Some("javaw.exe".to_string()),
    };
    let marker = session_marker_arg(&sid);

    // 1. Wrong executable name -> Mismatch
    let wrong_exe = MockPidReuseProbe {
        alive: true,
        cmdline: Some(format!("notepad.exe {marker}")),
        start_ms: Some(1_700_000_000_500),
        exe_name: Some("notepad.exe".to_string()),
        terminated: AtomicBool::new(false),
    };
    assert_eq!(
        classify_game_session(&rec, &wrong_exe),
        GameSessionVerdict::Mismatch
    );

    // 2. Start time drifted beyond tolerance (PID reused later) -> Mismatch
    let wrong_start = MockPidReuseProbe {
        alive: true,
        cmdline: Some(format!("javaw.exe {marker}")),
        start_ms: Some(1_700_000_060_000),
        exe_name: Some("javaw.exe".to_string()),
        terminated: AtomicBool::new(false),
    };
    assert_eq!(
        classify_game_session(&rec, &wrong_start),
        GameSessionVerdict::Mismatch
    );

    // 3. Matching exe, start time, and marker -> Adoptable
    let ok_probe = MockPidReuseProbe {
        alive: true,
        cmdline: Some(format!("javaw.exe {marker}")),
        start_ms: Some(1_700_000_001_000),
        exe_name: Some("javaw.exe".to_string()),
        terminated: AtomicBool::new(false),
    };
    assert_eq!(
        classify_game_session(&rec, &ok_probe),
        GameSessionVerdict::Adoptable
    );
}

#[test]
fn test_jvm_arg_injection_and_server_address_validation() {
    let dangerous = [
        "-javaagent:evil.jar",
        "-agentpath:evil.dll",
        "-agentlib:jdwp",
        "-XX:OnError=calc.exe",
        "-Xbootclasspath/a:evil.jar",
        "--patch-module=java.base=evil",
        "-cp",
        "-jar",
        "@/tmp/evil",
        "-Dfoo=@/tmp/evil",
        "-Dlampas.launcher.session=fake",
        "-Dfoo=bar\0baz",
    ];
    for arg in dangerous {
        let res = classify_java_args(&[arg.to_string()]);
        assert!(
            res.has_launch_target_override,
            "expected '{arg}' to be rejected"
        );
    }

    let safe = classify_java_args(&[
        "-XX:+UseZGC".to_string(),
        "-Xms2G".to_string(),
        "-Dfile.encoding=UTF-8".to_string(),
    ]);
    assert!(!safe.has_launch_target_override);

    assert!(!is_valid_server_address("-quickPlayMultiplayer"));
    assert!(!is_valid_server_address("play.lampas.town\n--evil"));
}

#[test]
fn test_runtime_url_allowlist_and_ssrf_guard() {
    use lampas_launcher_core::mc_runtime::internal::validate_runtime_url;

    assert!(
        validate_runtime_url("https://meta.fabricmc.net/v2/versions/loader/26.2/0.19.3").is_ok()
    );
    assert!(validate_runtime_url("https://libraries.minecraft.net/com/mojang/test.jar").is_ok());
    assert!(validate_runtime_url("http://127.0.0.1:8080/v2/versions").is_ok());

    assert!(validate_runtime_url("http://meta.fabricmc.net/v2/versions").is_err());
    assert!(validate_runtime_url("https://169.254.169.254/latest/meta-data").is_err());
    assert!(validate_runtime_url("https://10.0.0.1/secret").is_err());
    assert!(validate_runtime_url("https://evil.example.com/payload.jar").is_err());
}

#[test]
fn test_zip_entry_read_rejects_traversal_and_oversized() {
    use lampas_launcher_core::mc_runtime::client_content::read_zip_entry;

    let tmp = TempDir::new().unwrap();
    let zip_path = tmp.path().join("pack.zip");
    write_zip(&zip_path, &[("pack.mcmeta", b"0123456789abcdef")]);

    assert!(read_zip_entry(&zip_path, "../pack.mcmeta", 1024).is_none());
    assert!(read_zip_entry(&zip_path, "pack.mcmeta", 8).is_none());
    assert_eq!(
        read_zip_entry(&zip_path, "pack.mcmeta", 16).unwrap(),
        b"0123456789abcdef"
    );
}

fn make_launch_arg_options(ram_gb: f64, custom_java_args: Vec<String>) -> LaunchArgumentOptions {
    use lampas_launcher_core::types::{LoaderSpec, MinecraftRuntimeDefinition};

    LaunchArgumentOptions {
        game_dir: std::path::PathBuf::from("/tmp/lampas-game"),
        ram_gb,
        runtime: MinecraftRuntimeDefinition {
            minecraft: "26.2".to_string(),
            loader: LoaderSpec {
                loader_type: "fabric".to_string(),
                version: "0.19.3".to_string(),
            },
        },
        asset_index: "26.2".to_string(),
        username: "PlayerOne".to_string(),
        uuid: "00000000-0000-0000-0000-000000000001".to_string(),
        token: "mc-token".to_string(),
        custom_java_args,
        main_class: "net.fabricmc.loader.impl.launch.knot.KnotClient".to_string(),
        classpath_string: "fabric.jar".to_string(),
        auto_connect_server: None,
        session_id: None,
        music_audio_port: None,
    }
}

#[test]
fn test_build_launch_argument_parts_fractional_and_integer_ram() {
    let frac = build_launch_argument_parts(&make_launch_arg_options(4.5, vec![])).unwrap();
    assert_eq!(frac.jvm[0], "-Xmx4608M");
    assert_eq!(frac.jvm[1], "-Xms2G");

    let small_frac = build_launch_argument_parts(&make_launch_arg_options(1.5, vec![])).unwrap();
    assert_eq!(small_frac.jvm[0], "-Xmx1536M");
    assert_eq!(small_frac.jvm[1], "-Xms1536M");

    let exact = build_launch_argument_parts(&make_launch_arg_options(4.0, vec![])).unwrap();
    assert_eq!(exact.jvm[0], "-Xmx4G");
    assert_eq!(exact.jvm[1], "-Xms2G");
}

#[test]
fn test_build_launch_argument_parts_rejects_privileged_java_args() {
    let opts = make_launch_arg_options(4.0, vec!["-Dcustom.unreviewed=value".to_string()]);
    let err = build_launch_argument_parts(&opts).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("privileged"),
        "expected privileged rejection error, got: {msg}"
    );
}

#[test]
fn test_tail_log_file_recovers_from_non_utf8_bytes() {
    let tmp = TempDir::new().unwrap();
    let log_path = tmp.path().join("latest.log");
    let initial = b"first line\n\xff\xfe\xfd invalid utf8\nthird line\n";
    fs::write(&log_path, initial).unwrap();

    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let lines_cb = Arc::clone(&lines);
    let offset = game_runner::tail_log_file(&log_path, 0, &move |entry| {
        lines_cb.lock().unwrap().push(entry.message);
    })
    .unwrap();

    assert_eq!(offset, initial.len() as u64);
    {
        let collected = lines.lock().unwrap();
        assert_eq!(collected.len(), 3);
        assert_eq!(collected[0], "first line");
        assert!(collected[1].contains('\u{FFFD}'));
        assert!(collected[1].contains("invalid utf8"));
        assert_eq!(collected[2], "third line");
    }

    let appended = b"fourth line\n";
    let mut file = fs::OpenOptions::new().append(true).open(&log_path).unwrap();
    file.write_all(appended).unwrap();
    drop(file);

    let lines_cb2 = Arc::clone(&lines);
    let offset2 = game_runner::tail_log_file(&log_path, offset, &move |entry| {
        lines_cb2.lock().unwrap().push(entry.message);
    })
    .unwrap();

    assert_eq!(offset2, (initial.len() + appended.len()) as u64);
    let collected = lines.lock().unwrap();
    assert_eq!(collected.len(), 4);
    assert_eq!(collected[3], "fourth line");
}

#[test]
fn tail_log_file_bounds_long_lines() {
    use lampas_launcher_core::mc_runtime::game_runner::tail_log_file;
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("latest.log");
    let mut data = vec![b'a'; 100_000];
    data.push(b'\n');
    data.extend_from_slice(b"short line\n");
    fs::write(&path, &data).unwrap();
    let lines: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let off = tail_log_file(&path, 0, &|e| lines.lock().unwrap().push(e.message));
    assert_eq!(off, Some(data.len() as u64));
    let lines = lines.into_inner().unwrap();
    assert!(lines.len() > 2);
    assert!(lines.iter().all(|l| l.len() <= 16 * 1024));
    assert_eq!(lines.last().unwrap(), "short line");
}
