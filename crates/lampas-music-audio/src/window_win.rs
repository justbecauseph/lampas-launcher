#![cfg(windows)]

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateSolidBrush, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, EndPaint, FONT_CHARSET, FONT_CLIP_PRECISION,
    FONT_OUTPUT_PRECISION, FONT_QUALITY, FillRect, GetStockObject, HBRUSH, HFONT, InvalidateRect,
    NULL_BRUSH, PAINTSTRUCT, PS_SOLID, Rectangle, SRCCOPY, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW, GetSystemMetrics, HICON, ICON_BIG,
    ICON_SMALL, IDC_ARROW, IDC_HAND, IDI_APPLICATION, IMAGE_ICON, LR_SHARED, LoadCursorW,
    LoadIconW, LoadImageW, MSG, PostMessageW, PostQuitMessage, RegisterClassW, SM_CXICON,
    SM_CXSMICON, SM_CYICON, SM_CYSMICON, SW_MINIMIZE, SW_SHOW, SW_SHOWMINNOACTIVE, SendMessageW,
    SetCursor, ShowWindow, TranslateMessage, WM_APP, WM_CLOSE, WM_DESTROY, WM_DPICHANGED,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_SETCURSOR, WM_SETICON,
    WNDCLASSW, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
};
use windows::core::{PCWSTR, w};

use crate::mixer::{AudioMixer, StatusSnapshot};

const WM_APP_QUIT: u32 = WM_APP + 1;
const WM_APP_REFRESH: u32 = WM_APP + 2;
const VK_ESCAPE_KEY: usize = 0x1B;
const APP_ICON_RESOURCE_ID: PCWSTR = PCWSTR(std::ptr::without_provenance::<u16>(1));

// Maraha palette tokens (Win32 COLORREF is 0x00BBGGRR)
const COL_VAULT: u32 = 0x0026_1014; // #141026
const COL_VAULT_DEEP: u32 = 0x0018_0A0D; // #0d0a18
const COL_DUSK_RAISED: u32 = 0x003B_1F2A; // #2a1f3b
const COL_DUSK_HOVER: u32 = 0x004F_2A3B; // #3b2a4f
const COL_HAIRLINE_VAULT: u32 = 0x003E_2E34; // rgba(236,230,218,0.14) over #141026
const COL_HAIRLINE_CARD: u32 = 0x0054_3D47; // rgba(236,230,218,0.14) over #2a1f3b
const COL_GILT: u32 = 0x005C_B4E2; // #e2b45c
const COL_GILT_BRIGHT: u32 = 0x007E_CBF0; // #f0cb7e
const COL_MIASMA: u32 = 0x0095_AF9D; // #9daf95
const COL_MIASMA_DEEP: u32 = 0x005A_6F5E; // #5e6f5a
const COL_BONE: u32 = 0x00DA_E6EC; // #ece6da
const COL_ASH: u32 = 0x00B0_9DA4; // #a49db0

const LOGICAL_CLIENT_W: i32 = 620;
const LOGICAL_CLIENT_H: i32 = 504;

const HOVER_NONE: u8 = 0;
const HOVER_MIXER_BTN: u8 = 1;
const HOVER_MINIMIZE_BTN: u8 = 2;

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: HWND,
        dw_attribute: u32,
        pv_attribute: *const i32,
        cb_attribute: u32,
    ) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetDpiForWindow(hwnd: HWND) -> u32;
    fn SetProcessDpiAwarenessContext(value: isize) -> i32;
}

static WINDOW_STATE: OnceLock<WindowState> = OnceLock::new();

struct WindowState {
    mixer: Arc<Mutex<AudioMixer>>,
    shutdown: Arc<AtomicBool>,
    hwnd: AtomicIsize,
    hovered_btn: AtomicU8,
}

#[derive(Clone)]
pub struct WindowHandle;

