#[cfg(windows)]
mod imp {
    use std::sync::OnceLock;

    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM,
    };
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, RegisterWindowMessageW,
        SendNotifyMessageW,
    };
    use windows::core::{PCWSTR, w};

    pub const ACTIVATE_MAGIC_WPARAM: usize = 0x4C41_4D50; // "LAMP"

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
            let found = unsafe { FindWindowW(w!("LampasTrayMsgWindow"), PCWSTR::null()) };
            if let Ok(hwnd) = found
                && !hwnd.0.is_null()
            {
                unsafe {
                    let mut pid: u32 = 0;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    if pid != 0 {
                        let _ = AllowSetForegroundWindow(pid);
                    }
                    let _ = SendNotifyMessageW(
                        hwnd,
                        activate_message_id(),
                        WPARAM(ACTIVATE_MAGIC_WPARAM),
                        LPARAM(0),
                    );
                }
            } else {
                eprintln!(
                    "lampas-launcher: another instance holds the mutex but its tray window was not found"
                );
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

    #[cfg(target_os = "linux")]
    const O_NOFOLLOW_FLAG: i32 = 0o400000;
    #[cfg(target_os = "macos")]
    const O_NOFOLLOW_FLAG: i32 = 0x0100;
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    const O_NOFOLLOW_FLAG: i32 = 0;

    fn lock_file_path() -> PathBuf {
        let dir = if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR")
            && !xdg.is_empty()
        {
            Some(PathBuf::from(xdg).join("lampas-launcher"))
        } else if let Some(home) = std::env::var_os("HOME")
            && !home.is_empty()
        {
            Some(
                PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("lampas-launcher"),
            )
        } else {
            None
        };

        if let Some(private_dir) = dir {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let _ = std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(&private_dir);
            }
            #[cfg(not(unix))]
            {
                let _ = std::fs::create_dir_all(&private_dir);
            }
            return private_dir.join("instance.lock");
        }

        std::env::temp_dir().join(format!("lampas-launcher-{}.lock", current_uid()))
    }

    pub fn acquire_or_activate() -> SingleInstanceOutcome {
        let path = lock_file_path();
        if let Ok(meta) = std::fs::symlink_metadata(&path)
            && meta.file_type().is_symlink()
        {
            eprintln!("Refusing symlinked instance lock path.");
            return SingleInstanceOutcome::ActivatedExisting;
        }

        let mut opts = OpenOptions::new();
        opts.create(true).read(true).write(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
            if O_NOFOLLOW_FLAG != 0 {
                opts.custom_flags(O_NOFOLLOW_FLAG);
            }
        }

        let Ok(file) = opts.open(&path) else {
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
pub use imp::{ACTIVATE_MAGIC_WPARAM, activate_message_id};
#[allow(unused_imports)]
pub use imp::{SingleInstanceGuard, SingleInstanceOutcome, acquire_or_activate};
