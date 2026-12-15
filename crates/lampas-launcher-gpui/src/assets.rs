use std::sync::{Arc, OnceLock};

use gpui::{Image, ImageFormat, Svg, Window, prelude::*, px, rgb, svg};

pub const ICON_CHECK_SYNC: &[u8] = include_bytes!("../../../assets/icons/check-sync.svg");
pub const ICON_EXTERNAL_OPEN: &[u8] = include_bytes!("../../../assets/icons/external-open.svg");
pub const ICON_EXTERNAL_SM: &[u8] = include_bytes!("../../../assets/icons/external-sm.svg");
pub const ICON_FOLDER: &[u8] = include_bytes!("../../../assets/icons/folder.svg");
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

pub const MIST_SLOW_PNG: &[u8] = include_bytes!("../../../assets/mist-slow.png");
pub const MIST_FAST_PNG: &[u8] = include_bytes!("../../../assets/mist-fast.png");

pub fn hero_mist_slow_image() -> Arc<Image> {
    static IMG: OnceLock<Arc<Image>> = OnceLock::new();
    IMG.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, MIST_SLOW_PNG.to_vec())))
        .clone()
}

pub fn hero_mist_fast_image() -> Arc<Image> {
    static IMG: OnceLock<Arc<Image>> = OnceLock::new();
    IMG.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, MIST_FAST_PNG.to_vec())))
        .clone()
}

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
const APP_ICON_ICO: &[u8] = include_bytes!("../../../assets/lampas.ico");

#[cfg(windows)]
const APP_ICON_RESOURCE_ID: windows::core::PCWSTR =
    windows::core::PCWSTR(std::ptr::without_provenance::<u16>(1));

#[cfg(windows)]
fn select_ico_entry(ico: &[u8], target_px: u32) -> Option<&[u8]> {
    if ico.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 {
        return None;
    }

    let mut best: Option<(u32, bool, &[u8])> = None;
    for idx in 0..count {
        let dir_off = 6 + idx * 16;
        let dir = ico.get(dir_off..dir_off + 16)?;
        let width = if dir[0] == 0 { 256 } else { dir[0] as u32 };
        let size = u32::from_le_bytes([dir[8], dir[9], dir[10], dir[11]]) as usize;
        let offset = u32::from_le_bytes([dir[12], dir[13], dir[14], dir[15]]) as usize;
        let Some(slice) = offset
            .checked_add(size)
            .and_then(|end| ico.get(offset..end))
        else {
            continue;
        };
        let dist = width.abs_diff(target_px);
        let ge_target = width >= target_px;
        let replace = match best {
            None => true,
            Some((best_dist, best_ge, _)) => {
                dist < best_dist || (dist == best_dist && ge_target && !best_ge)
            }
        };
        if replace {
            best = Some((dist, ge_target, slice));
        }
    }

    best.map(|(_, _, slice)| slice)
}

#[cfg(windows)]
pub fn load_windows_app_icon(
    small: bool,
) -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, GetSystemMetrics, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LR_SHARED,
        LoadIconW, LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
    };

    static SMALL_ICON: OnceLock<Option<isize>> = OnceLock::new();
    static BIG_ICON: OnceLock<Option<isize>> = OnceLock::new();

    let cache = if small { &SMALL_ICON } else { &BIG_ICON };
    let cached = *cache.get_or_init(|| unsafe {
        let (cx, cy) = if small {
            (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON))
        } else {
            (GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CYICON))
        };

        if let Ok(h_inst) = GetModuleHandleW(None) {
            if let Ok(h) = LoadImageW(
                Some(h_inst.into()),
                APP_ICON_RESOURCE_ID,
                IMAGE_ICON,
                cx,
                cy,
                LR_SHARED,
            ) && !h.is_invalid()
            {
                return Some(h.0 as isize);
            }

            if let Ok(h) = LoadIconW(Some(h_inst.into()), APP_ICON_RESOURCE_ID)
                && !h.is_invalid()
            {
                return Some(h.0 as isize);
            }
        }

        let target_px = cx.max(1) as u32;
        if let Some(entry) = select_ico_entry(APP_ICON_ICO, target_px)
            && let Ok(h) = CreateIconFromResourceEx(
                entry,
                true,
                0x0003_0000,
                cx.max(1),
                cy.max(1),
                LR_DEFAULTCOLOR,
            )
            && !h.is_invalid()
        {
            return Some(h.0 as isize);
        }

        None
    });

    cached.map(|raw| HICON(raw as *mut _))
}

#[cfg(windows)]
pub fn apply_windows_window_icon(window: &Window) {
    use std::ffi::c_void;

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

    let hwnd_ptr = hwnd as *mut c_void;
    unsafe {
        if let Some(big) = load_windows_app_icon(false) {
            SendMessageW(hwnd_ptr, WM_SETICON, ICON_BIG, big.0 as isize);
        }
        if let Some(small) = load_windows_app_icon(true) {
            SendMessageW(hwnd_ptr, WM_SETICON, ICON_SMALL, small.0 as isize);
        }
    }
}

#[cfg(not(windows))]
pub fn apply_windows_window_icon(_window: &Window) {}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn windows_app_icon_resource_id_is_1_and_loads() {
        assert_eq!(APP_ICON_RESOURCE_ID.0 as usize, 1);
        let small = load_windows_app_icon(true);
        let big = load_windows_app_icon(false);
        assert!(small.is_some_and(|h| !h.is_invalid()));
        assert!(big.is_some_and(|h| !h.is_invalid()));
    }
}
