use std::path::Path;

#[cfg(windows)]
use anyhow::Context;
use anyhow::{Result, anyhow};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ProcessMemorySample {
    pub working_set_bytes: u64,
    pub private_bytes: u64,
    pub working_set_mb: f64,
    pub private_mb: f64,
}

#[cfg(windows)]
pub fn sample_process_memory() -> Result<ProcessMemorySample> {
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;

    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
    };
    ok.context("GetProcessMemoryInfo failed")?;

    let working_set_bytes = counters.WorkingSetSize as u64;
    let private_bytes = counters.PrivateUsage as u64;
    Ok(ProcessMemorySample {
        working_set_bytes,
        private_bytes,
        working_set_mb: (working_set_bytes as f64) / (1024.0 * 1024.0),
        private_mb: (private_bytes as f64) / (1024.0 * 1024.0),
    })
}

#[cfg(not(windows))]
pub fn sample_process_memory() -> Result<ProcessMemorySample> {
    Err(anyhow!(
        "sample_process_memory is only implemented on Windows"
    ))
}

#[cfg(windows)]
pub fn capture_process_window_png(out_path: &Path) -> Result<(u32, u32)> {
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
        SRCCOPY, SelectObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
    };
    use windows::core::BOOL;

    const PW_RENDERFULLCONTENT: u32 = 2;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn PrintWindow(hwnd: HWND, hdcblt: HDC, nflags: u32) -> BOOL;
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
    let hwnd = found.ok_or_else(|| anyhow!("No visible window found for current process"))?;

    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.context("GetWindowRect failed")?;
    let width = rect.right.saturating_sub(rect.left).max(1) as u32;
    let height = rect.bottom.saturating_sub(rect.top).max(1) as u32;
    let (w_i32, h_i32) = (
        i32::try_from(width).context("window width too large")?,
        i32::try_from(height).context("window height too large")?,
    );
    let buf_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| anyhow!("capture buffer size overflow"))?;

    struct ScreenDc(HDC);
    impl Drop for ScreenDc {
        fn drop(&mut self) {
            unsafe { ReleaseDC(None, self.0) };
        }
    }
    struct MemDc(HDC);
    impl Drop for MemDc {
        fn drop(&mut self) {
            let _ = unsafe { DeleteDC(self.0) };
        }
    }
    struct Bitmap(HBITMAP);
    impl Drop for Bitmap {
        fn drop(&mut self) {
            let _ = unsafe { DeleteObject(self.0.into()) };
        }
    }
    struct Selected(HDC, HGDIOBJ);
    impl Drop for Selected {
        fn drop(&mut self) {
            unsafe { SelectObject(self.0, self.1) };
        }
    }

    let hdc_screen = unsafe { GetDC(None) };
    if hdc_screen.is_invalid() {
        return Err(anyhow!("GetDC failed"));
    }
    let _screen_guard = ScreenDc(hdc_screen);
    let hdc_mem = unsafe { CreateCompatibleDC(Some(hdc_screen)) };
    if hdc_mem.is_invalid() {
        return Err(anyhow!("CreateCompatibleDC failed"));
    }
    let _mem_guard = MemDc(hdc_mem);
    let hbm = unsafe { CreateCompatibleBitmap(hdc_screen, w_i32, h_i32) };
    if hbm.is_invalid() {
        return Err(anyhow!("CreateCompatibleBitmap failed"));
    }
    let _bmp_guard = Bitmap(hbm);
    let old_obj = unsafe { SelectObject(hdc_mem, hbm.into()) };
    if old_obj.is_invalid() {
        return Err(anyhow!("SelectObject failed"));
    }
    // Declared last so it drops first: the bitmap is deselected before deletion.
    let _sel_guard = Selected(hdc_mem, old_obj);

    // Try PrintWindow with PW_RENDERFULLCONTENT (captures D3D11/DirectComposition), fallback to BitBlt.
    let printed = unsafe { PrintWindow(hwnd, hdc_mem, PW_RENDERFULLCONTENT) };
    if !printed.as_bool() {
        let hdc_win = unsafe { GetDC(Some(hwnd)) };
        if !hdc_win.is_invalid() {
            let _ = unsafe { BitBlt(hdc_mem, 0, 0, w_i32, h_i32, Some(hdc_win), 0, 0, SRCCOPY) };
            unsafe { ReleaseDC(Some(hwnd), hdc_win) };
        }
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w_i32,
            biHeight: -h_i32, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bgra = vec![0u8; buf_len];
    let scanlines = unsafe {
        GetDIBits(
            hdc_mem,
            hbm,
            0,
            height,
            Some(bgra.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };

    if scanlines == 0 {
        return Err(anyhow!("GetDIBits returned 0 scanlines"));
    }
    // Convert BGRA -> RGBA
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }

    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let png_bytes = encode_rgba_png(width, height, &bgra);
    std::fs::write(out_path, png_bytes)?;
    Ok((width, height))
}

#[cfg(not(windows))]
pub fn capture_process_window_png(_out_path: &Path) -> Result<(u32, u32)> {
    Err(anyhow!(
        "capture_process_window_png is only implemented on Windows"
    ))
}

#[cfg(windows)]
fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let stride = (width as usize) * 4;
    let mut raw = Vec::with_capacity((stride + 1) * (height as usize));
    for y in 0..(height as usize) {
        raw.push(0); // filter type 0 (None)
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }

    // Wrap raw scanlines in zlib stored DEFLATE blocks (no compression, zero external deps).
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.push(0x78); // CMF
    zlib.push(0x01); // FLG (fastest / no dict)
    let mut offset = 0usize;
    while offset < raw.len() {
        let chunk_len = (raw.len() - offset).min(65535);
        let is_final = offset + chunk_len == raw.len();
        zlib.push(if is_final { 0x01 } else { 0x00 });
        let len = chunk_len as u16;
        let nlen = !len;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&nlen.to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + chunk_len]);
        offset += chunk_len;
    }
    let adler = adler32(&raw);
    zlib.extend_from_slice(&adler.to_be_bytes());

    let mut out = Vec::with_capacity(zlib.len() + 64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // color type RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    write_chunk(&mut out, b"IHDR", &ihdr);
    write_chunk(&mut out, b"IDAT", &zlib);
    write_chunk(&mut out, b"IEND", &[]);
    out
}

#[cfg(windows)]
fn write_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(tag);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

#[cfg(windows)]
fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + byte as u32) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

#[cfg(windows)]
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}
