use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::types::UpdateSettingsDto;

pub const LAUNCHER_ONLY_SETTING_KEYS: &[&str] = &[
    "closeOnGameStart",
    "trayOnGameStart",
    "minimizeToTray",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherOperationType {
    Sync,
    Repair,
    Move,
    Launch,
    ModMutation,
    Remove,
}

impl LauncherOperationType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sync => "sync",
            Self::Repair => "repair",
            Self::Move => "move",
            Self::Launch => "launch",
            Self::ModMutation => "mod-mutation",
            Self::Remove => "remove",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ActiveOperationInfo {
    pub id: String,
    pub op_type: LauncherOperationType,
    pub start_time_ms: u64,
    pub description: Option<String>,
}

#[derive(Debug, Error)]
pub enum OperationError {
    #[error("Launcher operations are blocked due to an unresolved startup recovery failure: {0}")]
    Blocked(String),
    #[error("Cannot start '{requested}': operation '{current}' is currently in progress.")]
    Busy {
        current: String,
        requested: String,
    },
    #[error("Cannot perform '{0}' while Minecraft is running.")]
    GameRunningConflict(String),
}

static OP_SEQ: AtomicU64 = AtomicU64::new(0);
static GAME_RUNNING: AtomicBool = AtomicBool::new(false);
static BLOCKED_REASON: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| Mutex::new(None));
static ACTIVE_OP: LazyLock<Mutex<Option<ActiveOperationInfo>>> = LazyLock::new(|| Mutex::new(None));

pub struct OperationScope {
    pub info: ActiveOperationInfo,
    released: Arc<AtomicBool>,
}

impl OperationScope {
    pub fn release(&self) {
        if self.released.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Ok(mut guard) = ACTIVE_OP.lock() {
            if guard.as_ref().is_some_and(|a| a.id == self.info.id) {
                *guard = None;
            }
        }
    }
}

impl Drop for OperationScope {
    fn drop(&mut self) {
        self.release();
    }
}

pub struct OperationCoordinator;

impl OperationCoordinator {
    pub fn set_game_running(running: bool) {
        GAME_RUNNING.store(running, Ordering::SeqCst);
    }

    pub fn is_game_running() -> bool {
        GAME_RUNNING.load(Ordering::SeqCst)
    }

    pub fn block_mutations(reason: impl Into<String>) {
        if let Ok(mut guard) = BLOCKED_REASON.lock() {
            *guard = Some(reason.into());
        }
    }

    pub fn is_blocked() -> bool {
        BLOCKED_REASON
            .lock()
            .ok()
            .is_some_and(|g| g.is_some())
    }

    pub fn get_blocked_reason() -> Option<String> {
        BLOCKED_REASON.lock().ok().and_then(|g| g.clone())
    }

    pub fn acquire(
        op_type: LauncherOperationType,
        description: Option<String>,
    ) -> Result<OperationScope, OperationError> {
        if let Some(reason) = Self::get_blocked_reason() {
            return Err(OperationError::Blocked(reason));
        }

        let mut active = ACTIVE_OP.lock().expect("active op lock poisoned");
        if let Some(curr) = active.as_ref() {
            return Err(OperationError::Busy {
                current: curr.op_type.as_str().to_string(),
                requested: op_type.as_str().to_string(),
            });
        }

        if Self::is_game_running() {
            return Err(OperationError::GameRunningConflict(
                op_type.as_str().to_string(),
            ));
        }

        let seq = OP_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let info = ActiveOperationInfo {
            id: format!("op-{now_ms}-{seq}"),
            op_type,
            start_time_ms: now_ms,
            description,
        };
        *active = Some(info.clone());
        Ok(OperationScope {
            info,
            released: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn assert_can_mutate(operation_name: &str) -> Result<(), OperationError> {
        if let Some(reason) = Self::get_blocked_reason() {
            return Err(OperationError::Blocked(reason));
        }
        if let Ok(guard) = ACTIVE_OP.lock() {
            if let Some(curr) = guard.as_ref() {
                return Err(OperationError::Busy {
                    current: curr.op_type.as_str().to_string(),
                    requested: operation_name.to_string(),
                });
            }
        }
        if Self::is_game_running() {
            return Err(OperationError::GameRunningConflict(
                operation_name.to_string(),
            ));
        }
        Ok(())
    }

    pub fn assert_can_mutate_while_game_runs(operation_name: &str) -> Result<(), OperationError> {
        if let Some(reason) = Self::get_blocked_reason() {
            return Err(OperationError::Blocked(reason));
        }
        if let Ok(guard) = ACTIVE_OP.lock() {
            if let Some(curr) = guard.as_ref() {
                return Err(OperationError::Busy {
                    current: curr.op_type.as_str().to_string(),
                    requested: operation_name.to_string(),
                });
            }
        }
        Ok(())
    }

    pub fn assert_can_update_settings(payload: &UpdateSettingsDto) -> Result<(), OperationError> {
        let has_non_launcher_only = payload.portal_url.is_some()
            || payload.selected_channel.is_some()
            || payload.allocated_ram_gb.is_some()
            || payload.no_sync.is_some()
            || payload.java_path.is_some()
            || payload.java_args.is_some()
            || payload.external_images.is_some()
            || payload.skip_auto_join.is_some();

        let has_launcher_only = payload.close_on_game_start.is_some()
            || payload.tray_on_game_start.is_some()
            || payload.minimize_to_tray.is_some();

        if has_launcher_only && !has_non_launcher_only {
            Self::assert_can_mutate_while_game_runs("update configuration")
        } else {
            Self::assert_can_mutate("update configuration")
        }
    }

    pub fn get_active() -> Option<ActiveOperationInfo> {
        ACTIVE_OP.lock().ok().and_then(|g| g.clone())
    }

    pub fn is_busy() -> bool {
        ACTIVE_OP.lock().ok().is_some_and(|g| g.is_some())
    }

    pub fn reset_for_testing() {
        GAME_RUNNING.store(false, Ordering::SeqCst);
        if let Ok(mut g) = BLOCKED_REASON.lock() {
            *g = None;
        }
        if let Ok(mut g) = ACTIVE_OP.lock() {
            *g = None;
        }
    }
}