impl WindowHandle {
    pub fn notify_refresh(&self) {
        if let Some(st) = WINDOW_STATE.get() {
            let raw = st.hwnd.load(Ordering::Acquire);
            if raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut _)),
                        WM_APP_REFRESH,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }

    pub fn request_quit(&self) {
        if let Some(st) = WINDOW_STATE.get() {
            let raw = st.hwnd.load(Ordering::Acquire);
            if raw != 0 {
                unsafe {
                    let _ =
                        PostMessageW(Some(HWND(raw as *mut _)), WM_APP_QUIT, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
}

pub fn init_window_state(mixer: Arc<Mutex<AudioMixer>>, shutdown: Arc<AtomicBool>) -> WindowHandle {
    let _ = WINDOW_STATE.set(WindowState {
        mixer,
        shutdown,
        hwnd: AtomicIsize::new(0),
        hovered_btn: AtomicU8::new(HOVER_NONE),
    });
    WindowHandle
}

fn enable_per_monitor_dpi_v2() {
    // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 == (DPI_AWARENESS_CONTEXT)-4
    unsafe {
        let _ = SetProcessDpiAwarenessContext(-4isize);
    }
}

fn enable_dark_title_bar(hwnd: HWND) {
    let enabled: i32 = 1;
    unsafe {
        // DWMWA_USE_IMMERSIVE_DARK_MODE (20 on Win10 20H1+/Win11, 19 on older Win10)
        if DwmSetWindowAttribute(hwnd, 20, &enabled, std::mem::size_of::<i32>() as u32) != 0 {
            let _ = DwmSetWindowAttribute(hwnd, 19, &enabled, std::mem::size_of::<i32>() as u32);
        }
    }
}

fn window_dpi(hwnd: HWND) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi >= 96 { dpi as i32 } else { 96 }
}

fn scale_px(logical: i32, dpi: i32) -> i32 {
    (logical * dpi + 48) / 96
}

fn button_rects(client: RECT, dpi: i32) -> (RECT, RECT) {
    let pad_x = scale_px(24, dpi);
    let pad_b = scale_px(18, dpi);
    let btn_h = scale_px(32, dpi);
    let gap = scale_px(10, dpi);
    let min_w = scale_px(96, dpi);
    let mixer_w = scale_px(124, dpi);

    let bottom = client.bottom - pad_b;
    let top = bottom - btn_h;
    let min_rect = RECT {
        left: client.right - pad_x - min_w,
        top,
        right: client.right - pad_x,
        bottom,
    };
    let mixer_rect = RECT {
        left: min_rect.left - gap - mixer_w,
        top,
        right: min_rect.left - gap,
        bottom,
    };
    (mixer_rect, min_rect)
}

fn hit_test_buttons(hwnd: HWND, lparam: LPARAM) -> u8 {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    let mut client = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
        return HOVER_NONE;
    }
    let dpi = window_dpi(hwnd);
    let (mixer_rect, min_rect) = button_rects(client, dpi);
    let pt = POINT { x, y };
    if pt_in_rect(pt, min_rect) {
        HOVER_MINIMIZE_BTN
    } else if pt_in_rect(pt, mixer_rect) {
        HOVER_MIXER_BTN
    } else {
        HOVER_NONE
    }
}

fn pt_in_rect(pt: POINT, r: RECT) -> bool {
    pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
}

fn open_windows_volume_mixer() {
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            w!("ms-settings:apps-volume"),
            None,
            None,
            SW_SHOW,
        );
    }
}

fn load_app_icon(hinstance: HINSTANCE, small: bool) -> HICON {
    unsafe {
        let (cx, cy) = if small {
            (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON))
        } else {
            (GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CYICON))
        };
        if let Ok(handle) = LoadImageW(
            Some(hinstance),
            APP_ICON_RESOURCE_ID,
            IMAGE_ICON,
            cx,
            cy,
            LR_SHARED,
        ) && !handle.is_invalid()
        {
            return HICON(handle.0);
        }
        if let Ok(icon) = LoadIconW(Some(hinstance), APP_ICON_RESOURCE_ID)
            && !icon.is_invalid()
        {
            return icon;
        }
        LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
    }
}

