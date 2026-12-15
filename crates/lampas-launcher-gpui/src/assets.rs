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
pub fn hwnd_from_window(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(windows))]
pub fn hwnd_from_window(_window: &Window) -> Option<isize> {
    None
}

#[cfg(windows)]
pub fn is_window_iconic(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::IsIconic;
    unsafe { IsIconic(HWND(hwnd as *mut _)).as_bool() }
}

#[cfg(not(windows))]
pub fn is_window_iconic(_hwnd: isize) -> bool {
    false
}

#[cfg(windows)]
pub fn show_or_hide_hwnd(hwnd: isize, show: bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SW_HIDE, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    };
    let h = HWND(hwnd as *mut _);
    unsafe {
        if show {
            let _ = ShowWindow(h, SW_SHOW);
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        } else {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

#[cfg(not(windows))]
pub fn show_or_hide_hwnd(_hwnd: isize, _show: bool) {}

#[cfg(windows)]
pub fn apply_windows_window_icon(window: &Window) {
    use std::ffi::c_void;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::LoadIconW;
    use windows::core::PCWSTR;

    const WM_SETICON: u32 = 0x0080;
    const ICON_SMALL: usize = 0;
    const ICON_BIG: usize = 1;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SendMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    }

    let Some(hwnd) = hwnd_from_window(window) else {
        return;
    };

    unsafe {
        let Ok(h_inst) = GetModuleHandleW(None) else {
            return;
        };
        if let Ok(h_icon) = LoadIconW(Some(h_inst.into()), PCWSTR(std::ptr::dangling::<u16>()))
            && !h_icon.is_invalid()
        {
            let hwnd_ptr = hwnd as *mut c_void;
            SendMessageW(hwnd_ptr, WM_SETICON, ICON_BIG, h_icon.0 as isize);
            SendMessageW(hwnd_ptr, WM_SETICON, ICON_SMALL, h_icon.0 as isize);
        }
    }
}

#[cfg(not(windows))]
pub fn apply_windows_window_icon(_window: &Window) {}
