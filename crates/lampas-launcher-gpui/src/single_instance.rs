#[cfg(windows)]
mod imp {
    use std::sync::OnceLock;

    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM,
    };
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{
        ASFW_ANY, AllowSetForegroundWindow, FindWindowW, RegisterWindowMessageW, SendNotifyMessageW,
    };
    use windows::core::{PCWSTR, w};

    static ACTIVATE_MSG: OnceLock<u32> = OnceLock::new();

    pub fn activate_message_id() -> u32 {
        *ACTIVATE_MSG.get_or_init(|| unsafe {
            RegisterWindowMessageW(w!("LampasLauncher_ActivateExistingInstance_v1"))
        })
    }

    pub struct SingleInstanceGuard {
        handle: HANDLE,
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            if !self.handle.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.handle);
                }
            }
        }
    }

    pub enum SingleInstanceOutcome {
        Primary(SingleInstanceGuard),
        ActivatedExisting,
    }

    pub fn acquire_or_activate() -> SingleInstanceOutcome {
        let Ok(handle) = (unsafe {
            CreateMutexW(
                None,
                false,
                w!("Local\\TownLampasLauncherSingleInstance_v1"),
            )
        }) else {
            return SingleInstanceOutcome::Primary(SingleInstanceGuard {
                handle: HANDLE::default(),
            });
        };

        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(handle);
            }
            if let Ok(hwnd) = unsafe { FindWindowW(w!("LampasTrayMsgWindow"), PCWSTR::null()) }
                && !hwnd.0.is_null()
            {
                unsafe {
                    let _ = AllowSetForegroundWindow(ASFW_ANY);
                    let _ = SendNotifyMessageW(hwnd, activate_message_id(), WPARAM(0), LPARAM(0));
                }
            }
            return SingleInstanceOutcome::ActivatedExisting;
        }

        SingleInstanceOutcome::Primary(SingleInstanceGuard { handle })
    }
}

#[cfg(not(windows))]
mod imp {
    use std::fs::{File, OpenOptions, TryLockError};
    use std::path::PathBuf;

    pub struct SingleInstanceGuard {
        _file: Option<File>,
    }

    pub enum SingleInstanceOutcome {
        Primary(SingleInstanceGuard),
        ActivatedExisting,
    }

    #[cfg(unix)]
    fn current_uid() -> u32 {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/proc/self")
            .map(|m| m.uid())
            .unwrap_or(0)
    }

    #[cfg(not(unix))]
    fn current_uid() -> u32 {
        0
    }

    fn lock_file_path() -> PathBuf {
        if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
            && !dir.is_empty()
        {
            return PathBuf::from(dir).join("lampas-launcher.lock");
        }
        std::env::temp_dir().join(format!("lampas-launcher-{}.lock", current_uid()))
    }

    pub fn acquire_or_activate() -> SingleInstanceOutcome {
        let path = lock_file_path();
        let Ok(file) = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
        else {
            return SingleInstanceOutcome::Primary(SingleInstanceGuard { _file: None });
        };

        match file.try_lock() {
            Ok(()) => SingleInstanceOutcome::Primary(SingleInstanceGuard { _file: Some(file) }),
            Err(TryLockError::WouldBlock) => {
                eprintln!("Lampas Launcher is already running.");
                SingleInstanceOutcome::ActivatedExisting
            }
            Err(TryLockError::Error(_)) => {
                SingleInstanceOutcome::Primary(SingleInstanceGuard { _file: None })
            }
        }
    }
}

#[cfg(windows)]
pub use imp::activate_message_id;
#[allow(unused_imports)]
pub use imp::{SingleInstanceGuard, SingleInstanceOutcome, acquire_or_activate};
