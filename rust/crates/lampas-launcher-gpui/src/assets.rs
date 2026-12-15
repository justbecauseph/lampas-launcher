use std::sync::Arc;

use gpui::{Image, ImageFormat, Svg, Window, prelude::*, px, rgb, svg};

pub const ICON_CHECK_SYNC: &[u8] = include_bytes!("../../../assets/icons/check-sync.svg");
pub const ICON_EXTERNAL_OPEN: &[u8] = include_bytes!("../../../assets/icons/external-open.svg");
pub const ICON_EXTERNAL_SM: &[u8] = include_bytes!("../../../assets/icons/external-sm.svg");
pub const ICON_FOLDER: &[u8] = include_bytes!("../../../assets/icons/folder.svg");
pub const ICON_HERO_MIST: &[u8] = include_bytes!("../../../assets/icons/hero-mist.svg");
pub const ICON_HERO_STARS: &[u8] = include_bytes!("../../../assets/icons/hero-stars.svg");
pub const ICON_LOGIN: &[u8] = include_bytes!("../../../assets/icons/login.svg");
pub const ICON_LOGOUT: &[u8] = include_bytes!("../../../assets/icons/logout.svg");
pub const ICON_NAV_LOGS: &[u8] = include_bytes!("../../../assets/icons/nav-logs.svg");
pub const ICON_NAV_MODS: &[u8] = include_bytes!("../../../assets/icons/nav-mods.svg");
pub const ICON_NAV_PLAY: &[u8] = include_bytes!("../../../assets/icons/nav-play.svg");
pub const ICON_NAV_RESOURCES: &[u8] = include_bytes!("../../../assets/icons/nav-resources.svg");
pub const ICON_NAV_SETTINGS: &[u8] = include_bytes!("../../../assets/icons/nav-settings.svg");
pub const ICON_NAV_WIKI: &[u8] = include_bytes!("../../../assets/icons/nav-wiki.svg");
pub const ICON_PLUS: &[u8] = include_bytes!("../../../assets/icons/plus.svg");
pub const ICON_REPAIR_COG: &[u8] = include_bytes!("../../../assets/icons/repair-cog.svg");

pub fn icon_svg(bytes: &'static [u8], size_px: f32, color: u32) -> Svg {
    svg().data(bytes).size(px(size_px)).text_color(rgb(color))
}

pub fn decode_gpui_image(mime: &str, bytes: &[u8]) -> Option<Arc<Image>> {
    let format = match mime.to_ascii_lowercase().as_str() {
        "image/png" => ImageFormat::Png,
        "image/jpeg" | "image/jpg" => ImageFormat::Jpeg,
        "image/webp" => ImageFormat::Webp,
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(format, bytes.to_vec())))
}

#[cfg(windows)]
pub fn apply_windows_window_icon(_window: &Window) {
    use std::ffi::c_void;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
    };
    use windows::core::BOOL;

    const WM_SETICON: u32 = 0x0080;
    const ICON_SMALL: usize = 0;
    const ICON_BIG: usize = 1;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn LoadIconW(h_instance: *mut c_void, lp_icon_name: *const u16) -> *mut c_void;
        fn SendMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                return BOOL(1);
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == std::process::id() {
                let target = &mut *(lparam.0 as *mut Option<HWND>);
                if target.is_none() {
                    *target = Some(hwnd);
                    return BOOL(0);
                }
            }
            BOOL(1)
        }
    }

    let mut found: Option<HWND> = None;
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut found as *mut _ as isize));
    }
    let Some(hwnd) = found else {
        return;
    };

    unsafe {
        let h_inst = GetModuleHandleW(std::ptr::null());
        let h_icon = LoadIconW(h_inst, 1usize as *const u16);
        if !h_icon.is_null() {
            let hwnd_ptr = hwnd.0;
            SendMessageW(hwnd_ptr, WM_SETICON, ICON_BIG, h_icon as isize);
            SendMessageW(hwnd_ptr, WM_SETICON, ICON_SMALL, h_icon as isize);
        }
    }
}

#[cfg(not(windows))]
pub fn apply_windows_window_icon(_window: &Window) {}
