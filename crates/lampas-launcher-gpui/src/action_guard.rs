use std::collections::HashSet;

use lampas_launcher_core::types::{KnownLocationId, SyncProgress, SyncStatus};

pub fn is_active_sync_status(status: SyncStatus) -> bool {
    matches!(
        status,
        SyncStatus::Checking
            | SyncStatus::Downloading
            | SyncStatus::Verifying
            | SyncStatus::Staging
            | SyncStatus::Repairing
    )
}

pub fn open_location_key(loc: KnownLocationId) -> &'static str {
    match loc {
        KnownLocationId::GameDir => "loc:game-dir",
        KnownLocationId::ModsDir => "loc:mods-dir",
        KnownLocationId::ResourcePacksDir => "loc:resource-packs-dir",
        KnownLocationId::LogsDir => "loc:logs-dir",
        KnownLocationId::LauncherLog => "loc:launcher-log",
        KnownLocationId::MinecraftLog => "loc:minecraft-log",
    }
}

pub fn open_url_key(url: &str) -> String {
    format!("url:{}", url.trim())
}

pub fn open_subfolder_key(name: &str) -> String {
    format!("subfolder:{name}")
}

#[derive(Debug, Default)]
pub struct ActionGuard {
    pub launching: bool,
    pub syncing: bool,
    pub syncing_repair: bool,
    pub stopping_game: bool,
    pub signing_in: bool,
    pub signing_out: bool,
    pub adding_mods: bool,
    pub adding_resource_packs: bool,
    pub picking_initial_dir: bool,
    pub confirming_initial_dir: bool,
    pub picking_move_dir: bool,
    pub moving_dir: bool,
    pub planning_remove_files: bool,
    pub removing_files: bool,
    pub diagnostics_uploading: bool,
    pub diagnostics_exporting: bool,
    pub diagnostics_id_copied: bool,
    pub logs_copied: bool,
    pub pending_mod_toggles: HashSet<String>,
    pub pending_mod_removals: HashSet<String>,
    pub pending_shader_removals: HashSet<String>,
    pub pending_rp_toggles: HashSet<String>,
    pub pending_rp_removals: HashSet<String>,
    pub pending_settings: HashSet<&'static str>,
    pub pending_opens: HashSet<String>,
}

impl ActionGuard {
    pub fn is_sync_or_launch_active(&self) -> bool {
        self.launching || self.syncing
    }

    pub fn is_global_mutation_busy(&self, game_running: bool, backend_busy: bool) -> bool {
        game_running
            || backend_busy
            || self.launching
            || self.syncing
            || self.moving_dir
            || self.removing_files
            || self.planning_remove_files
    }

    pub fn try_begin_launch(&mut self, game_running: bool, backend_busy: bool) -> bool {
        if self.is_global_mutation_busy(game_running, backend_busy)
            || self.signing_in
            || self.signing_out
            || self.adding_mods
            || self.adding_resource_packs
        {
            return false;
        }
        self.launching = true;
        true
    }

    pub fn finish_launch(&mut self) {
        self.launching = false;
    }

    pub fn try_begin_sync(
        &mut self,
        force_repair: bool,
        game_running: bool,
        backend_busy: bool,
    ) -> bool {
        if self.is_global_mutation_busy(game_running, backend_busy)
            || self.adding_mods
            || self.adding_resource_packs
        {
            return false;
        }
        self.syncing = true;
        self.syncing_repair = force_repair;
        true
    }

    pub fn finish_sync(&mut self) {
        self.syncing = false;
        self.syncing_repair = false;
    }

    pub fn try_begin_stop_game(&mut self, game_running: bool) -> bool {
        if !game_running || self.stopping_game {
            return false;
        }
        self.stopping_game = true;
        true
    }

    pub fn try_begin_sign_in(&mut self) -> bool {
        if self.signing_in || self.signing_out {
            return false;
        }
        self.signing_in = true;
        true
    }

    pub fn try_begin_sign_out(&mut self) -> bool {
        if self.signing_out || self.signing_in || self.launching {
            return false;
        }
        self.signing_out = true;
        true
    }

    pub fn should_accept_polled_sync(&self, polled_status: SyncStatus) -> bool {
        !(self.launching || self.syncing) || is_active_sync_status(polled_status)
    }

    pub fn try_begin_open(&mut self, key: String) -> bool {
        self.pending_opens.insert(key)
    }

    pub fn finish_open(&mut self, key: &str) {
        self.pending_opens.remove(key);
    }

    pub fn is_open_pending(&self, key: &str) -> bool {
        self.pending_opens.contains(key)
    }

    pub fn try_begin_setting(&mut self, key: &'static str) -> bool {
        self.pending_settings.insert(key)
    }

    pub fn finish_setting(&mut self, key: &'static str) {
        self.pending_settings.remove(key);
    }

