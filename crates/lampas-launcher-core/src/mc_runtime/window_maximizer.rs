use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(windows)]
use std::time::{Duration, Instant};

#[cfg(windows)]
const WAIT_TIMEOUT_SECS: u64 = 600;
#[cfg(windows)]
const POLL_INTERVAL_MS: u64 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum MaximizeExit {
    Maximized = 0,
    TimedOut = 1,
    ProcessGone = 2,
    NotMaximizable = 3,
}

pub struct WindowMaximizerHandle {
    cancel: Arc<AtomicBool>,
}

impl WindowMaximizerHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

pub fn maximize_game_window<F>(pid: u32, on_result: F) -> Option<WindowMaximizerHandle>
where
    F: FnOnce(Option<MaximizeExit>) + Send + 'static,
{
    if !cfg!(windows) || pid == 0 {
        return None;
    }

    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_clone = Arc::clone(&cancel);

    #[cfg(windows)]
    {
        std::thread::spawn(move || {
            let result = run_win32_maximize_loop(pid, &cancel_clone);
            if !cancel_clone.load(Ordering::Acquire) {
                on_result(Some(result));
            }
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (cancel_clone, on_result);
    }

    Some(WindowMaximizerHandle { cancel })
}

#[cfg(windows)]
fn run_win32_maximize_loop(pid: u32, cancel: &AtomicBool) -> MaximizeExit {
    use super::game_session::OwnedHandle;
    use windows::Win32::Foundation::{HWND, LPARAM, STILL_ACTIVE};
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_STYLE, GetClassNameW, GetWindowLongW, GetWindowThreadProcessId,
        IsWindowVisible, SW_MAXIMIZE, ShowWindow, WS_MAXIMIZEBOX,
    };
    use windows::core::BOOL;

    struct SearchState {
        target_pid: u32,
        found: Option<HWND>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let state = &mut *(lparam.0 as *mut SearchState);
            let mut win_pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
            if win_pid != state.target_pid || !IsWindowVisible(hwnd).as_bool() {
                return BOOL(1);
            }
            let mut buf = [0u16; 64];
            let len = GetClassNameW(hwnd, &mut buf);
            if len > 0 {
                let name = String::from_utf16_lossy(&buf[..len as usize]);
                if name == "GLFW30" {
                    state.found = Some(hwnd);
                    return BOOL(0);
                }
            }
            BOOL(1)
        }
    }

    let is_pid_alive = || -> bool {
        unsafe {
            let Ok(raw) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return false;
            };
            let handle = OwnedHandle(raw);
            let mut exit_code: u32 = 0;
            let ok = GetExitCodeProcess(handle.0, &mut exit_code).is_ok();
            ok && exit_code == STILL_ACTIVE.0 as u32
        }
    };

    let deadline = Instant::now() + Duration::from_secs(WAIT_TIMEOUT_SECS);
    while Instant::now() < deadline {
        if cancel.load(Ordering::Acquire) {
            return MaximizeExit::ProcessGone;
        }
        if !is_pid_alive() {
            return MaximizeExit::ProcessGone;
        }
        let mut state = SearchState {
            target_pid: pid,
            found: None,
        };
        unsafe {
            let _ = EnumWindows(
                Some(enum_proc),
                LPARAM(&mut state as *mut SearchState as isize),
            );
        }
        if let Some(hwnd) = state.found {
            let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
            if (style & WS_MAXIMIZEBOX.0) == 0 {
                return MaximizeExit::NotMaximizable;
            }
            unsafe {
                let _ = ShowWindow(hwnd, SW_MAXIMIZE);
            }
            return MaximizeExit::Maximized;
        }
        std::thread::sleep(Duration::from_millis(POLL_INTERVAL_MS));
    }

    MaximizeExit::TimedOut
}
