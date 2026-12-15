# Lampas Launcher architecture

Technical reference for building, releasing and maintaining Lampas Launcher. For players, see the [README](README.md).

## Platforms and tooling

- **Windows (x64):** Windows 10 and 11. GitHub Releases ship an NSIS installer (`LampasLauncher-Setup-<version>.exe`) and a portable `.exe` (`LampasLauncher-<version>-Windows.exe`). The Microsoft Store AppX/MSIX (`LampasLauncher-<version>-Windows.appx`) needs Windows 10 version 1809 (build 17763) or later (`MinVersion="10.0.17763.0"` in `packaging/msix/AppxManifest.prod.xml`).
- **Linux (x64):** AppImage (`LampasLauncher-<version>-Linux.AppImage`) and `.tar.gz` (`LampasLauncher-<version>-Linux.tar.gz`) for glibc distributions.
- **Rust toolchain:** Rust `2024` edition (`rustc >= 1.100`), pinned in CI via `dtolnay/rust-toolchain@stable` (`rustfmt`, `clippy`).
- **UI & runtime stack:** **GPUI** (`gpui` / `gpui_platform` pinned by commit SHA to [`zed-industries/gpui`](https://github.com/zed-industries/gpui) `0.3.0` with upstream `[patch.crates-io]` Linux fixes for `calloop` and `khronos-egl`; Direct3D 11 on Windows, Vulkan/Blade on Wayland/X11 Linux), **Tokio** `1`, **Reqwest** `0.12` (`native-tls`).
- **Packaging & security tooling:** **NSIS** (`makensis`), Windows SDK (`rc.exe`, `makeappx.exe`, `signtool.exe`), `appimagetool`, `cargo-audit`, and Python 3 (`scripts/security-artifacts.py`).

## Workspace crates

- **`crates/lampas-launcher-core`**: Platform-independent core library and Windows integration:
  - `policy_config/` (`config_manager.rs`, `path_policy.rs`, `portal_policy.rs`, `transport_policy.rs`, `metadata_policy.rs`, `java_args_policy.rs`, `logger.rs`, `privacy.rs`, `operations.rs`): configuration, path containment, SSRF/redirect transport guards, metadata schema validation, Java argument allowlist/blocklist, and redacted rotating logs.
  - `auth_services/` (`auth.rs`, `callback_page.rs`, `session_manager.rs`, `credential_store.rs`, `cosmetics.rs`, `server_status.rs`, `update_check.rs`): loopback OAuth + PKCE, session epoch/refresh coalescing, Windows DPAPI `v10` AES-256-GCM + `Local State` credential storage (bidirectionally compatible with legacy Electron sessions) and Linux keyring / session-only fallback, in-memory cosmetic image cache, server status, and Store/GitHub update checks.
  - `platform_win/mod.rs`: Windows MSIX `LocalCache` redirection (`resolve_store_game_dir`, `to_external_path`) and DPAPI/`os_crypt` helpers.
  - `sync_storage/` (`sync_engine.rs`, `file_transfer.rs`, `sync_safety.rs`, `game_directory.rs`, `game_files_removal.rs`): fast sync and full SHA-256 repair, per-folder integrity hold, crash-safe 6-phase cross-drive move journal (`directory-move.json`), and safe game-files removal.
  - `config_patch/` (`reconciler.rs`, `registry.rs`, `keybind_lines.rs`, `adapters/`): 53-vector format- and comment-preserving config-patch engine (`json`, `toml`, `yaml`, `ini`, `properties`, `text`).
  - `mc_runtime/` (`version_meta.rs`, `fabric_meta.rs`, `minecraft_bootstrap.rs`, `java_runtime.rs`, `game_runner.rs`, `game_session.rs`, `game_log_stream.rs`, `game_start_watcher.rs`, `launch_secrets.rs`, `window_maximizer.rs`, `client_content.rs`): bundled `version-meta-26.2.json`, Fabric Meta + Maven sidecar verification, Minecraft 26.2 + Java 25 bootstrap, detached game spawn and session adoption, native Win32 GLFW window maximizer, UTF-8 log framing, and client mod/shader/resource pack managers.
  - `facade/` (`mod.rs`, `bench.rs`): high-level launcher facade and benchmark harness.
- **`crates/lampas-launcher-gpui`**: Native GPUI `0.3.0` desktop application:
  - `main.rs`, `app_state.rs`, `backend_bridge.rs`, `gpui_tokio.rs`: single-instance lock and wakeup, application state, Tokio async bridge, and `LauncherBackend` (`LiveBackend` / `MockBackend`).
  - `theme.rs`, `fonts.rs`, `assets.rs`: Maraha design tokens, DirectWrite/embedded `.ttf` fonts, and window icons.
  - `tray.rs`, `win_metrics.rs`, `utils.rs`: Win32 system tray integration and window metrics.
  - `views/` (`sidebar.rs`, `play_view.rs`, `mods_view.rs`, `resource_packs_view.rs`, `console_view.rs`, `settings_view.rs`, `modals.rs`, `toasts.rs`) and `widgets/` (`text_input.rs`, `slider.rs`).
- **`crates/lampas-launcher-cli`**: Command-line runner for benchmarks, config-patch parity checks, and Windows platform validation (`cmd_bench.rs`, `cmd_config_patch.rs`, `cmd_platform_win.rs`).

## Developer commands

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo run -p lampas-launcher-gpui              # launch desktop UI (supports --mock, --smoke-benchmark)
cargo build --release --locked -p lampas-launcher-gpui
pwsh scripts/package-win.ps1                   # Windows portable exe and NSIS installer (-SkipBuild, -RequireInstaller)
pwsh scripts/package-msix.ps1                  # Microsoft Store AppX (-Sign, -Install)
bash scripts/package-linux.sh                  # Linux AppImage and tar.gz (--skip-build)
python3 scripts/security-artifacts.py          # CycloneDX 1.6 SBOM and SHA256SUMS
```

`scripts/package-msix.ps1 -Sign -Install` builds the AppX/MSIX, signs it with `devcert.pfx` from the repository root (gitignored) using the password in `LAMPAS_DEVCERT_PASSWORD`, and installs it with `Add-AppxPackage`. It discovers `makeappx.exe` and `signtool.exe` from the latest installed Windows Kits 10 SDK `x64` directory and stops if `LAMPAS_DEVCERT_PASSWORD` is unset. The certificate must be trusted on the machine for the install to succeed.

## CI

`validate.yml` runs on pushes and pull requests to `main`, on `windows-latest` and `ubuntu-latest`: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, `cargo audit`, `cargo build --release --locked -p lampas-launcher-gpui`, platform packaging (`package-win.ps1` + `package-msix.ps1` on Windows; `package-linux.sh` on Linux), binary smoke checks (`--version` and Windows `--mock --smoke-tray-test`), and `python3 scripts/security-artifacts.py` with `sha256sum --check`.

## Releases

Pushing a `v*` tag runs `release-pack.yml`: it validates and packages on Windows and Ubuntu, publishes the GitHub Release, posts to Discord and submits the AppX to the Microsoft Store. Running the workflow manually builds and uploads artifacts without publishing a release.

- Windows packages built by GitHub Actions are unsigned, so Windows may show a publisher warning. Microsoft signs the Store AppX during certification.
- Each release includes a CycloneDX 1.6 SBOM per platform (`launcher-<win32|linux>.cdx.json`) and `SHA256SUMS-<win32|linux>.txt` files. The hashes do not prove publisher identity.
- GitHub artifact attestations are generated because the repository is public. A private repository generates them only when the `ENABLE_ARTIFACT_ATTESTATIONS` repository variable is `true`.
- Build artifacts are kept for 7 days, except tag-build Windows artifacts, which are kept for 90 days so a manual Store publish can use the AppX later.
- The `release` and `store` jobs post to Discord through the `DISCORD_WEBHOOK_URL` secret as **Releases**. A missing secret logs a warning, and a Discord error never fails a job.

### Microsoft Store

The Windows build also produces `LampasLauncher-<version>-Windows.appx`. It is checksummed with the other artifacts but not attached to the GitHub Release. After the GitHub Release is published, the `store` job submits it to the Microsoft Store (product ID `9P9WWSV7L7RS`) with the Microsoft Store Developer CLI. Certification takes from a few hours to a few days.

- Before submitting, the job runs `.github/scripts/store-preflight.sh`. It checks that there is exactly one AppX for this version and that it matches `SHA256SUMS`, that the Store credentials are set and accepted, the Partner Center submission status, and the Store's public version. On any failed check it skips the submission, posts the reason to Discord and still succeeds. Skips happen when a submission is still in certification or processing, when `msstore submission status` output isn't recognized, when the credentials are missing or rejected, or when the Store already has this version or a newer one.
- To submit a skipped release after certification finishes, run **Actions → Microsoft Store Status → Run workflow** from `main` with `action` set to `publish`. Leave `tag` empty for the latest GitHub release, or enter one such as `v1.6.2`. It runs the same preflight, but any skip fails the run. It needs a published, non-prerelease release whose `release-pack.yml` tag run succeeded, and it takes the AppX from that run's artifact.
- The Store steps need the secrets `AZURE_AD_TENANT_ID`, `AZURE_AD_APPLICATION_CLIENT_ID`, `AZURE_AD_APPLICATION_SECRET` and `SELLER_ID`. The Entra application needs the **Manager** role under Partner Center → User management → Microsoft Entra applications.
- `msstore publish` accepts only `.msix`, `.msixbundle` and `.msixupload`, so the job uploads the AppX under an `.msix` name. Partner Center rejects MSIX uploads with a `MinVersion` of `10.0.17134.0` or lower, so `MinVersion` in `packaging/msix/AppxManifest.prod.xml` must stay at `10.0.17763.0` or higher.
- The job replaces a pending submission created through the API, but fails if a draft started in the Partner Center web UI exists. Submit or delete such drafts before tagging.
- Every Store upload needs a higher package version. `scripts/package-msix.ps1` maps `X.Y.Z` from root `Cargo.toml` to `X.Y.Z.0`.
- Store installs check Microsoft's public Store Display Catalog (`displaycatalog.mp.microsoft.com`, cached for 6 hours, in `crates/lampas-launcher-core/src/auth_services/update_check.rs`) for product `9P9WWSV7L7RS` and, when a newer compatible package is live, show a non-blocking update card whose **Open Store** button opens `ms-windows-store://pdp/?ProductId=9P9WWSV7L7RS` with no GitHub download or release links.
- `store-status.yml` runs every 6 hours (`0 */6 * * *` UTC) and only reports. It compares the latest release with the Store's Display Catalog and, when the four Store secrets are set, the Partner Center submission status. It posts once per tag when the version becomes installable or its submission fails, using Actions caches named `store-notified-<tag>-live` and `store-notified-<tag>-failed` as one-time markers, so run it from the default branch.

### Store installs and AppData redirection

Windows redirects files and folders that a Store (MSIX) app creates under `%APPDATA%` or `%LOCALAPPDATA%` into the package's private folder (`%LOCALAPPDATA%\Packages\<package family name>\LocalCache\Roaming` or `\Local`). Only the app sees the redirected copy. Programs outside the package, such as the game's Java, Explorer and Notepad, see the real path. Changes to files that already existed in the real folder are written in place.

The launcher handles this as follows (`crates/lampas-launcher-core/src/platform_win/mod.rs`):

- The default game folder for Store installs is `LocalCache\.minecraft-lampas` in the package folder, written directly so every program sees it. Windows deletes it on uninstall. The Play footer shows it as **Default location**, and first-run setup explains it.
- If a configured game folder under AppData has a redirected copy that holds an install, the launcher switches to that copy's real path at startup and again before launch (`resolve_store_game_dir`).
- Paths opened in Explorer or Notepad (game folder, mods, logs) go through `to_external_path`, which picks the redirected copy when one exists.
- A Store install can't move its game folder into AppData, or create a new one there during setup. Setup can still adopt an AppData folder that already exists for real, such as one left by a non-Store build.
- When **Remove game files** (`crates/lampas-launcher-core/src/sync_storage/game_files_removal.rs`) deletes a launcher-created folder, the Store build switches to its own default folder.

## Sync and repair

- **Fast sync** (`crates/lampas-launcher-core/src/sync_storage/sync_engine.rs`) runs before every launch. A managed file whose size and modification time match the record in `.lampas/installation.json` is accepted without hashing. Downloads (`crates/lampas-launcher-core/src/sync_storage/file_transfer.rs`) are SHA-256 verified while streaming and placed atomically.
- **Full repair** (**Repair game files** on the Mods tab, **Repair game files** in Settings, or **Repair and try again** after a failed launch) hashes every managed mod, config and asset with SHA-256. It checks the Minecraft client jar, libraries, natives and asset index against the SHA-1 digests in the bundled `crates/lampas-launcher-core/src/mc_runtime/version-meta-26.2.json`, and Fabric libraries against the `.sha256` sidecars on the Fabric Maven repository (falling back to `.sha1`). It replaces anything that doesn't match.
- A hash or size mismatch on download is retried only when the body has the wrong size, since CDNs sometimes return an empty or truncated body. Wrong bytes of the right size fail at once, and the error stays classified as an integrity failure.

### File ownership

- **`MANAGED`:** Lampas owns the whole file. It is synchronized and verified, and removed when the pack drops it.
- **`PRESERVE`:** the player or the mod owns the file. Lampas places the pack's copy only when nothing exists at the path, including a symlink or dangling symlink. An existing entry is never replaced, during sync or Repair.
- **`PRESERVE` with a config patch:** allowed on non-protected paths such as `config/*.json`. Sync places the seed when it is missing, then the patch applies to it (`crates/lampas-launcher-core/src/config_patch/`). `MANAGED`, `OPTIONAL` and `GENERATED` files cannot share a path with a config patch.
- **Config patch, `enforce`:** the player owns the file; Lampas keeps the declared properties set and leaves everything else, comments and formatting intact.
- **Config patch, `once`:** Lampas sets recommended values once, then leaves them alone.
- **Config patch `modId`:** a patch that names a client mod is deferred, with no file change and no `once` record, while that mod is disabled. Its `modId` must match an entry in the manifest's `mods`.
- **Keybind patch on `options.txt`:** rewrites the value of every existing line for its key (`crates/lampas-launcher-core/src/config_patch/keybind_lines.rs`). A key with no line is appended at the end of the file only when `options.txt` has a `version:<int>` line. Without that line, or when a key's line cannot be parsed, the patch defers and the file is left unchanged.
- **Pack seeds** (`options.txt`, `servers.dat`) are placed only when the player has none, and are never recorded as managed.
- **Player data** is never synchronized over: `saves/`, `screenshots/`, `logs/`, `crash-reports/`, `options.txt`, `servers.dat`, `usercache.json`, `hotbar.nbt` and `realms_persistence.json` (`PROTECTED_PLAYER_DATA` in `crates/lampas-launcher-core/src/policy_config/path_policy.rs`). Keybind patches change only the declared key lines in `options.txt`, once, and append missing ones as described above.

## Fabric runtime

- The release descriptor and client manifest name the exact Minecraft and Fabric Loader versions (`minecraft`, `loader: { type: "fabric", version }`). The launcher never chooses a loader version, and checks that both agree (`crates/lampas-launcher-core/src/mc_runtime/version_meta.rs`) before any download or deletion.
- `FabricMetaResolver` (`crates/lampas-launcher-core/src/mc_runtime/fabric_meta.rs`) asks the Fabric Meta API (`/v2/versions/loader/{minecraft}/{loader}`) for the loader, intermediary and libraries, and the client main class.
- The classpath contains only the active loader's libraries, so older loaders left on disk never load.
- Client bootstrap (`crates/lampas-launcher-core/src/mc_runtime/minecraft_bootstrap.rs`) supports Minecraft `26.2` only.
- Launch, sync and repair use the same manifest-defined runtime.
- Java (`crates/lampas-launcher-core/src/mc_runtime/java_runtime.rs`): a configured Java path is used if it is Java 25 or newer, then a managed runtime in the game folder, then Java 25 found on the system; otherwise the launcher downloads Mojang's Java runtime (`java-runtime-epsilon`).

## Moving the game folder

- Implemented in `crates/lampas-launcher-core/src/sync_storage/game_directory.rs`. A move on the same drive is a rename. Across drives, the launcher inventories the source and copies into a staging folder with up to 6 concurrent streams while hashing with SHA-256, then reads the copies back with up to 4 concurrent streams to verify them. Empty folders are kept. Symlinks and junctions fail the move before anything is deleted.
- Before promoting the staging folder or deleting the source, the launcher rescans the source (`check_source_drift`) and stops if anything changed during the copy.
- The move journal (`directory-move.json`) records each phase (`preparing`, `renaming`, `copying`, `verifying`, `finalizing`, `cleaning`). After a crash or power loss, `recover_interrupted_move` runs at startup before anything else can change files: it removes an incomplete staging folder or promotes a verified one. An invalid journal is quarantined (`recovery-hold.json` + `.quarantine.<ts>`) and nothing is deleted.

## Game process

- Implemented in `crates/lampas-launcher-core/src/mc_runtime/game_runner.rs` and `game_session.rs`. The game is spawned detached (`CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS | CREATE_NO_WINDOW` on Windows; `setsid` on Unix), so it keeps running when the launcher closes. The launcher records `game-session.json` with a `-Dlampas.launcher.session=<32-hex>` marker and adopts the running game on its next start, polling liveness and tailing `logs/latest.log`.
- **Stop** sends `SIGTERM`, then `SIGKILL` after 2.5 seconds on Unix. On Windows, `TerminateProcess` ends the process immediately.

## Sign-in

- Sign-in (`crates/lampas-launcher-core/src/auth_services/auth.rs`) uses a loopback OAuth callback (`127.0.0.1:0`) with PKCE. The local server accepts only `GET /callback` with the expected host and state, answers once, and closes after the response has been sent (capped at 1 second). The callback pages (`callback_page.rs`) are self-contained HTML without external font fetches because the server is gone by the time the browser renders them.
- The game launches only with a Minecraft access token from a Microsoft sign-in, passed with `--userType msa`. The token comes from the Lampas Portal session. `minecraft_token_problem` (`crates/lampas-launcher-core/src/mc_runtime/game_runner.rs`) requires a JWT whose payload decodes and whose `exp`, when present, hasn't passed (with 60 seconds of clock skew allowance); the launcher can't verify the signature. A missing, malformed or expired token stops the launch with `RuntimeError::AuthRequired` before Java is prepared. There is no offline-mode fallback.
- **Play** first checks readiness (`resolve_launch_identity` + session refresh) without syncing anything. A player who can't launch sees what to fix before any download, and **Repair and try again** isn't offered for it. Launch checks again.
- A game that an older launcher started can still be adopted after an upgrade; adoption attaches to a running process and never starts one.

## Logging and console

- `crates/lampas-launcher-core/src/policy_config/logger.rs` writes `launcher.log` through a bounded queue (5 MB or 10,000 records), rotates at 5 MB into `launcher.previous.log` and `launcher.older.log`, removes logs older than 7 days, and limits a record to 16 KB. Secret fields (`privacy.rs`) such as `token`, `refreshToken` and `minecraftAccessToken` are replaced with `[REDACTED]` before a record is written or displayed.
- `crates/lampas-launcher-core/src/mc_runtime/game_log_stream.rs` decodes the game's stdout and stderr as chunk-safe streaming UTF-8 and truncates lines at 16,384 bytes (`ProcessLogFramer`). Lines are delivered through `BoundedLogBatchTransport` in batches of up to 100 entries or 64 KB (50 ms interval, one batch in flight at a time); the ring holds up to 2,000 entries or 2 MB, dropping oldest entries if unacknowledged.
- The GPUI console (`crates/lampas-launcher-gpui/src/views/console_view.rs`) renders live log entries in a virtualized `uniform_list` with level filtering (`ALL`/`INFO`/`WARN`/`ERROR`/`CHAT`) and an **Auto-scroll** toggle.
- **Launcher log** opens `launcher.log`; **Minecraft log** opens the game folder's `logs/latest.log`.