    pub fn is_setting_pending(&self, key: &'static str) -> bool {
        self.pending_settings.contains(key)
    }

    pub fn try_begin_mod_toggle(&mut self, key: String) -> bool {
        self.pending_mod_toggles.insert(key)
    }

    pub fn finish_mod_toggle(&mut self, key: &str) {
        self.pending_mod_toggles.remove(key);
    }

    pub fn try_begin_mod_remove(&mut self, key: String) -> bool {
        self.pending_mod_removals.insert(key)
    }

    pub fn finish_mod_remove(&mut self, key: &str) {
        self.pending_mod_removals.remove(key);
    }

    pub fn try_begin_shader_remove(&mut self, key: String) -> bool {
        self.pending_shader_removals.insert(key)
    }

    pub fn finish_shader_remove(&mut self, key: &str) {
        self.pending_shader_removals.remove(key);
    }

    pub fn try_begin_rp_toggle(&mut self, key: String) -> bool {
        self.pending_rp_toggles.insert(key)
    }

    pub fn finish_rp_toggle(&mut self, key: &str) {
        self.pending_rp_toggles.remove(key);
    }

    pub fn try_begin_rp_remove(&mut self, key: String) -> bool {
        self.pending_rp_removals.insert(key)
    }

    pub fn finish_rp_remove(&mut self, key: &str) {
        self.pending_rp_removals.remove(key);
    }

    pub fn is_diagnostics_busy(&self) -> bool {
        self.diagnostics_uploading || self.diagnostics_exporting
    }

    pub fn try_begin_diagnostics_upload(&mut self) -> bool {
        if self.diagnostics_uploading || self.diagnostics_exporting {
            return false;
        }
        self.diagnostics_uploading = true;
        true
    }

    pub fn finish_diagnostics_upload(&mut self) {
        self.diagnostics_uploading = false;
    }

    pub fn try_begin_diagnostics_export(&mut self) -> bool {
        if self.diagnostics_uploading || self.diagnostics_exporting {
            return false;
        }
        self.diagnostics_exporting = true;
        true
    }

