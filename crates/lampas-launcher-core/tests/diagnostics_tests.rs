use std::collections::HashSet;
use std::io::{Cursor, Read};
use std::path::Path;
use std::time::{Duration, SystemTime};

use lampas_launcher_core::diagnostics::{
    DiagnosticBundleLimits, DiagnosticFileKind, DiagnosticMetadata, ScrubContext,
    assemble_diagnostic_bundle_with_options, parse_gpu_from_log_text, parse_proc_meminfo_total_mb,
    scrub_diagnostic_line, scrub_diagnostic_text, upload_diagnostic_zip_with_client,
    write_diagnostic_zip,
};
use lampas_launcher_core::policy_config::privacy::DISCARDED_LOG_RECORD;
use lampas_launcher_core::policy_config::{DevelopmentPortalPolicy, PortalPolicy};
use lampas_launcher_core::types::{
    CustomClientMod, CustomResourcePack, CustomShaderPack, LAUNCHER_VERSION, LauncherConfig,
    SelectedChannel,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zip::ZipArchive;

static PORTAL_POLICY_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn sample_config(game_dir: &Path) -> LauncherConfig {
    LauncherConfig {
        portal_url: "https://dev.lampas.town".to_string(),
        selected_channel: SelectedChannel::Beta,
        allocated_ram_gb: 6.0,
        game_dir: game_dir.to_string_lossy().into_owned(),
        game_dir_configured: Some(true),
        game_dir_preexisting_entries: None,
        java_path: Some(r"C:\Users\SecretPlayer\jdk-25\bin\javaw.exe".to_string()),
        java_args: Some("-DsecretProp=should-never-appear-in-metadata".to_string()),
        disabled_client_mods: Some(vec!["opt-mod-a".to_string()]),
        custom_client_mods: Some(vec![CustomClientMod {
            filename: "my-custom-mod.jar".to_string(),
            enabled: true,
            added_at: "2026-12-18T00:00:00Z".to_string(),
            size: 1234,
        }]),
        custom_shader_packs: Some(vec![CustomShaderPack {
            filename: "complementary.zip".to_string(),
            added_at: "2026-12-18T00:00:00Z".to_string(),
            size: 5678,
        }]),
        custom_resource_packs: Some(vec![CustomResourcePack {
            filename: "faithful.zip".to_string(),
            added_at: "2026-12-18T00:00:00Z".to_string(),
            size: 9012,
        }]),
        no_sync: Some(false),
        external_images: Some(true),
        discord_presence: Some(true),
        close_on_game_start: Some(false),
        tray_on_game_start: Some(true),
        minimize_to_tray: Some(false),
        skip_auto_join: Some(true),
        separate_music_audio: Some(true),
        token: Some("secret-portal-token-never-bundle".to_string()),
        refresh_token: Some("secret-refresh-token-never-bundle".to_string()),
        minecraft_access_token: Some("secret-mc-token-never-bundle".to_string()),
        session_portal_url: Some("https://dev.lampas.town".to_string()),
    }
}

#[test]
fn line_by_line_redaction_handles_files_over_64kib_and_oversized_single_line() {
    let ctx = ScrubContext::new(
        vec![r"C:\Users\Alice".to_string()],
        vec!["Alice".to_string()],
    );
    let mut big_log = String::new();
    for i in 0..1500 {
        big_log.push_str(&format!(
            "[12:00:00] [main/INFO]: Normal diagnostic line #{i} connecting to play.lampas.town\n"
        ));
    }
    big_log.push_str(
        "[12:00:01] [main/INFO]: Authorization: Bearer supersecretjwtvalue\n\
         [12:00:02] [main/INFO]: Launch --accessToken mc_secret_9876543210 --version 26.2\n\
         [12:00:03] [main/INFO]: Final marker line preserved\n",
    );
    assert!(big_log.len() > 100 * 1024);

    let scrubbed = scrub_diagnostic_text(&big_log, DiagnosticFileKind::LauncherLog, &ctx);
    assert!(!scrubbed.contains(DISCARDED_LOG_RECORD));
    assert!(scrubbed.contains("Normal diagnostic line #0 connecting to play.lampas.town"));
    assert!(scrubbed.contains("Final marker line preserved"));
    assert!(!scrubbed.contains("supersecretjwtvalue"));
    assert!(!scrubbed.contains("mc_secret_9876543210"));
    assert!(scrubbed.contains("[REDACTED]"));

    // An absurdly long single line (> 64 KiB) is safely truncated and scrubbed without discarding.
    let huge_line = format!(
        "[INFO] --accessToken verysecret123 {}",
        "a".repeat(80 * 1024)
    );
    let scrubbed_line = scrub_diagnostic_line(&huge_line, &ctx);
    assert!(!scrubbed_line.contains(DISCARDED_LOG_RECORD));
    assert!(!scrubbed_line.contains("verysecret123"));
    assert!(scrubbed_line.ends_with("...[truncated]"));
}

#[test]
fn chat_continuation_with_bracket_prefix_is_dropped_until_next_timestamp() {
    let ctx = ScrubContext::default();
    let log = "\
[12:00:01] [Render thread/INFO]: [CHAT] <Alice> hi
[not a timestamp] leaked continuation
[12:00:02] [Render thread/INFO]: Kept line
";
    let scrubbed = scrub_diagnostic_text(log, DiagnosticFileKind::LatestLog, &ctx);
    assert!(!scrubbed.contains("leaked continuation"));
    assert!(scrubbed.contains("Kept line"));
}

#[test]
fn extra_secret_keys_are_redacted_with_colon_and_equals() {
    let ctx = ScrubContext::default();
    for line in [
        "access_token=abc123secret",
        "refresh_token: abc123secret",
        "client_secret = abc123secret",
        "api_key=abc123secret",
        "password: abc123secret",
        "code_verifier=abc123secret",
    ] {
        let out = scrub_diagnostic_line(line, &ctx);
        assert!(!out.contains("abc123secret"), "leaked in {line:?}: {out:?}");
    }
}

#[test]
fn hs_err_pid_strips_environment_variables_section_and_preserves_rest() {
    let ctx = ScrubContext::new(vec!["/home/bob".to_string()], vec!["bob".to_string()]);
    let hs_err = "\
# A fatal error has been detected by the Java Runtime Environment:
#  SIGSEGV (0xb) at pc=0x00007fff12345678, pid=12345, tid=67890

---------------  P R O C E S S  ---------------

Command Line: --accessToken tok_secret_value -Xmx6G net.fabricmc.loader.impl.launch.knot.KnotClient

Environment Variables:
PATH=/home/bob/.local/bin:/usr/bin
LAMPAS_KB_TOKEN=super_secret_kb_token
AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY
CUSTOM_MULTI=line1
still_in_env_value

Signal Handlers:
SIGSEGV: [libjvm.so+0x1234], sa_mask[0]=11100100

---------------  S Y S T E M  ---------------
OS: Linux /home/bob/game
";

    let scrubbed = scrub_diagnostic_text(hs_err, DiagnosticFileKind::HsErrLog, &ctx);
    assert!(scrubbed.contains("SIGSEGV (0xb)"));
    assert!(scrubbed.contains("[Environment variables redacted]"));
    assert!(!scrubbed.contains("LAMPAS_KB_TOKEN"));
    assert!(!scrubbed.contains("super_secret_kb_token"));
    assert!(!scrubbed.contains("AWS_SECRET_ACCESS_KEY"));
    assert!(!scrubbed.contains("still_in_env_value"));
    assert!(!scrubbed.contains("tok_secret_value"));
    assert!(scrubbed.contains("Signal Handlers:"));
    assert!(scrubbed.contains("S Y S T E M"));
    assert!(!scrubbed.contains("/home/bob"));
}

#[test]
fn latest_log_strips_chat_lines_including_whispers_and_continuations() {
    let ctx = ScrubContext::default();
    let log = "\
[12:00:00] [Render thread/INFO]: Setting user: Steve
[12:00:01] [Render thread/INFO]: [CHAT] <Alice> hey everyone
[12:00:02] [Render thread/INFO]: [CHAT] Bob whispers to you: meet at secret base
multiline whisper secret continuation
[12:00:03] [Render thread/INFO]: OpenGL: NVIDIA GeForce RTX 4070/PCIe/SSE2
[12:00:04] [Render thread/INFO]: [System] [CHAT] Private server whisper
[12:00:05] [Render thread/INFO]: Sound engine started
";

    let scrubbed = scrub_diagnostic_text(log, DiagnosticFileKind::LatestLog, &ctx);
    assert!(scrubbed.contains("Setting user: Steve"));
    assert!(scrubbed.contains("OpenGL: NVIDIA GeForce RTX 4070/PCIe/SSE2"));
    assert!(scrubbed.contains("Sound engine started"));
    assert!(!scrubbed.contains("[CHAT]"));
    assert!(!scrubbed.contains("whispers to you"));
    assert!(!scrubbed.contains("secret base"));
    assert!(!scrubbed.contains("multiline whisper"));
    assert!(!scrubbed.contains("Private server whisper"));
}

#[test]
fn scrubs_os_usernames_paths_ips_and_non_jwt_tokens_while_preserving_hostnames() {
    let ctx = ScrubContext::new(
        vec![
            r"C:\Users\MarkDev".to_string(),
            "/home/linuxdev".to_string(),
        ],
        vec!["MarkDev".to_string(), "linuxdev".to_string()],
    );

    let input = "\
WinPath=C:\\Users\\MarkDev\\AppData\\Roaming\\.minecraft-lampas
WinFwd=C:/Users/OtherPerson/Desktop/file.txt
WinEscaped={\"dir\":\"C:\\\\Users\\\\JsonUser\\\\mods\"}
UnixPath=/home/linuxdev/.config/lampas
MacPath=/Users/MacPerson/Library/Application Support/lampas
EnvUser=Running as MarkDev on host
HostOk=Connecting to play.lampas.town and https://dev.lampas.town/api/v1/status?secret=1
Ipv4=Connecting to 203.0.113.42:25565 from 192.168.1.55 and 127.0.0.1
Ipv6Full=Peer 2001:0db8:85a3:0000:0000:8a2e:0370:7334 connected
Ipv6Short=Peer [2001:db8::1]:25565 and fe80::1ff:fe23:4567:890a%eth0 and ::ffff:192.0.2.128 and ::1
KeepVersion=Windows 10.0.22631.4000 Minecraft 1.21.4 std::io::Error at 12:34:56
DiscordTok=MTIzNDU2Nzg5MDEyMzQ1Njc4OTAxMjM0.AbCdEf.0123456789abcdef0123456789abcdef0123
DiscordMfa=mfa.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123
XblTok=XBL3.0 x=1234567890;eyFakeXblTokenPayloadHere12345
LegacyMc=token:abcdef1234567890abcdef:11111111-2222-3333-4444-555555555555
CliTok=--accessToken my_raw_mc_access_token --uuid 0000
ArrTok=[\"--accessToken\", \"array_mc_token\"]
KvTok=xsts_token=secret_xsts_val mc_token=secret_mc_val
MsOauth=M.C512_BAY.U.abcdef0123456789abcdef0123456789
";

    let scrubbed = scrub_diagnostic_text(input, DiagnosticFileKind::LauncherLog, &ctx);

    // Paths & usernames scrubbed
    assert!(!scrubbed.contains("MarkDev"));
    assert!(!scrubbed.contains("OtherPerson"));
    assert!(!scrubbed.contains("JsonUser"));
    assert!(!scrubbed.contains("linuxdev"));
    assert!(!scrubbed.contains("MacPerson"));

    // Hostnames, timestamps, versions, and Rust paths preserved
    assert!(scrubbed.contains("play.lampas.town"));
    assert!(scrubbed.contains("https://dev.lampas.town/api/v1/status?redacted"));
    assert!(scrubbed.contains("10.0.22631.4000"));
    assert!(scrubbed.contains("1.21.4"));
    assert!(scrubbed.contains("std::io::Error"));
    assert!(scrubbed.contains("12:34:56"));

    // Numeric IPs scrubbed
    assert!(!scrubbed.contains("203.0.113.42"));
    assert!(!scrubbed.contains("192.168.1.55"));
    assert!(!scrubbed.contains("127.0.0.1"));
    assert!(!scrubbed.contains("2001:0db8:85a3"));
    assert!(!scrubbed.contains("2001:db8::1"));
    assert!(!scrubbed.contains("fe80::1ff"));
    assert!(!scrubbed.contains("192.0.2.128"));
    assert!(!scrubbed.contains("and ::1"));

    // Non-JWT tokens scrubbed
    assert!(!scrubbed.contains("MTIzNDU2Nzg5MDEyMzQ1Njc4OTAxMjM0"));
    assert!(!scrubbed.contains("mfa.0123456789"));
    assert!(!scrubbed.contains("eyFakeXblTokenPayloadHere12345"));
    assert!(!scrubbed.contains("abcdef1234567890abcdef"));
    assert!(!scrubbed.contains("my_raw_mc_access_token"));
    assert!(!scrubbed.contains("array_mc_token"));
    assert!(!scrubbed.contains("secret_xsts_val"));
    assert!(!scrubbed.contains("secret_mc_val"));
    assert!(!scrubbed.contains("M.C512_BAY"));
}

#[test]
fn gpu_and_meminfo_parsers_extract_expected_values() {
    let latest_log =
        "[12:00:00] [Render thread/INFO]: OpenGL: AMD Radeon RX 7800 XT GL version 4.6";
    assert_eq!(
        parse_gpu_from_log_text(latest_log).as_deref(),
        Some("AMD Radeon RX 7800 XT GL version 4.6")
    );

    let crash_txt = "Graphics card #0 name: NVIDIA GeForce RTX 4070\nMemory: 32768 MB\n";
    assert_eq!(
        parse_gpu_from_log_text(crash_txt).as_deref(),
        Some("NVIDIA GeForce RTX 4070")
    );

    let meminfo = "MemTotal:       32768000 kB\nMemFree:         1024000 kB\n";
    assert_eq!(parse_proc_meminfo_total_mb(meminfo), Some(32000));
}

#[tokio::test]
async fn bundle_assembly_allowlists_metadata_limits_crashes_and_never_bundles_secrets() {
    let tmp = TempDir::new().unwrap();
    let user_data = tmp.path().join("user_data");
    let game_dir = tmp.path().join("game");
    std::fs::create_dir_all(user_data.join("logs")).unwrap();
    std::fs::create_dir_all(game_dir.join(".lampas")).unwrap();
    std::fs::create_dir_all(game_dir.join("logs")).unwrap();
    std::fs::create_dir_all(game_dir.join("crash-reports")).unwrap();

    // Sensitive files that must NEVER be included in the bundle
    std::fs::write(
        user_data.join("config.json"),
        r#"{"token":"cfg-secret","portalUrl":"https://dev.lampas.town"}"#,
    )
    .unwrap();
    std::fs::write(
        user_data.join("credentials.enc"),
        b"v10encryptedsecretbytes",
    )
    .unwrap();

    // Pack metadata files
    std::fs::write(
        game_dir.join(".lampas").join("installation.json"),
        serde_json::json!({
            "pack": "lampas-smp",
            "version": "2.4.1",
            "installedAt": "2026-12-18T00:00:00Z",
            "syncGeneration": "gen-42",
            "files": {}
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        game_dir.join(".lampas").join("release.json"),
        serde_json::json!({
            "minecraft": "26.2",
            "loader": { "type": "fabric", "version": "0.16.10" },
            "schemaVersion": 1,
            "pack": "lampas-smp",
            "version": "2.4.1",
            "minimumLauncherVersion": "1.0.0",
            "protocol": 1,
            "created": "2026-12-18T00:00:00Z",
            "clientManifest": "/api/v1/manifests/client.json",
            "serverManifest": "/api/v1/manifests/server.json",
            "syncGeneration": "gen-42"
        })
        .to_string(),
    )
    .unwrap();

    // Logs
    std::fs::write(
        user_data.join("logs").join("launcher.log"),
        "[INFO] Starting launcher Bearer launcher_secret_tok\n",
    )
    .unwrap();
    std::fs::write(
        game_dir.join("logs").join("latest.log"),
        "[12:00:00] [Render thread/INFO]: OpenGL: NVIDIA GeForce RTX 4070/PCIe/SSE2\n\
         [12:00:01] [Render thread/INFO]: [CHAT] SecretPlayer whispers to you: mypassword\n\
         [12:00:02] [Render thread/INFO]: Connected to play.lampas.town\n",
    )
    .unwrap();

    // 5 crash files (only newest 3 should be included)
    let base_time = SystemTime::now() - Duration::from_secs(600);
    let crash_specs = [
        (
            game_dir.join("crash-reports").join("crash-2026-01-01.txt"),
            "Crash 1 oldest",
            0u64,
        ),
        (
            game_dir.join("crash-reports").join("crash-2026-01-02.txt"),
            "Crash 2 older",
            60,
        ),
        (
            game_dir.join("crash-reports").join("crash-2026-01-03.txt"),
            "Crash 3 kept",
            120,
        ),
        (
            game_dir.join("crash-reports").join("crash-2026-01-04.txt"),
            "Crash 4 kept",
            180,
        ),
        (
            game_dir.join("hs_err_pid4242.log"),
            "Crash 5 newest\nEnvironment Variables:\nSECRET_ENV=should_disappear\n\nSignal Handlers:\nok\n",
            240,
        ),
    ];
    for (path, body, offset_secs) in &crash_specs {
        std::fs::write(path, body).unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        let _ = f.set_modified(base_time + Duration::from_secs(*offset_secs));
    }

    let cfg = sample_config(&game_dir);
    let ctx = ScrubContext::new(
        vec![r"C:\Users\SecretPlayer".to_string()],
        vec!["SecretPlayer".to_string()],
    );
    let bundle = assemble_diagnostic_bundle_with_options(
        &user_data,
        &cfg,
        ctx,
        DiagnosticBundleLimits::default(),
    )
    .await
    .unwrap();

    assert!(bundle.zip_bytes.starts_with(b"PK\x03\x04"));
    // 1 metadata + 2 logs + 3 newest crashes = 6 files
    assert_eq!(bundle.file_count, 6);

    let dest = tmp.path().join("export").join("diag.zip");
    let export_res = write_diagnostic_zip(&dest, &bundle).unwrap();
    assert_eq!(export_res.size_bytes, bundle.zip_bytes.len() as u64);
    assert_eq!(export_res.file_count, 6);
    assert!(dest.exists());

    let mut archive = ZipArchive::new(Cursor::new(&bundle.zip_bytes)).unwrap();
    let mut names = HashSet::new();
    for i in 0..archive.len() {
        let f = archive.by_index(i).unwrap();
        names.insert(f.name().unwrap().into_owned());
    }

    assert!(names.contains("metadata.json"));
    assert!(names.contains("logs/launcher.log"));
    assert!(names.contains("logs/latest.log"));
    assert!(names.contains("crashes/hs_err_pid4242.log"));
    assert!(names.contains("crashes/crash-2026-01-04.txt"));
    assert!(names.contains("crashes/crash-2026-01-03.txt"));
    assert!(!names.contains("crashes/crash-2026-01-01.txt"));
    assert!(!names.contains("crashes/crash-2026-01-02.txt"));
    assert!(!names.contains("config.json"));
    assert!(!names.contains("credentials.enc"));

    // Verify metadata.json strict allowlist and zero secret/PII leakage
    let mut meta_raw = String::new();
    archive
        .by_name("metadata.json")
        .unwrap()
        .read_to_string(&mut meta_raw)
        .unwrap();
    let meta: DiagnosticMetadata = serde_json::from_str(&meta_raw).unwrap();
    assert_eq!(meta.schema_version, 1);
    assert_eq!(meta.launcher_version, LAUNCHER_VERSION);
    assert_eq!(meta.java_source, "custom");
    assert_eq!(
        meta.gpu.as_deref(),
        Some("NVIDIA GeForce RTX 4070/PCIe/SSE2")
    );
    assert_eq!(meta.pack.name.as_deref(), Some("lampas-smp"));
    assert_eq!(meta.pack.version.as_deref(), Some("2.4.1"));
    assert_eq!(meta.pack.channel, "beta");
    assert_eq!(meta.pack.sync_generation.as_deref(), Some("gen-42"));
    assert_eq!(meta.pack.minecraft_version.as_deref(), Some("26.2"));
    assert_eq!(meta.pack.loader_version.as_deref(), Some("0.16.10"));
    assert_eq!(meta.custom_mod_filenames, vec!["my-custom-mod.jar"]);
    assert_eq!(meta.disabled_mod_ids, vec!["opt-mod-a"]);
    assert_eq!(meta.custom_shader_filenames, vec!["complementary.zip"]);
    assert_eq!(meta.custom_resource_pack_filenames, vec!["faithful.zip"]);
    assert!(meta.settings.external_images);
    assert!(meta.settings.discord_presence);
    assert!(!meta.settings.close_on_game_start);
    assert!(meta.settings.tray_on_game_start);
    assert!(!meta.settings.no_sync);
    assert!(meta.settings.skip_auto_join);

    for forbidden in [
        "SecretPlayer",
        "secret-portal-token",
        "secret-refresh-token",
        "secret-mc-token",
        "should-never-appear-in-metadata",
        "accountId",
        "portalUsername",
        "minecraftUuid",
        "userProfile",
        "javaPath",
        "javaArgs",
        "gameDir",
        "portalUrl",
    ] {
        assert!(
            !meta_raw.contains(forbidden),
            "metadata.json leaked forbidden string '{forbidden}': {meta_raw}"
        );
    }

    // Verify hs_err and latest.log scrubbing inside zip
    let mut latest_in_zip = String::new();
    archive
        .by_name("logs/latest.log")
        .unwrap()
        .read_to_string(&mut latest_in_zip)
        .unwrap();
    assert!(!latest_in_zip.contains("mypassword"));
    assert!(!latest_in_zip.contains("[CHAT]"));

    let mut hs_in_zip = String::new();
    archive
        .by_name("crashes/hs_err_pid4242.log")
        .unwrap()
        .read_to_string(&mut hs_in_zip)
        .unwrap();
    assert!(!hs_in_zip.contains("should_disappear"));
    assert!(hs_in_zip.contains("[Environment variables redacted]"));
}

#[tokio::test]
async fn skips_symlinks_and_reparse_points_during_bundle_assembly() {
    let tmp = TempDir::new().unwrap();
    let user_data = tmp.path().join("user_data");
    let game_dir = tmp.path().join("game");
    let outside_dir = tmp.path().join("outside_secret_dir");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&game_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();
    std::fs::write(
        outside_dir.join("latest.log"),
        "TOP_SECRET_OUTSIDE_FILE_CONTENT\n",
    )
    .unwrap();
    std::fs::write(
        outside_dir.join("crash-2026-12-18.txt"),
        "TOP_SECRET_OUTSIDE_CRASH\n",
    )
    .unwrap();
    std::fs::write(
        outside_dir.join("installation.json"),
        r#"{"pack":"symlinked-secret-pack","version":"9.9.9","installedAt":"2026-12-18T00:00:00Z","files":{}}"#,
    )
    .unwrap();

    // Create a symlink/junction for game_dir/logs, game_dir/crash-reports, and game_dir/.lampas
    #[cfg(windows)]
    let link_created = {
        let st1 = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &game_dir.join("logs").to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .status()
            .is_ok_and(|s| s.success());
        let st2 = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &game_dir.join("crash-reports").to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .status()
            .is_ok_and(|s| s.success());
        let st3 = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &game_dir.join(".lampas").to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .status()
            .is_ok_and(|s| s.success());
        st1 && st2 && st3
    };
    #[cfg(unix)]
    let link_created = {
        std::os::unix::fs::symlink(&outside_dir, game_dir.join("logs")).is_ok()
            && std::os::unix::fs::symlink(&outside_dir, game_dir.join("crash-reports")).is_ok()
            && std::os::unix::fs::symlink(&outside_dir, game_dir.join(".lampas")).is_ok()
    };

    assert!(link_created, "expected test symlink/junction to be created");

    let cfg = sample_config(&game_dir);
    let bundle = assemble_diagnostic_bundle_with_options(
        &user_data,
        &cfg,
        ScrubContext::default(),
        DiagnosticBundleLimits::default(),
    )
    .await
    .unwrap();

    assert!(bundle.metadata.pack.name.is_none());
    assert!(bundle.metadata.pack.version.is_none());
    let mut archive = ZipArchive::new(Cursor::new(&bundle.zip_bytes)).unwrap();
    assert_eq!(archive.len(), 1);
    assert_eq!(
        archive.by_index(0).unwrap().name().unwrap().as_ref(),
        "metadata.json"
    );
}

#[tokio::test]
async fn enforces_per_file_tail_cap_and_total_compressed_zip_cap() {
    let tmp = TempDir::new().unwrap();
    let user_data = tmp.path().join("user_data");
    let game_dir = tmp.path().join("game");
    std::fs::create_dir_all(user_data.join("logs")).unwrap();
    std::fs::create_dir_all(game_dir.join("logs")).unwrap();

    // Deterministic high-entropy (hard-to-compress) lines
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut noisy = String::with_capacity(200_000);
    for i in 0..2500 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let a = state;
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let b = state;
        noisy.push_str(&format!("[12:00:00] line-{i:04} {a:016x}{b:016x}\n"));
    }
    noisy.push_str("[12:59:59] TAIL_SENTINEL_LINE\n");

    std::fs::write(game_dir.join("logs").join("latest.log"), &noisy).unwrap();
    std::fs::write(user_data.join("logs").join("launcher.log"), &noisy).unwrap();

    let cfg = sample_config(&game_dir);

    // 1. Per-file tail cap keeps tail sentinel
    let tail_bundle = assemble_diagnostic_bundle_with_options(
        &user_data,
        &cfg,
        ScrubContext::default(),
        DiagnosticBundleLimits {
            max_launcher_log_bytes: 8 * 1024,
            max_latest_log_bytes: 8 * 1024,
            max_crash_file_bytes: 8 * 1024,
            max_crash_files: 3,
            max_zip_bytes: 1024 * 1024,
        },
    )
    .await
    .unwrap();
    let mut archive = ZipArchive::new(Cursor::new(&tail_bundle.zip_bytes)).unwrap();
    let mut latest = String::new();
    archive
        .by_name("logs/latest.log")
        .unwrap()
        .read_to_string(&mut latest)
        .unwrap();
    assert!(latest.contains("[...truncated earlier log bytes...]"));
    assert!(latest.contains("TAIL_SENTINEL_LINE"));
    assert!(!latest.contains("line-0000"));

    // 2. Total compressed zip cap shrinks bundle safely below limit
    let cap_bytes = 12 * 1024;
    let capped_bundle = assemble_diagnostic_bundle_with_options(
        &user_data,
        &cfg,
        ScrubContext::default(),
        DiagnosticBundleLimits {
            max_launcher_log_bytes: 200 * 1024,
            max_latest_log_bytes: 200 * 1024,
            max_crash_file_bytes: 200 * 1024,
            max_crash_files: 3,
            max_zip_bytes: cap_bytes,
        },
    )
    .await
    .unwrap();
    assert!(
        capped_bundle.zip_bytes.len() <= cap_bytes,
        "zip {} exceeded cap {}",
        capped_bundle.zip_bytes.len(),
        cap_bytes
    );
    let mut capped_archive = ZipArchive::new(Cursor::new(&capped_bundle.zip_bytes)).unwrap();
    assert!(capped_archive.by_name("metadata.json").is_ok());
}

async fn spawn_mock_upload_server(
    status_line: &'static str,
    extra_headers: &'static str,
    response_body: &'static str,
) -> (String, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://127.0.0.1:{}", addr.port());

    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut req_buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut expected_total: Option<usize> = None;
        loop {
            let n = socket.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            req_buf.extend_from_slice(&chunk[..n]);
            if expected_total.is_none()
                && let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n")
            {
                let headers_str = String::from_utf8_lossy(&req_buf[..pos]);
                let content_len = headers_str
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            v.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                expected_total = Some(pos + 4 + content_len);
            }
            if let Some(total) = expected_total
                && req_buf.len() >= total
            {
                break;
            }
        }

        let resp = format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra_headers}Connection: close\r\n\r\n{response_body}",
            response_body.len()
        );
        socket.write_all(resp.as_bytes()).await.unwrap();
        let _ = socket.shutdown().await;
        String::from_utf8_lossy(&req_buf).into_owned()
    });

    (base_url, handle)
}