/// Runs the native Win32 message loop for the "Lampas Music Audio" window.
///
/// The window starts minimized (`SW_SHOWMINNOACTIVE`) without `WS_EX_TOOLWINDOW`,
/// so OBS Studio's built-in "Application Audio Capture (BETA)" discovers it as
/// `[lampas-music-audio.exe]: Lampas Music Audio` without stealing focus from Minecraft.
pub fn run_window_loop() {
    enable_per_monitor_dpi_v2();

    unsafe {
        let hmodule = GetModuleHandleW(None).unwrap_or_default();
        let hinstance = HINSTANCE(hmodule.0);
        let class_name = w!("LampasMusicAudioWindow");
        let big_icon = load_app_icon(hinstance, false);
        let small_icon = load_app_icon(hinstance, true);

        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            hIcon: big_icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(GetStockObject(NULL_BRUSH).0),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut init_rect = RECT {
            left: 0,
            top: 0,
            right: LOGICAL_CLIENT_W,
            bottom: LOGICAL_CLIENT_H,
        };
        let _ = AdjustWindowRectEx(&mut init_rect, style, false, Default::default());

        let hwnd = match CreateWindowExW(
            Default::default(),
            class_name,
            w!("Lampas Music Audio"),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            init_rect.right - init_rect.left,
            init_rect.bottom - init_rect.top,
            None,
            None,
            Some(hinstance),
            None,
        ) {
            Ok(h) => h,
            Err(_) => return,
        };

        // Re-adjust exact window size for the window's actual monitor DPI.
        let dpi = window_dpi(hwnd);
        if dpi != 96 {
            let mut scaled = RECT {
                left: 0,
                top: 0,
                right: scale_px(LOGICAL_CLIENT_W, dpi),
                bottom: scale_px(LOGICAL_CLIENT_H, dpi),
            };
            let _ = AdjustWindowRectEx(&mut scaled, style, false, Default::default());
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                hwnd,
                None,
                0,
                0,
                scaled.right - scaled.left,
                scaled.bottom - scaled.top,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
            );
        }

        enable_dark_title_bar(hwnd);

        let _ = SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(big_icon.0 as isize)),
        );
        let _ = SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(small_icon.0 as isize)),
        );

        if let Some(st) = WINDOW_STATE.get() {
            st.hwnd.store(hwnd.0 as isize, Ordering::Release);
        }

        let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_APP_REFRESH => {
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_APP_QUIT => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if lparam.0 != 0 {
                let suggested = unsafe { *(lparam.0 as *const RECT) };
                let _ = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER
                            | windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
                    )
                };
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let hit = hit_test_buttons(hwnd, lparam);
            if let Some(st) = WINDOW_STATE.get() {
                let prev = st.hovered_btn.swap(hit, Ordering::AcqRel);
                if prev != hit {
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let hovered = WINDOW_STATE
                .get()
                .map(|st| st.hovered_btn.load(Ordering::Acquire))
                .unwrap_or(HOVER_NONE);
            if hovered != HOVER_NONE
                && let Ok(hand) = unsafe { LoadCursorW(None, IDC_HAND) }
            {
                unsafe { SetCursor(Some(hand)) };
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_LBUTTONUP => {
            match hit_test_buttons(hwnd, lparam) {
                HOVER_MIXER_BTN => open_windows_volume_mixer(),
                HOVER_MINIMIZE_BTN => {
                    let _ = unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 == VK_ESCAPE_KEY {
                let _ = unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            // While Minecraft is still connected, clicking X minimizes instead of killing music.
            let should_minimize = WINDOW_STATE
                .get()
                .map(|st| !st.shutdown.load(Ordering::Acquire))
                .unwrap_or(false);
            if should_minimize {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_MINIMIZE);
                }
            } else {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(st) = WINDOW_STATE.get() {
                st.hwnd.store(0, Ordering::Release);
            }
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_PAINT => {
            unsafe { paint_window(hwnd) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe fn make_font(px_height: i32, weight: i32, face: PCWSTR) -> HFONT {
    unsafe {
        CreateFontW(
            -px_height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            FONT_CHARSET(0),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            FONT_QUALITY(5), // CLEARTYPE_QUALITY
            0,
            face,
        )
    }
}

unsafe fn fill_rect_color(hdc: windows::Win32::Graphics::Gdi::HDC, rect: RECT, color: u32) {
    let brush = unsafe { CreateSolidBrush(COLORREF(color)) };
    unsafe { FillRect(hdc, &rect, brush) };
    let _ = unsafe { DeleteObject(brush.into()) };
}

unsafe fn draw_bordered_box(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    rect: RECT,
    fill_color: u32,
    border_color: u32,
) {
    let brush = unsafe { CreateSolidBrush(COLORREF(fill_color)) };
    let pen = unsafe { CreatePen(PS_SOLID, 1, COLORREF(border_color)) };
    let old_brush = unsafe { SelectObject(hdc, brush.into()) };
    let old_pen = unsafe { SelectObject(hdc, pen.into()) };
    let _ = unsafe { Rectangle(hdc, rect.left, rect.top, rect.right, rect.bottom) };
    unsafe {
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(pen.into());
    }
}

unsafe fn draw_text(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    font: HFONT,
    color: u32,
    text: &str,
    mut rect: RECT,
    flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
) {
    let old = unsafe { SelectObject(hdc, font.into()) };
    unsafe { SetTextColor(hdc, COLORREF(color)) };
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        DrawTextW(hdc, &mut wide, &mut rect, flags | DT_NOPREFIX);
        SelectObject(hdc, old);
    }
}

unsafe fn draw_status_pip(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    cx: i32,
    cy: i32,
    half: i32,
    color: u32,
) {
    unsafe {
        fill_rect_color(
            hdc,
            RECT {
                left: cx - half,
                top: cy - half,
                right: cx + half,
                bottom: cy + half,
            },
            color,
        );
    }
}

unsafe fn paint_window(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let paint_dc = unsafe { BeginPaint(hwnd, &mut ps) };

    let mut client = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    let w = (client.right - client.left).max(1);
    let h = (client.bottom - client.top).max(1);
    let dpi = window_dpi(hwnd);
    let s = |px: i32| scale_px(px, dpi);

    // Double-buffered offscreen DC to prevent flicker during hover and live track updates.
    let mem_dc = unsafe { CreateCompatibleDC(Some(paint_dc)) };
    let mem_bmp = unsafe { CreateCompatibleBitmap(paint_dc, w, h) };
    let old_bmp = unsafe { SelectObject(mem_dc, mem_bmp.into()) };
    unsafe { SetBkMode(mem_dc, TRANSPARENT) };

    let snap = WINDOW_STATE
        .get()
        .and_then(|st| st.mixer.lock().ok().map(|m| m.status()))
        .unwrap_or(StatusSnapshot {
            connected: false,
            active_channels: 0,
            labels: Vec::new(),
        });
    let hovered = WINDOW_STATE
        .get()
        .map(|st| st.hovered_btn.load(Ordering::Acquire))
        .unwrap_or(HOVER_NONE);

    // Typography hierarchy (DPI-scaled Segoe UI + Consolas for technical values)
    let f_title = unsafe { make_font(s(20), 600, PCWSTR(w!("Segoe UI").as_ptr())) };
    let f_card_h = unsafe { make_font(s(14), 600, PCWSTR(w!("Segoe UI").as_ptr())) };
    let f_body = unsafe { make_font(s(13), 400, PCWSTR(w!("Segoe UI").as_ptr())) };
    let f_body_semi = unsafe { make_font(s(13), 600, PCWSTR(w!("Segoe UI").as_ptr())) };
    let f_small = unsafe { make_font(s(12), 400, PCWSTR(w!("Segoe UI").as_ptr())) };
    let f_label = unsafe { make_font(s(11), 600, PCWSTR(w!("Segoe UI").as_ptr())) };
    let f_mono = unsafe { make_font(s(12), 400, PCWSTR(w!("Consolas").as_ptr())) };
    let f_mono_bold = unsafe { make_font(s(12), 700, PCWSTR(w!("Consolas").as_ptr())) };

    // Background
    unsafe { fill_rect_color(mem_dc, client, COL_VAULT) };

    let pad_x = s(24);
    let content_r = client.right - pad_x;

    // 1. Header
    unsafe {
        draw_text(
            mem_dc,
            f_title,
            COL_BONE,
            "Lampas Music Audio",
            RECT {
                left: pad_x,
                top: s(18),
                right: content_r - s(160),
                bottom: s(44),
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
        draw_text(
            mem_dc,
            f_small,
            COL_ASH,
            "Dedicated audio process for OBS Studio & Windows Volume Mixer",
            RECT {
                left: pad_x,
                top: s(44),
                right: content_r - s(160),
                bottom: s(62),
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
    }

    // Status pill (top-right, square Maraha badge)
    let (pill_dot, pill_text, pill_fg) = if snap.connected && snap.active_channels > 0 {
        (COL_GILT, "Playing", COL_GILT_BRIGHT)
    } else if snap.connected {
        (COL_MIASMA, "Connected", COL_MIASMA)
    } else {
        (COL_ASH, "Waiting", COL_ASH)
    };
    let pill_w = s(108);
    let pill_rect = RECT {
        left: content_r - pill_w,
        top: s(24),
        right: content_r,
        bottom: s(52),
    };
    unsafe {
        draw_bordered_box(mem_dc, pill_rect, COL_VAULT_DEEP, COL_HAIRLINE_VAULT);
        draw_status_pip(
            mem_dc,
            pill_rect.left + s(15),
            (pill_rect.top + pill_rect.bottom) / 2,
            s(3),
            pill_dot,
        );
        draw_text(
            mem_dc,
            f_small,
            pill_fg,
            pill_text,
            RECT {
                left: pill_rect.left + s(27),
                top: pill_rect.top,
                right: pill_rect.right - s(8),
                bottom: pill_rect.bottom,
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
    }

    // 2. Active stream recessed bar
    let status_well = RECT {
        left: pad_x,
        top: s(74),
        right: content_r,
        bottom: s(110),
    };
    let (well_label, well_val, well_val_col) = if snap.connected && snap.active_channels > 0 {
        if snap.labels.is_empty() {
            (
                "NOW PLAYING",
                format!("{} active audio stream", snap.active_channels),
                COL_GILT_BRIGHT,
            )
        } else {
            ("NOW PLAYING", snap.labels.join(", "), COL_GILT_BRIGHT)
        }
    } else if snap.connected {
        (
            "STATUS",
            "Connected to Minecraft — idle until music or a jukebox plays".to_string(),
            COL_BONE,
        )
    } else {
        (
            "STATUS",
            "Waiting for Minecraft to connect...".to_string(),
            COL_ASH,
        )
    };
    unsafe {
        draw_bordered_box(mem_dc, status_well, COL_VAULT_DEEP, COL_HAIRLINE_VAULT);
        draw_text(
            mem_dc,
            f_label,
            COL_ASH,
            well_label,
            RECT {
                left: status_well.left + s(12),
                top: status_well.top,
                right: status_well.left + s(106),
                bottom: status_well.bottom,
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
        draw_text(
            mem_dc,
            if snap.connected && snap.active_channels > 0 {
                f_mono
            } else {
                f_small
            },
            well_val_col,
            &well_val,
            RECT {
                left: status_well.left + s(108),
                top: status_well.top,
                right: status_well.right - s(12),
                bottom: status_well.bottom,
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
    }

    // 3. Card 1 — Stream live, exclude from Twitch VOD
    let card1 = RECT {
        left: pad_x,
        top: s(124),
        right: content_r,
        bottom: s(350),
    };
    unsafe {
        draw_bordered_box(mem_dc, card1, COL_DUSK_RAISED, COL_HAIRLINE_CARD);
        draw_text(
            mem_dc,
            f_card_h,
            COL_BONE,
            "Stream music live, exclude from Twitch VOD (OBS Studio)",
            RECT {
                left: card1.left + s(16),
                top: card1.top + s(12),
                right: card1.right - s(16),
                bottom: card1.top + s(34),
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
    }

    let step_x = card1.left + s(16);
    let text_x = card1.left + s(38);
    let text_r = card1.right - s(16);

    unsafe {
        // Step 1
        draw_text(
            mem_dc,
            f_body_semi,
            COL_GILT,
            "1.",
            RECT {
                left: step_x,
                top: card1.top + s(40),
                right: text_x,
                bottom: card1.top + s(58),
            },
            DT_LEFT | DT_SINGLELINE,
        );
        draw_text(
            mem_dc,
            f_body,
            COL_BONE,
            "In OBS Settings -> Output -> Streaming, enable Twitch VOD Track (Track 2).",
            RECT {
                left: text_x,
                top: card1.top + s(40),
                right: text_r,
                bottom: card1.top + s(58),
            },
            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
        );

        // Step 2 + monospace window target well
        draw_text(
            mem_dc,
            f_body_semi,
            COL_GILT,
            "2.",
            RECT {
                left: step_x,
                top: card1.top + s(64),
                right: text_x,
                bottom: card1.top + s(82),
            },
            DT_LEFT | DT_SINGLELINE,
        );
        draw_text(
            mem_dc,
            f_body,
            COL_BONE,
            "Add Application Audio Capture (BETA) and select window:",
            RECT {
                left: text_x,
                top: card1.top + s(64),
                right: text_r,
                bottom: card1.top + s(82),
            },
            DT_LEFT | DT_SINGLELINE,
        );
        let target_well = RECT {
            left: text_x,
            top: card1.top + s(86),
            right: text_r,
            bottom: card1.top + s(110),
        };
        draw_bordered_box(mem_dc, target_well, COL_VAULT_DEEP, COL_HAIRLINE_VAULT);
        draw_text(
            mem_dc,
            f_mono,
            COL_GILT_BRIGHT,
            "[lampas-music-audio.exe]: Lampas Music Audio",
            RECT {
                left: target_well.left + s(10),
                top: target_well.top,
                right: target_well.right - s(10),
                bottom: target_well.bottom,
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );

        // Step 3 + visual track matrix
        draw_text(
            mem_dc,
            f_body_semi,
            COL_GILT,
            "3.",
            RECT {
                left: step_x,
                top: card1.top + s(118),
                right: text_x,
                bottom: card1.top + s(136),
            },
            DT_LEFT | DT_SINGLELINE,
        );
        draw_text(
            mem_dc,
            f_body,
            COL_BONE,
            "Open Advanced Audio Properties and match these Tracks:",
            RECT {
                left: text_x,
                top: card1.top + s(118),
                right: text_r,
                bottom: card1.top + s(136),
            },
            DT_LEFT | DT_SINGLELINE,
        );

        let matrix = RECT {
            left: text_x,
            top: card1.top + s(140),
            right: text_r,
            bottom: card1.top + s(192),
        };
        draw_bordered_box(mem_dc, matrix, COL_VAULT_DEEP, COL_HAIRLINE_VAULT);
        let mid_y = (matrix.top + matrix.bottom) / 2;
        fill_rect_color(
            mem_dc,
            RECT {
                left: matrix.left + 1,
                top: mid_y,
                right: matrix.right - 1,
                bottom: mid_y + 1,
            },
            COL_HAIRLINE_VAULT,
        );

        let col_t1 = matrix.right - s(274);
        let col_t2 = matrix.right - s(134);

        // Row 1: Minecraft / Game Capture
        draw_text(
            mem_dc,
            f_small,
            COL_BONE,
            "Minecraft / Game Capture (SFX + Voice)",
            RECT {
                left: matrix.left + s(10),
                top: matrix.top,
                right: col_t1 - s(8),
                bottom: mid_y,
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
        draw_text(
            mem_dc,
            f_mono_bold,
            COL_MIASMA,
            "[x] Track 1 (Live)",
            RECT {
                left: col_t1,
                top: matrix.top,
                right: col_t2 - s(4),
                bottom: mid_y,
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
        draw_text(
            mem_dc,
            f_mono_bold,
            COL_MIASMA,
            "[x] Track 2 (VOD)",
            RECT {
                left: col_t2,
                top: matrix.top,
                right: matrix.right - s(8),
                bottom: mid_y,
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );

        // Row 2: Lampas Music Audio
        draw_text(
            mem_dc,
            f_small,
            COL_BONE,
            "Lampas Music Audio (Music + Discs)",
            RECT {
                left: matrix.left + s(10),
                top: mid_y + 1,
                right: col_t1 - s(8),
                bottom: matrix.bottom,
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
        draw_text(
            mem_dc,
            f_mono_bold,
            COL_MIASMA,
            "[x] Track 1 (Live)",
            RECT {
                left: col_t1,
                top: mid_y + 1,
                right: col_t2 - s(4),
                bottom: matrix.bottom,
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
        draw_text(
            mem_dc,
            f_mono_bold,
            COL_GILT,
            "[ ] Track 2 (VOD)",
            RECT {
                left: col_t2,
                top: mid_y + 1,
                right: matrix.right - s(8),
                bottom: matrix.bottom,
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );

        // Step 4
        draw_text(
            mem_dc,
            f_body_semi,
            COL_GILT,
            "4.",
            RECT {
                left: step_x,
                top: card1.top + s(200),
                right: text_x,
                bottom: card1.top + s(218),
            },
            DT_LEFT | DT_SINGLELINE,
        );
        draw_text(
            mem_dc,
            f_body,
            COL_ASH,
            "Mute or disable global Desktop Audio in OBS so music does not leak into Track 2.",
            RECT {
                left: text_x,
                top: card1.top + s(200),
                right: text_r,
                bottom: card1.top + s(218),
            },
            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
    }

    // 4. Card 2 — Hear music yourself, mute for audience (live + VOD)
    let card2 = RECT {
        left: pad_x,
        top: s(362),
        right: content_r,
        bottom: s(442),
    };
    unsafe {
        draw_bordered_box(mem_dc, card2, COL_DUSK_RAISED, COL_HAIRLINE_CARD);
        draw_text(
            mem_dc,
            f_card_h,
            COL_BONE,
            "Hear music yourself, silent for your audience (live + VOD)",
            RECT {
                left: card2.left + s(16),
                top: card2.top + s(11),
                right: card2.right - s(16),
                bottom: card2.top + s(31),
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
        draw_text(
            mem_dc,
            f_small,
            COL_ASH,
            "Skip adding Lampas Music Audio in OBS (or mute it in the Audio Mixer) and keep global Desktop Audio muted. Your headphones get full music while viewers hear only Minecraft SFX and voice chat.",
            RECT {
                left: card2.left + s(16),
                top: card2.top + s(34),
                right: card2.right - s(16),
                bottom: card2.bottom - s(10),
            },
            DT_LEFT | DT_WORDBREAK,
        );
    }

    // 5. Footer & interactive buttons
    let (mixer_rect, min_rect) = button_rects(client, dpi);
    unsafe {
        draw_text(
            mem_dc,
            f_small,
            COL_ASH,
            "Closes automatically when Minecraft exits.",
            RECT {
                left: pad_x,
                top: min_rect.top,
                right: mixer_rect.left - s(12),
                bottom: min_rect.bottom,
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );

        // Secondary button: Volume Mixer
        let mixer_bg = if hovered == HOVER_MIXER_BTN {
            COL_DUSK_HOVER
        } else {
            COL_DUSK_RAISED
        };
        let mixer_border = if hovered == HOVER_MIXER_BTN {
            COL_MIASMA_DEEP
        } else {
            COL_HAIRLINE_CARD
        };
        draw_bordered_box(mem_dc, mixer_rect, mixer_bg, mixer_border);
        draw_text(
            mem_dc,
            f_body_semi,
            COL_BONE,
            "Volume Mixer",
            mixer_rect,
            DT_SINGLELINE | DT_VCENTER | windows::Win32::Graphics::Gdi::DT_CENTER,
        );

        // Primary CTA (One Lamp Rule): Minimize
        let min_bg = if hovered == HOVER_MINIMIZE_BTN {
            COL_GILT_BRIGHT
        } else {
            COL_GILT
        };
        fill_rect_color(mem_dc, min_rect, min_bg);
        draw_text(
            mem_dc,
            f_body_semi,
            COL_VAULT_DEEP,
            "Minimize",
            min_rect,
            DT_SINGLELINE | DT_VCENTER | windows::Win32::Graphics::Gdi::DT_CENTER,
        );

        let _ = BitBlt(paint_dc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);

        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(mem_bmp.into());
        let _ = DeleteDC(mem_dc);

        for f in [
            f_title,
            f_card_h,
            f_body,
            f_body_semi,
            f_small,
            f_label,
            f_mono,
            f_mono_bold,
        ] {
            let _ = DeleteObject(f.into());
        }
        let _ = EndPaint(hwnd, &ps);
    }
}