    pub fn finish_diagnostics_export(&mut self) {
        self.diagnostics_exporting = false;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayButtonDisplay {
    Ready(&'static str),
    Busy(&'static str),
    Disabled(&'static str),
    Playing,
}

pub fn resolve_play_button(
    signed_in: bool,
    game_running: bool,
    backend_busy: bool,
    sync_progress: &SyncProgress,
    actions: &ActionGuard,
) -> PlayButtonDisplay {
    if game_running {
        return PlayButtonDisplay::Playing;
    }
    if actions.signing_in {
        return PlayButtonDisplay::Busy("Signing in…");
    }
    if actions.launching || actions.syncing || is_active_sync_status(sync_progress.status) {
        let label = match sync_progress.status {
            SyncStatus::Checking => "Checking for updates…",
            SyncStatus::Downloading => "Downloading…",
            SyncStatus::Verifying => "Checking files…",
            SyncStatus::Staging => {
                if sync_progress.message.starts_with("Starting Minecraft") {
                    "Starting Minecraft…"
                } else if sync_progress.message.starts_with("Preparing") {
                    "Starting…"
                } else {
                    "Installing…"
                }
            }
            SyncStatus::Repairing => "Repairing…",
            _ => {
                if actions.launching {
                    "Starting…"
                } else {
                    "Updating…"
                }
            }
        };
        return PlayButtonDisplay::Busy(label);
    }
    if actions.signing_out {
        return PlayButtonDisplay::Disabled("Signing out…");
    }
    if backend_busy
        || actions.moving_dir
        || actions.removing_files
        || actions.planning_remove_files
        || actions.adding_mods
        || actions.adding_resource_packs
    {
        return PlayButtonDisplay::Disabled("Busy…");
    }
    if !signed_in {
        return PlayButtonDisplay::Ready("Sign in to play");
    }
    PlayButtonDisplay::Ready("Play")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle_progress() -> SyncProgress {
        SyncProgress {
            status: SyncStatus::Idle,
            message: "Ready".into(),
            current_file: None,
            files_completed: 0,
            total_files: 0,
            percent: 0.0,
            bytes_downloaded: 0,
            total_bytes: 0,
        }
    }

    #[test]
    fn play_button_rejects_double_click_and_resets_on_finish() {
        let mut g = ActionGuard::default();
        assert!(g.try_begin_launch(false, false));
        assert!(!g.try_begin_launch(false, false));
        assert!(!g.try_begin_sync(false, false, false));

        g.finish_launch();
        assert!(g.try_begin_launch(false, false));
    }

    #[test]
    fn poller_idle_or_error_is_ignored_while_launching_or_syncing() {
        let mut g = ActionGuard::default();
        assert!(g.should_accept_polled_sync(SyncStatus::Idle));

        assert!(g.try_begin_launch(false, false));
        assert!(!g.should_accept_polled_sync(SyncStatus::Idle));
        assert!(!g.should_accept_polled_sync(SyncStatus::Error));
        assert!(!g.should_accept_polled_sync(SyncStatus::Complete));
        assert!(g.should_accept_polled_sync(SyncStatus::Downloading));
        assert!(g.should_accept_polled_sync(SyncStatus::Staging));
        g.finish_launch();

        assert!(g.try_begin_sync(true, false, false));
        assert!(!g.should_accept_polled_sync(SyncStatus::Idle));
        assert!(g.should_accept_polled_sync(SyncStatus::Repairing));
        g.finish_sync();

        assert!(g.should_accept_polled_sync(SyncStatus::Idle));
    }

    #[test]
    fn play_button_display_reflects_every_state_immediately() {
        let mut g = ActionGuard::default();
        let mut prog = idle_progress();

        assert_eq!(
            resolve_play_button(false, false, false, &prog, &g),
            PlayButtonDisplay::Ready("Sign in to play")
        );
        assert_eq!(
            resolve_play_button(true, false, false, &prog, &g),
            PlayButtonDisplay::Ready("Play")
        );

        g.signing_in = true;
        assert_eq!(
            resolve_play_button(false, false, false, &prog, &g),
            PlayButtonDisplay::Busy("Signing in…")
        );
        g.signing_in = false;

        g.launching = true;
        assert_eq!(
            resolve_play_button(true, false, false, &prog, &g),
            PlayButtonDisplay::Busy("Starting…")
        );

        prog.status = SyncStatus::Checking;
        assert_eq!(
            resolve_play_button(true, false, false, &prog, &g),
            PlayButtonDisplay::Busy("Checking for updates…")
        );

        prog.status = SyncStatus::Staging;
        prog.message = "Starting Minecraft…".into();
        assert_eq!(
            resolve_play_button(true, false, false, &prog, &g),
            PlayButtonDisplay::Busy("Starting Minecraft…")
        );

        g.launching = false;
        prog.status = SyncStatus::Idle;
        assert_eq!(
            resolve_play_button(true, true, false, &prog, &g),
            PlayButtonDisplay::Playing
        );
        assert_eq!(
            resolve_play_button(true, false, true, &prog, &g),
            PlayButtonDisplay::Disabled("Busy…")
        );
    }

    #[test]
    fn sync_stop_auth_settings_mods_and_open_guards_block_reentrancy() {
        let mut g = ActionGuard::default();

        assert!(g.try_begin_sync(true, false, false));
        assert!(!g.try_begin_sync(false, false, false));
        assert!(!g.try_begin_launch(false, false));
        g.finish_sync();

        assert!(!g.try_begin_stop_game(false));
        assert!(g.try_begin_stop_game(true));
        assert!(!g.try_begin_stop_game(true));
        g.stopping_game = false;

        assert!(g.try_begin_sign_in());
        assert!(!g.try_begin_sign_in());
        assert!(!g.try_begin_sign_out());
        g.signing_in = false;

        assert!(g.try_begin_sign_out());
        assert!(!g.try_begin_sign_out());
        g.signing_out = false;

        assert!(g.try_begin_setting("java_args"));
        assert!(!g.try_begin_setting("java_args"));
        assert!(g.is_setting_pending("java_args"));
        g.finish_setting("java_args");
        assert!(!g.is_setting_pending("java_args"));

        assert!(g.try_begin_mod_toggle("iris".into()));
        assert!(!g.try_begin_mod_toggle("iris".into()));
        g.finish_mod_toggle("iris");

        assert!(g.try_begin_rp_remove("pack.zip".into()));
        assert!(!g.try_begin_rp_remove("pack.zip".into()));
        g.finish_rp_remove("pack.zip");

        let loc_key = open_location_key(KnownLocationId::GameDir).to_string();
        assert!(g.try_begin_open(loc_key.clone()));
        assert!(!g.try_begin_open(loc_key.clone()));
        assert!(g.is_open_pending(&loc_key));
        g.finish_open(&loc_key);
        assert!(!g.is_open_pending(&loc_key));
    }

    #[test]
    fn diagnostics_guards_block_double_click_and_concurrent_upload_export() {
        let mut g = ActionGuard::default();
        assert!(!g.is_diagnostics_busy());

        assert!(g.try_begin_diagnostics_upload());
        assert!(g.is_diagnostics_busy());
        assert!(!g.try_begin_diagnostics_upload());
        assert!(!g.try_begin_diagnostics_export());
        g.finish_diagnostics_upload();
        assert!(!g.is_diagnostics_busy());

        assert!(g.try_begin_diagnostics_export());
        assert!(g.is_diagnostics_busy());
        assert!(!g.try_begin_diagnostics_export());
        assert!(!g.try_begin_diagnostics_upload());
        g.finish_diagnostics_export();
        assert!(!g.is_diagnostics_busy());
    }
}