#[tokio::test]
async fn upload_diagnostic_zip_handles_201_401_413_429_redirects_and_origin_policy() {
    let _guard = PORTAL_POLICY_TEST_LOCK.lock().await;
    PortalPolicy::configure_development_policy(Some(DevelopmentPortalPolicy {
        allow_loopback: true,
        allowed_remote_hosts: Vec::new(),
    }));

    let tmp = TempDir::new().unwrap();
    let user_data = tmp.path().join("user_data");
    let game_dir = tmp.path().join("game");
    std::fs::create_dir_all(&user_data).unwrap();
    std::fs::create_dir_all(&game_dir).unwrap();
    let cfg = sample_config(&game_dir);
    let bundle = assemble_diagnostic_bundle_with_options(
        &user_data,
        &cfg,
        ScrubContext::default(),
        DiagnosticBundleLimits::default(),
    )
    .await
    .unwrap();

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();

    // 1. 201 Created
    let (url_201, req_task) = spawn_mock_upload_server(
        "201 Created",
        "",
        r#"{"id":"DIAG-ABC123","expiresAt":"2027-01-01T00:00:00Z"}"#,
    )
    .await;
    let res = upload_diagnostic_zip_with_client(&client, &url_201, "portal-bearer-123", &bundle)
        .await
        .unwrap();
    assert_eq!(res.id, "DIAG-ABC123");
    assert_eq!(res.expires_at, "2027-01-01T00:00:00Z");
    assert_eq!(res.size_bytes, bundle.zip_bytes.len() as u64);
    assert_eq!(res.file_count, bundle.file_count);
    let raw_req = req_task.await.unwrap();
    assert!(raw_req.starts_with("POST /api/launcher/diagnostics HTTP/1.1"));
    assert!(
        raw_req
            .to_ascii_lowercase()
            .contains("authorization: bearer portal-bearer-123")
    );
    assert!(
        raw_req
            .to_ascii_lowercase()
            .contains("content-type: application/zip")
    );
    assert!(raw_req.contains("PK\x03\x04"));

    // 2. 401 Unauthorized
    let (url_401, _) =
        spawn_mock_upload_server("401 Unauthorized", "", r#"{"error":"Unauthorized"}"#).await;
    let err_401 = upload_diagnostic_zip_with_client(&client, &url_401, "expired-tok", &bundle)
        .await
        .unwrap_err()
        .to_string();
    assert!(err_401.to_ascii_lowercase().contains("session expired"));

    // 3. 413 Payload Too Large
    let (url_413, _) =
        spawn_mock_upload_server("413 Payload Too Large", "", r#"{"error":"Too large"}"#).await;
    let err_413 = upload_diagnostic_zip_with_client(&client, &url_413, "tok", &bundle)
        .await
        .unwrap_err()
        .to_string();
    assert!(err_413.contains("413") || err_413.to_ascii_lowercase().contains("too large"));

    // 4. 429 Too Many Requests
    let (url_429, _) =
        spawn_mock_upload_server("429 Too Many Requests", "", r#"{"error":"Rate limit"}"#).await;
    let err_429 = upload_diagnostic_zip_with_client(&client, &url_429, "tok", &bundle)
        .await
        .unwrap_err()
        .to_string();
    assert!(err_429.to_ascii_lowercase().contains("too many"));

    // 5. 302 Redirect rejected (never followed)
    let (url_302, _) =
        spawn_mock_upload_server("302 Found", "Location: https://evil.example/steal\r\n", "").await;
    let err_302 = upload_diagnostic_zip_with_client(&client, &url_302, "tok", &bundle)
        .await
        .unwrap_err()
        .to_string();
    assert!(err_302.to_ascii_lowercase().contains("redirect"));

    // 6. Non-Portal unapproved origin rejected before any network call
    let err_origin =
        upload_diagnostic_zip_with_client(&client, "https://evil.example", "tok", &bundle)
            .await
            .unwrap_err()
            .to_string();
    assert!(
        err_origin.to_ascii_lowercase().contains("not an approved")
            || err_origin.to_ascii_lowercase().contains("invalid")
    );

    // 7. Missing bearer token rejected before any network call
    let err_no_tok = upload_diagnostic_zip_with_client(&client, &url_201, "   ", &bundle)
        .await
        .unwrap_err()
        .to_string();
    assert!(err_no_tok.to_ascii_lowercase().contains("sign in"));

    PortalPolicy::reset_for_testing();
}
