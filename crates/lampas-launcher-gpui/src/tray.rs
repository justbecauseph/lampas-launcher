#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    Restore,
    Quit,
}

#[cfg(windows)]
mod imp {
    use std::cell::Cell;
    use std::sync::OnceLock;

    use async_channel::Sender;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        GWLP_USERDATA, GetCursorPos, GetSystemMetrics, GetWindowLongPtrW, HICON, IMAGE_ICON,
        LR_SHARED, LoadIconW, LoadImageW, MF_SEPARATOR, MF_STRING, PostMessageW, RegisterClassW,
        RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow, SetWindowLongPtrW,
        TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP, WM_CONTEXTMENU,
        WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NCDESTROY, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::{PCWSTR, w};

    use super::TrayEvent;

    pub const WM_TRAY_ICON: u32 = WM_APP + 1;
    const TRAY_UID: u32 = 1;
    const MENU_RESTORE_ID: usize = 1001;
    const MENU_QUIT_ID: usize = 1002;

    static TASKBAR_CREATED_MSG: OnceLock<u32> = OnceLock::new();

    fn taskbar_created_msg() -> u32 {
        *TASKBAR_CREATED_MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
    }

    struct TrayWindowState {
        sender: Sender<TrayEvent>,
        visible: Cell<bool>,
        game_running: Cell<bool>,
        icon: HICON,
    }

    pub struct TrayHost {
        hwnd: HWND,
        state: Box<TrayWindowState>,
    }

    impl TrayHost {
        pub fn new(sender: Sender<TrayEvent>) -> anyhow::Result<Self> {
            let hinst = unsafe { GetModuleHandleW(None)? };
            let _ = taskbar_created_msg();
            let _ = crate::single_instance::activate_message_id();

            let class_name = w!("LampasTrayMsgWindow");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(tray_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            unsafe {
                RegisterClassW(&wc);
            }

            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    class_name,
                    w!("Lampas Launcher Tray"),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(hinst.into()),
                    None,
                )?
            };

            let icon = unsafe {
                let cx = GetSystemMetrics(SM_CXSMICON);
                let cy = GetSystemMetrics(SM_CYSMICON);
                match LoadImageW(
                    Some(hinst.into()),
                    PCWSTR(std::ptr::dangling::<u16>()),
                    IMAGE_ICON,
                    cx,
                    cy,
                    LR_SHARED,
                ) {
                    Ok(h) if !h.is_invalid() => HICON(h.0),
                    _ => LoadIconW(Some(hinst.into()), PCWSTR(std::ptr::dangling::<u16>()))
                        .unwrap_or_default(),
                }
            };

            let mut state = Box::new(TrayWindowState {
                sender,
                visible: Cell::new(false),
                game_running: Cell::new(false),
                icon,
            });

            unsafe {
                SetWindowLongPtrW(
                    hwnd,
                    GWLP_USERDATA,
                    (&mut *state as *mut TrayWindowState) as isize,
                );
            }

            Ok(Self { hwnd, state })
        }

        pub fn tray_hwnd(&self) -> isize {
            self.hwnd.0 as isize
        }

        pub fn is_visible(&self) -> bool {
            self.state.visible.get()
        }

        pub fn show(&self, game_running: bool) {
            self.state.game_running.set(game_running);
            let nid = build_notify_icon_data(self.hwnd, self.state.icon, game_running);
            if self.state.visible.get() {
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
                }
            } else {
                let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
                if ok {
                    self.state.visible.set(true);
                }
            }
        }

        pub fn update_tooltip(&self, game_running: bool) {
            if self.state.game_running.get() == game_running && self.state.visible.get() {
                return;
            }
            self.state.game_running.set(game_running);
            if self.state.visible.get() {
                let nid = build_notify_icon_data(self.hwnd, self.state.icon, game_running);
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
                }
            }
        }

        pub fn hide(&self) {
            if !self.state.visible.get() {
                return;
            }
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_UID,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.state.visible.set(false);
        }
    }

    impl Drop for TrayHost {
        fn drop(&mut self) {
            self.hide();
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }

    fn build_notify_icon_data(hwnd: HWND, icon: HICON, game_running: bool) -> NOTIFYICONDATAW {
        let mut tip = [0u16; 128];
        let text = if game_running {
            "Lampas Launcher (Minecraft is running)"
        } else {
            "Lampas Launcher"
        };
        for (dst, src) in tip.iter_mut().take(127).zip(text.encode_utf16()) {
            *dst = src;
        }
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_UID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: icon,
            szTip: tip,
            ..Default::default()
        }
    }

    fn show_tray_context_menu(hwnd: HWND, state: &TrayWindowState) {
        let game_running = state.game_running.get();
        let quit_label = if game_running {
            w!("Quit launcher (Minecraft keeps running)")
        } else {
            w!("Quit Lampas Launcher")
        };

        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let _ = AppendMenuW(menu, MF_STRING, MENU_RESTORE_ID, w!("Open Lampas Launcher"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT_ID, quit_label);

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                Some(0),
                hwnd,
                None,
            );
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);

            if cmd.0 as usize == MENU_RESTORE_ID {
                let _ = state.sender.try_send(TrayEvent::Restore);
            } else if cmd.0 as usize == MENU_QUIT_ID {
                let _ = state.sender.try_send(TrayEvent::Quit);
            }
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_NCDESTROY {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            return LRESULT(0);
        }

        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const TrayWindowState;

        if !ptr.is_null() {
            let state = unsafe { &*ptr };
            if msg == taskbar_created_msg() && state.visible.get() {
                let nid = build_notify_icon_data(hwnd, state.icon, state.game_running.get());
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
                }
                return LRESULT(0);
            }

            if msg == crate::single_instance::activate_message_id()
                && wparam.0 == crate::single_instance::ACTIVATE_MAGIC_WPARAM
            {
                let _ = state.sender.try_send(TrayEvent::Restore);
                return LRESULT(0);
            }

            if msg == WM_TRAY_ICON {
                let event_code = (lparam.0 as u32) & 0xffff;
                match event_code {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        let _ = state.sender.try_send(TrayEvent::Restore);
                        return LRESULT(0);
                    }
                    WM_RBUTTONUP | WM_CONTEXTMENU => {
                        show_tray_context_menu(hwnd, state);
                        return LRESULT(0);
                    }
                    _ => {}
                }
            }
        }

        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::TrayEvent;
    use async_channel::Sender;

    pub struct TrayHost;

    impl TrayHost {
        pub fn new(_sender: Sender<TrayEvent>) -> anyhow::Result<Self> {
            Ok(Self)
        }
        pub fn tray_hwnd(&self) -> isize {
            0
        }
        pub fn is_visible(&self) -> bool {
            false
        }
        pub fn show(&self, _game_running: bool) {}
        pub fn update_tooltip(&self, _game_running: bool) {}
        pub fn hide(&self) {}
    }
}

pub use imp::TrayHost;
#[cfg(windows)]
pub use imp::WM_TRAY_ICON;
