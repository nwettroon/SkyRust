use anyhow::{anyhow, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::{Rgb, RgbImage};
use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, SRCCOPY,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowTextW, GetWindowThreadProcessId,
    SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN,
};

#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub jpeg_bytes: Vec<u8>,
    pub base64: String,
    #[allow(dead_code)]
    pub screen_w: u32,
    #[allow(dead_code)]
    pub screen_h: u32,
    pub cursor_x_norm: i32,
    pub cursor_y_norm: i32,
    pub capture_ms: u128,
    pub target_w: u32,
    pub target_h: u32,
    pub signature: Vec<u8>,
    /// When the pixels were read (not when encoding finished).
    pub captured_at: Instant,
    /// The part of the screen it shows, `None` for all of the active monitor.
    pub view: Option<[i32; 4]>,
    /// The monitor rectangle `[left, top, right, bottom]` in virtual desktop pixels.
    pub monitor: [i32; 4],
}

pub fn init_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn monitor_of_window(hwnd: HWND) -> Option<[i32; 4]> {
    if hwnd.is_invalid() {
        return None;
    }
    unsafe {
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut info).as_bool() {
            return None;
        }
        let r = info.rcMonitor;
        (r.right > r.left && r.bottom > r.top).then_some([r.left, r.top, r.right, r.bottom])
    }
}

pub fn monitor_of_point(px: i32, py: i32) -> Option<[i32; 4]> {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: px, y: py }, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut info).as_bool() {
            return None;
        }
        let r = info.rcMonitor;
        (r.right > r.left && r.bottom > r.top).then_some([r.left, r.top, r.right, r.bottom])
    }
}

fn monitor_containing_rect(rect: [i32; 4]) -> [i32; 4] {
    let cx = rect[0] + (rect[2] - rect[0]) / 2;
    let cy = rect[1] + (rect[3] - rect[1]) / 2;
    monitor_of_point(cx, cy).unwrap_or_else(active_monitor_rect)
}

/// Active monitor bounds `[left, top, right, bottom]` in virtual screen pixels.
/// Prefers the locked `only` window, then the foreground window (excluding SkyRust itself),
/// then the monitor under the mouse cursor, then the primary monitor.
pub fn active_monitor_rect() -> [i32; 4] {
    if let Some(h) = crate::only::window() {
        if let Some(r) = monitor_of_window(HWND(h as *mut _)) {
            return r;
        }
    }
    unsafe {
        let front = GetForegroundWindow();
        if !front.is_invalid() {
            let mut pid = 0u32;
            GetWindowThreadProcessId(front, Some(&mut pid));
            if pid != 0 && pid != std::process::id() {
                if let Some(r) = monitor_of_window(front) {
                    return r;
                }
            }
        }
        let (cx, cy) = cursor_pos();
        if let Some(r) = monitor_of_point(cx, cy) {
            return r;
        }
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            let r = info.rcMonitor;
            if r.right > r.left && r.bottom > r.top {
                return [r.left, r.top, r.right, r.bottom];
            }
        }
        let w = GetSystemMetrics(SM_CXSCREEN).max(1);
        let h = GetSystemMetrics(SM_CYSCREEN).max(1);
        [0, 0, w, h]
    }
}

/// Entire virtual desktop bounds `[left, top, right, bottom]` spanning all connected monitors.
pub fn virtual_screen_rect() -> [i32; 4] {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw > 0 && vh > 0 {
            [vx, vy, vx + vw, vy + vh]
        } else {
            active_monitor_rect()
        }
    }
}

pub fn px_to_norm_in(px: i32, py: i32, mon: [i32; 4]) -> (i32, i32) {
    let mw = (mon[2] - mon[0]).max(1) as f64;
    let mh = (mon[3] - mon[1]).max(1) as f64;
    let xn = (((px - mon[0]) as f64 * 1000.0) / mw).round() as i32;
    let yn = (((py - mon[1]) as f64 * 1000.0) / mh).round() as i32;
    (xn.clamp(0, 1000), yn.clamp(0, 1000))
}

pub fn norm_to_px_in(xn: i32, yn: i32, mon: [i32; 4]) -> (i32, i32) {
    let mw = (mon[2] - mon[0]).max(1) as i64;
    let mh = (mon[3] - mon[1]).max(1) as i64;
    let px = mon[0] + ((xn.clamp(0, 1000) as i64 * mw) / 1000) as i32;
    let py = mon[1] + ((yn.clamp(0, 1000) as i64 * mh) / 1000) as i32;
    (px.clamp(mon[0], mon[2] - 1), py.clamp(mon[1], mon[3] - 1))
}

pub fn px_to_norm(px: i32, py: i32) -> (i32, i32) {
    px_to_norm_in(px, py, active_monitor_rect())
}

pub fn norm_to_px(xn: i32, yn: i32) -> (i32, i32) {
    norm_to_px_in(xn, yn, active_monitor_rect())
}

pub fn screen_size() -> (i32, i32) {
    let r = active_monitor_rect();
    ((r[2] - r[0]).max(1), (r[3] - r[1]).max(1))
}

pub fn cursor_pos() -> (i32, i32) {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            (pt.x, pt.y)
        } else {
            (0, 0)
        }
    }
}

struct ScreenDcGuard(HDC);
impl Drop for ScreenDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = ReleaseDC(None, self.0);
            }
        }
    }
}

struct MemDcGuard(HDC);
impl Drop for MemDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct BitmapGuard(HBITMAP);
impl Drop for BitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0 .0));
            }
        }
    }
}

struct SelectGuard {
    dc: HDC,
    old: HGDIOBJ,
}
impl Drop for SelectGuard {
    fn drop(&mut self) {
        if !self.dc.is_invalid() && !self.old.is_invalid() {
            unsafe {
                let _ = SelectObject(self.dc, self.old);
            }
        }
    }
}

pub fn capture_jpeg(
    target_w: u32,
    target_h: u32,
    quality: u8,
    draw_cursor: bool,
) -> Result<CapturedFrame> {
    capture_jpeg_with_grid(target_w, target_h, quality, draw_cursor, false)
}

pub fn capture_jpeg_with_grid(
    target_w: u32,
    target_h: u32,
    quality: u8,
    draw_cursor: bool,
    draw_grid: bool,
) -> Result<CapturedFrame> {
    capture_view(target_w, target_h, quality, draw_cursor, draw_grid, crate::games::view())
}

struct SpanTable {
    starts: Vec<usize>,
    offsets: Vec<usize>,
    weights: Vec<u32>,
}

impl SpanTable {
    fn build(from: usize, to: usize) -> Self {
        let mut starts = Vec::with_capacity(to);
        let mut offsets = Vec::with_capacity(to + 1);
        let mut weights = Vec::with_capacity(to * 3);
        offsets.push(0);
        for d in 0..to {
            let (a, b) = (d * from, (d + 1) * from);
            let first = a / to;
            let last = (b - 1) / to;
            starts.push(first);
            for p in first..=last {
                weights.push((b.min((p + 1) * to) - a.max(p * to)) as u32);
            }
            offsets.push(weights.len());
        }
        Self { starts, offsets, weights }
    }

    #[inline]
    fn row(&self, d: usize) -> (usize, &[u32]) {
        (self.starts[d], &self.weights[self.offsets[d]..self.offsets[d + 1]])
    }
}

/// 2560 to 1600: every pixel counts by how much of it falls in. Leaving pixels out made thin lines vanish,
/// even the "minimize" sign of a window. Implemented as a cache-friendly separable 2-pass filter with
/// bit-exact integer parity vs the 2D box area average.
fn shrink(bgra: &[u8], (sw_u, sh_u): (usize, usize), (tw, th): (usize, usize), rgb_out: &mut [u8]) {
    let xs = SpanTable::build(sw_u, tw);
    let ys = SpanTable::build(sh_u, th);
    let all = (sw_u * sh_u) as u64;
    let half = all / 2;
    let mut row_acc = vec![[0u32; 3]; sw_u];
    let stride = sw_u * 4;
    for dy in 0..th {
        row_acc.fill([0, 0, 0]);
        let (y0, wys) = ys.row(dy);
        for (j, &wy) in wys.iter().enumerate() {
            let at = (y0 + j) * stride;
            for (px, acc) in bgra[at..at + stride].chunks_exact(4).zip(row_acc.iter_mut()) {
                acc[0] += px[2] as u32 * wy;
                acc[1] += px[1] as u32 * wy;
                acc[2] += px[0] as u32 * wy;
            }
        }
        let dst_row = dy * tw * 3;
        for dx in 0..tw {
            let (x0, wxs) = xs.row(dx);
            let mut sum = [0u64; 3];
            for (i, &wx) in wxs.iter().enumerate() {
                let w = wx as u64;
                let acc = row_acc[x0 + i];
                sum[0] += acc[0] as u64 * w;
                sum[1] += acc[1] as u64 * w;
                sum[2] += acc[2] as u64 * w;
            }
            let di = dst_row + dx * 3;
            rgb_out[di] = ((sum[0] + half) / all) as u8;
            rgb_out[di + 1] = ((sum[1] + half) / all) as u8;
            rgb_out[di + 2] = ((sum[2] + half) / all) as u8;
        }
    }
}

struct FrameReleaseGuard<'a>(&'a IDXGIOutputDuplication);
impl Drop for FrameReleaseGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.ReleaseFrame();
        }
    }
}

struct MapGuard<'a> {
    ctx: &'a ID3D11DeviceContext,
    tex: &'a ID3D11Texture2D,
}
impl Drop for MapGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            self.ctx.Unmap(self.tex, 0);
        }
    }
}

struct DxgiCapturer {
    monitor: [i32; 4],
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    dupl: IDXGIOutputDuplication,
    staging: Option<(u32, u32, ID3D11Texture2D)>,
    last_bgra: Vec<u8>,
}

// SAFETY: DxgiCapturer is only ever accessed while holding the DXGI_CAP Mutex,
// and D3D11 immediate context calls are serialized by that Mutex.
unsafe impl Send for DxgiCapturer {}

static DXGI_CAP: Mutex<Option<DxgiCapturer>> = Mutex::new(None);

impl DxgiCapturer {
    fn init_for(target: [i32; 4]) -> Option<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            let mut ai = 0u32;
            while let Ok(adapter) = factory.EnumAdapters1(ai) {
                ai += 1;
                let mut oi = 0u32;
                while let Ok(output) = adapter.EnumOutputs(oi) {
                    oi += 1;
                    let Ok(desc) = output.GetDesc() else { continue };
                    let r: RECT = desc.DesktopCoordinates;
                    let coords = [r.left, r.top, r.right, r.bottom];
                    if coords != target || desc.Rotation != DXGI_MODE_ROTATION_IDENTITY {
                        continue;
                    }
                    let mut device: Option<ID3D11Device> = None;
                    let mut context: Option<ID3D11DeviceContext> = None;
                    let ok = D3D11CreateDevice(
                        &adapter,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        None,
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    );
                    if ok.is_err() {
                        return None;
                    }
                    let (device, context) = (device?, context?);
                    let output1: IDXGIOutput1 = output.cast().ok()?;
                    let dupl = output1.DuplicateOutput(&device).ok()?;
                    return Some(Self {
                        monitor: target,
                        device,
                        context,
                        dupl,
                        staging: None,
                        last_bgra: Vec::new(),
                    });
                }
            }
            None
        }
    }

    fn ensure_staging(&mut self, w: u32, h: u32) -> Option<ID3D11Texture2D> {
        if let Some((sw, sh, ref tex)) = self.staging {
            if sw == w && sh == h {
                return Some(tex.clone());
            }
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut tex: Option<ID3D11Texture2D> = None;
        unsafe {
            self.device.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
        }
        let tex = tex?;
        self.staging = Some((w, h, tex.clone()));
        Some(tex)
    }

    /// Returns `Ok(true)` if `last_bgra` holds a fresh/valid desktop image, `Ok(false)` if we
    /// timed out on the very first static frame (keep capturer alive and let GDI seed it),
    /// or `Err(())` on access lost / unsupported format (caller resets capturer).
    fn update_frame(&mut self) -> std::result::Result<bool, ()> {
        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        let timeout_ms = if self.last_bgra.is_empty() { 35 } else { 0 };
        let res = unsafe {
            self.dupl
                .AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource)
        };
        match res {
            Ok(()) => {
                let dupl_guard_ref = self.dupl.clone();
                let _release = FrameReleaseGuard(&dupl_guard_ref);
                // Nothing was drawn since: right after the start the picture that comes with it is black
                if frame_info.LastPresentTime == 0 {
                    return Ok(!self.last_bgra.is_empty());
                }
                let Some(res) = resource else {
                    return if self.last_bgra.is_empty() { Ok(false) } else { Ok(true) };
                };
                let gpu_tex: ID3D11Texture2D = res.cast().map_err(|_| ())?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                unsafe { gpu_tex.GetDesc(&mut desc) };
                let mw = (self.monitor[2] - self.monitor[0]).max(1) as u32;
                let mh = (self.monitor[3] - self.monitor[1]).max(1) as u32;
                if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM || desc.Width != mw || desc.Height != mh {
                    return Err(());
                }
                let staging = self.ensure_staging(mw, mh).ok_or(())?;
                unsafe { self.context.CopyResource(&staging, &gpu_tex) };
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                unsafe {
                    self.context
                        .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                        .map_err(|_| ())?;
                }
                if mapped.pData.is_null() {
                    unsafe { self.context.Unmap(&staging, 0) };
                    return Err(());
                }
                let _unmap = MapGuard { ctx: &self.context, tex: &staging };
                let row_bytes = (mw as usize) * 4;
                let pitch = mapped.RowPitch as usize;
                let total = row_bytes * (mh as usize);
                if self.last_bgra.len() != total {
                    self.last_bgra.resize(total, 0);
                }
                let src = mapped.pData as *const u8;
                unsafe {
                    if pitch == row_bytes {
                        std::ptr::copy_nonoverlapping(src, self.last_bgra.as_mut_ptr(), total);
                    } else {
                        for y in 0..mh as usize {
                            std::ptr::copy_nonoverlapping(
                                src.add(y * pitch),
                                self.last_bgra.as_mut_ptr().add(y * row_bytes),
                                row_bytes,
                            );
                        }
                    }
                }
                Ok(true)
            }
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                Ok(!self.last_bgra.is_empty())
            }
            Err(_) => Err(()),
        }
    }

    fn extract(&self, left: i32, top: i32, sw: i32, sh: i32) -> Vec<u8> {
        let [ml, mt, mr, mb] = self.monitor;
        let mw = (mr - ml) as usize;
        let mh = (mb - mt) as usize;
        let (sw_u, sh_u) = (sw as usize, sh as usize);
        if left == ml && top == mt && sw_u == mw && sh_u == mh {
            return self.last_bgra.clone();
        }
        let ox = (left - ml).max(0) as usize;
        let oy = (top - mt).max(0) as usize;
        let mut out = vec![0u8; sw_u * sh_u * 4];
        let row_bytes = sw_u * 4;
        let src_stride = mw * 4;
        for y in 0..sh_u {
            let s0 = (oy + y) * src_stride + ox * 4;
            let d0 = y * row_bytes;
            out[d0..d0 + row_bytes].copy_from_slice(&self.last_bgra[s0..s0 + row_bytes]);
        }
        out
    }
}

fn try_capture_dxgi(left: i32, top: i32, sw: i32, sh: i32, mon: [i32; 4]) -> Option<Vec<u8>> {
    if std::env::var_os("SKYRUST_DISABLE_DXGI").is_some() {
        return None;
    }
    let [ml, mt, mr, mb] = mon;
    if left < ml || top < mt || left + sw > mr || top + sh > mb {
        return None;
    }
    let mut guard = DXGI_CAP.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_some_and(|c| c.monitor != mon) {
        *guard = None;
    }
    if guard.is_none() {
        *guard = DxgiCapturer::init_for(mon);
    }
    let cap = guard.as_mut()?;
    match cap.update_frame() {
        Ok(true) => Some(cap.extract(left, top, sw, sh)),
        Ok(false) => None,
        Err(()) => {
            *guard = None;
            None
        }
    }
}

fn seed_dxgi_cache(mon: [i32; 4], bgra: &[u8]) {
    if let Ok(mut guard) = DXGI_CAP.try_lock() {
        if let Some(cap) = guard.as_mut() {
            if cap.monitor == mon && cap.last_bgra.is_empty() {
                let expected = ((mon[2] - mon[0]).max(0) as usize)
                    * ((mon[3] - mon[1]).max(0) as usize)
                    * 4;
                if bgra.len() == expected {
                    cap.last_bgra = bgra.to_vec();
                }
            }
        }
    }
}

fn capture_gdi_bgra(left: i32, top: i32, sw: i32, sh: i32) -> Result<Vec<u8>> {
    unsafe {
        let hdc_screen = ScreenDcGuard(GetDC(None));
        if hdc_screen.0.is_invalid() {
            return Err(anyhow!("GetDC(None) failed"));
        }
        let hdc_mem = MemDcGuard(CreateCompatibleDC(hdc_screen.0));
        if hdc_mem.0.is_invalid() {
            return Err(anyhow!("CreateCompatibleDC failed"));
        }
        let hbm = BitmapGuard(CreateCompatibleBitmap(hdc_screen.0, sw, sh));
        if hbm.0.is_invalid() {
            return Err(anyhow!("CreateCompatibleBitmap failed"));
        }
        let old = SelectObject(hdc_mem.0, HGDIOBJ(hbm.0 .0));
        let _select_guard = SelectGuard {
            dc: hdc_mem.0,
            old,
        };

        BitBlt(hdc_mem.0, 0, 0, sw, sh, hdc_screen.0, left, top, SRCCOPY)
            .map_err(|e| anyhow!("BitBlt failed: {e}"))?;

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: sw,
                biHeight: -sh, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut buf = vec![0u8; (sw as usize) * (sh as usize) * 4];
        let lines = GetDIBits(
            hdc_mem.0,
            hbm.0,
            0,
            sh as u32,
            Some(buf.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        if lines == 0 {
            return Err(anyhow!("GetDIBits returned 0 lines"));
        }
        Ok(buf)
    }
}

fn capture_view(
    target_w: u32,
    target_h: u32,
    quality: u8,
    draw_cursor: bool,
    draw_grid: bool,
    view: Option<[i32; 4]>,
) -> Result<CapturedFrame> {
    let start = Instant::now();
    let mon = match view {
        Some(v) => monitor_containing_rect(v),
        None => active_monitor_rect(),
    };
    let (left, top, sw, sh) = match view {
        None => (mon[0], mon[1], (mon[2] - mon[0]).max(2), (mon[3] - mon[1]).max(2)),
        Some(v) => {
            let virt = virtual_screen_rect();
            let l = v[0].clamp(virt[0], virt[2] - 2);
            let t = v[1].clamp(virt[1], virt[3] - 2);
            (l, t, (v[2].min(virt[2]) - l).max(2), (v[3].min(virt[3]) - t).max(2))
        }
    };
    let (cx, cy) = cursor_pos();
    let (cx, cy) = (cx - left, cy - top);

    let mut bgra = match try_capture_dxgi(left, top, sw, sh, mon) {
        Some(b) => b,
        None => {
            let b = capture_gdi_bgra(left, top, sw, sh)?;
            if view.is_none() {
                seed_dxgi_cache(mon, &b);
            }
            b
        }
    };

    crate::only::cover(&mut bgra, (left, top), (sw, sh));

    // Direct stride-sampled BGRA -> RGB downsampling straight into target dimensions
    // (eliminates the full 2560x1440 RGB intermediate buffer and expensive resize pass).
    let sw_u = sw as usize;
    let sh_u = sh as usize;
    let tw = target_w.max(1) as usize;
    let th = target_h.max(1) as usize;
    let mut rgb_out = vec![0u8; tw * th * 3];

    if (sw_u, sh_u) == (tw * 2, th * 2) {
        // Exactly half: four pixels become one
        for dy in 0..th {
            let sy0 = (dy * sh_u) / th;
            let sy1 = (sy0 + 1).min(sh_u - 1);
            let row0 = sy0 * sw_u * 4;
            let row1 = sy1 * sw_u * 4;
            let dst_row = dy * tw * 3;
            for dx in 0..tw {
                let sx0 = (dx * sw_u) / tw;
                let sx1 = (sx0 + 1).min(sw_u - 1);
                let i00 = row0 + sx0 * 4;
                let i01 = row0 + sx1 * 4;
                let i10 = row1 + sx0 * 4;
                let i11 = row1 + sx1 * 4;
                let dst = dst_row + dx * 3;
                rgb_out[dst] = ((bgra[i00 + 2] as u16
                    + bgra[i01 + 2] as u16
                    + bgra[i10 + 2] as u16
                    + bgra[i11 + 2] as u16)
                    >> 2) as u8;
                rgb_out[dst + 1] = ((bgra[i00 + 1] as u16
                    + bgra[i01 + 1] as u16
                    + bgra[i10 + 1] as u16
                    + bgra[i11 + 1] as u16)
                    >> 2) as u8;
                rgb_out[dst + 2] = ((bgra[i00] as u16
                    + bgra[i01] as u16
                    + bgra[i10] as u16
                    + bgra[i11] as u16)
                    >> 2) as u8;
            }
        }
    } else if sw_u >= tw && sh_u >= th && (sw_u, sh_u) != (tw, th) {
        shrink(&bgra, (sw_u, sh_u), (tw, th), &mut rgb_out);
    } else {
        // The same size, or a small part of the screen made larger
        for dy in 0..th {
            let sy = (dy * sh_u) / th;
            let src_row = sy * sw_u * 4;
            let dst_row = dy * tw * 3;
            for dx in 0..tw {
                let sx = (dx * sw_u) / tw;
                let si = src_row + sx * 4;
                let di = dst_row + dx * 3;
                rgb_out[di] = bgra[si + 2];
                rgb_out[di + 1] = bgra[si + 1];
                rgb_out[di + 2] = bgra[si];
            }
        }
    }

    let mut out_img = RgbImage::from_raw(target_w.max(1), target_h.max(1), rgb_out)
        .ok_or_else(|| anyhow!("Failed to construct resized RgbImage"))?;

    let cursor_x_norm = ((cx.clamp(0, sw) as i64 * 1000) / sw as i64) as i32;
    let cursor_y_norm = ((cy.clamp(0, sh) as i64 * 1000) / sh as i64) as i32;

    if draw_grid {
        draw_coord_grid(&mut out_img);
    }

    if draw_cursor {
        let tx = ((cx.clamp(0, sw - 1) as i64 * target_w as i64) / sw as i64) as i32;
        let ty = ((cy.clamp(0, sh - 1) as i64 * target_h as i64) / sh as i64) as i32;
        draw_crosshair(&mut out_img, tx, ty, 12);
    }

    let signature = compute_luma_signature(&out_img);

    let mut jpeg_bytes = Vec::with_capacity(64 * 1024);
    let mut encoder = JpegEncoder::new_with_quality(Cursor::new(&mut jpeg_bytes), quality);
    encoder.encode_image(&out_img)?;

    let base64 = BASE64.encode(&jpeg_bytes);
    let capture_ms = start.elapsed().as_millis();

    Ok(CapturedFrame {
        jpeg_bytes,
        base64,
        screen_w: sw as u32,
        screen_h: sh as u32,
        cursor_x_norm,
        cursor_y_norm,
        capture_ms,
        target_w: target_w.max(1),
        target_h: target_h.max(1),
        signature,
        captured_at: start,
        view,
        monitor: mon,
    })
}

/// Cuts these rectangles (virtual screen pixels) out of one sharp screenshot, as base64 JPEGs.
pub fn capture_parts(rects: &[[i32; 4]], max_width: u32) -> Result<Vec<String>> {
    let mon = rects
        .first()
        .map(|r| monitor_containing_rect(*r))
        .unwrap_or_else(active_monitor_rect);
    let sw = (mon[2] - mon[0]).max(2);
    let sh = (mon[3] - mon[1]).max(2);
    let full = capture_view(sw as u32, sh as u32, 92, false, false, Some(mon))?;
    let img = image::load_from_memory(&full.jpeg_bytes)?.to_rgb8();
    let mut out = Vec::with_capacity(rects.len());
    for r in rects {
        let (x0, y0) = (
            (r[0] - mon[0]).clamp(0, sw - 2) as u32,
            (r[1] - mon[1]).clamp(0, sh - 2) as u32,
        );
        let w = ((r[2] - mon[0]).clamp(0, sw) as u32).saturating_sub(x0).max(2);
        let h = ((r[3] - mon[1]).clamp(0, sh) as u32).saturating_sub(y0).max(2);
        let mut part = image::imageops::crop_imm(&img, x0, y0, w, h).to_image();
        if w > max_width {
            let th = (h * max_width / w).max(1);
            part = image::imageops::resize(&part, max_width, th, image::imageops::FilterType::Triangle);
        }
        let mut bytes = Vec::new();
        JpegEncoder::new_with_quality(Cursor::new(&mut bytes), 88).encode_image(&part)?;
        out.push(BASE64.encode(&bytes));
    }
    Ok(out)
}

/// The screen around a place in its real size, in grey, and where its corner lies. Blocking.
pub fn capture_around(px: i32, py: i32, w: i32, h: i32) -> Option<(image::GrayImage, (i32, i32))> {
    let m = monitor_of_point(px, py).unwrap_or_else(active_monitor_rect);
    let (w, h) = (w.min(m[2] - m[0]), h.min(m[3] - m[1]));
    let (x, y) = ((px - w / 2).clamp(m[0], m[2] - w), (py - h / 2).clamp(m[1], m[3] - h));
    let frame = capture_view(w.max(2) as u32, h.max(2) as u32, 92, false, false, Some([x, y, x + w, y + h])).ok()?;
    Some((image::load_from_memory(&frame.jpeg_bytes).ok()?.to_luma8(), (x, y)))
}

/// The part of the screen around a place, `share` of its width and height, enlarged to at most 1920 pixels across.
/// Gives the picture, the part, the monitor and the size of the picture. Blocking.
pub fn capture_closer(px: i32, py: i32, share: f32) -> Result<(String, [i32; 4], [i32; 4], (u32, u32))> {
    let mon = monitor_of_point(px, py).unwrap_or_else(active_monitor_rect);
    let (mw, mh) = (mon[2] - mon[0], mon[3] - mon[1]);
    let (w, h) = (((mw as f32 * share) as i32).max(200).min(mw), ((mh as f32 * share) as i32).max(150).min(mh));
    let (x, y) = ((px - w / 2).clamp(mon[0], mon[2] - w), (py - h / 2).clamp(mon[1], mon[3] - h));
    let part = [x, y, x + w, y + h];
    let frame = capture_view(w as u32, h as u32, 95, false, false, Some(part))?;
    let (tw, th) = closer_size(w as u32, h as u32);
    if (tw, th) == (w as u32, h as u32) {
        return Ok((frame.base64, part, mon, (tw, th)));
    }
    let img = image::load_from_memory(&frame.jpeg_bytes)?.to_rgb8();
    let img = image::imageops::resize(&img, tw, th, image::imageops::FilterType::CatmullRom);
    let mut bytes = Vec::with_capacity(256 * 1024);
    JpegEncoder::new_with_quality(Cursor::new(&mut bytes), 88).encode_image(&img)?;
    Ok((BASE64.encode(&bytes), part, mon, (tw, th)))
}

/// At most three times as large, and at most 1920 on the longer side.
fn closer_size(w: u32, h: u32) -> (u32, u32) {
    let by = (1920.0 / w.max(h).max(1) as f32).min(3.0);
    (((w as f32 * by).round() as u32).max(1), ((h as f32 * by).round() as u32).max(1))
}

/// Saves the whole screen the user works on as a picture. Blocking.
pub fn save_screen(to: &std::path::Path) -> Result<()> {
    let m = active_monitor_rect();
    let frame = capture_view((m[2] - m[0]).max(2) as u32, (m[3] - m[1]).max(2) as u32, 95, false, false, Some(m))?;
    Ok(std::fs::write(to, frame.jpeg_bytes)?)
}

const SIG_W: usize = 64;
const SIG_H: usize = 36;

/// Average brightness of a 64x36 cell grid. Averaging whole cells (instead of sampling single
/// pixels) makes small changes such as typed text or a new tab visible to `changed_percent`.
pub fn compute_luma_signature(img: &RgbImage) -> Vec<u8> {
    let w = img.width() as usize;
    let h = img.height() as usize;
    let mut sum = vec![0u32; SIG_W * SIG_H];
    let mut count = vec![0u32; SIG_W * SIG_H];
    for (y, row) in img.as_raw().chunks_exact(w.max(1) * 3).enumerate() {
        let gy = y * SIG_H / h;
        for (x, p) in row.chunks_exact(3).enumerate() {
            let i = gy * SIG_W + x * SIG_W / w;
            sum[i] += (p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000;
            count[i] += 1;
        }
    }
    sum.iter()
        .zip(&count)
        .map(|(s, c)| (s / (*c).max(1)) as u8)
        .collect()
}

/// Percentage (0..100) of grid cells whose brightness changed between two frames.
pub fn changed_percent(a: &[u8], b: &[u8]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 100.0;
    }
    let changed = a.iter().zip(b).filter(|(x, y)| x.abs_diff(**y) > 2).count();
    changed as f32 * 100.0 / a.len() as f32
}

/// Title of the window that currently receives keyboard input.
pub fn foreground_title() -> String {
    if !crate::only::front() {
        return String::new();
    }
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(GetForegroundWindow(), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}
/// Background continuous screen capture buffer (Skydive-style live vision feed).
/// Sleeps with ~0% CPU when idle; captures at ~10-12 FPS when a task is running so
/// the next step grabs a fresh frame in ~0ms.
#[derive(Clone)]
pub struct LiveFrameBuffer {
    active: Arc<AtomicBool>,
    params: Arc<Mutex<(u32, u32, u8, bool, bool)>>,
    latest: Arc<Mutex<Option<CapturedFrame>>>,
    ring: Arc<Mutex<VecDeque<CapturedFrame>>>,
    interval_ms: Arc<AtomicU64>,
}

/// A clip never looks further back than this.
pub const CLIP_MAX_AGE_MS: u128 = 2600;

impl Default for LiveFrameBuffer {
    fn default() -> Self {
        Self::new()
    }
}

/// Selects up to `count` frame indices from a slice of frame ages (in ms, oldest -> newest),
/// walking backwards from newest and enforcing at least `min_gap_ms` between chosen frames
/// while discarding frames older than `max_age_ms`. Returned indices are oldest -> newest.
pub fn select_clip_indices(
    ages_ms: &[u128],
    count: usize,
    min_gap_ms: u128,
    max_age_ms: u128,
) -> Vec<usize> {
    if ages_ms.is_empty() || count == 0 {
        return Vec::new();
    }
    let mut picked = Vec::with_capacity(count);
    let mut last_age: Option<u128> = None;
    for (idx, &age) in ages_ms.iter().enumerate().rev() {
        if age > max_age_ms {
            continue;
        }
        let ok = match last_age {
            None => true,
            Some(prev) => age.saturating_sub(prev) >= min_gap_ms,
        };
        if ok {
            picked.push(idx);
            last_age = Some(age);
            if picked.len() >= count {
                break;
            }
        }
    }
    picked.reverse();
    picked
}

impl LiveFrameBuffer {
    pub fn new() -> Self {
        let active = Arc::new(AtomicBool::new(false));
        let params = Arc::new(Mutex::new((1280u32, 720u32, 85u8, true, true)));
        let latest = Arc::new(Mutex::new(None));
        let ring = Arc::new(Mutex::new(VecDeque::<CapturedFrame>::with_capacity(32)));

        let act_c = active.clone();
        let par_c = params.clone();
        let lat_c = latest.clone();
        let ring_c = ring.clone();
        let interval_ms = Arc::new(AtomicU64::new(100));
        let int_c = interval_ms.clone();

        thread::Builder::new()
            .name("skyrust-live-vision".to_string())
            .spawn(move || loop {
                if !act_c.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(80));
                    continue;
                }
                let started = std::time::Instant::now();
                let (w, h, q, draw_cursor, draw_grid) = *par_c.lock().unwrap();
                if let Ok(frame) = capture_jpeg_with_grid(w, h, q, draw_cursor, draw_grid) {
                    {
                        let mut r = ring_c.lock().unwrap();
                        // Keep enough history for the slowest clip, whatever the frame rate
                        while r.len() >= 160
                            || r.front().is_some_and(|f| f.captured_at.elapsed().as_millis() > CLIP_MAX_AGE_MS)
                        {
                            r.pop_front();
                        }
                        r.push_back(frame.clone());
                    }
                    *lat_c.lock().unwrap() = Some(frame);
                }
                let interval = Duration::from_millis(int_c.load(Ordering::Relaxed));
                thread::sleep(interval.saturating_sub(started.elapsed()).max(Duration::from_millis(4)));
            })
            .ok();

        Self {
            active,
            params,
            latest,
            ring,
            interval_ms,
        }
    }

    /// Frame rate of the live feed. Never slower than 10 per second, so that a decision always
    /// starts from a fresh picture; slower settings only space out the frames of a clip.
    pub fn set_fps(&self, fps: f32) {
        self.interval_ms.store((1000.0 / fps.clamp(10.0, 60.0)) as u64, Ordering::Relaxed);
    }

    pub fn configure(
        &self,
        active: bool,
        w: u32,
        h: u32,
        quality: u8,
        draw_cursor: bool,
        draw_grid: bool,
    ) {
        let prev = *self.params.lock().unwrap();
        let changed = prev.0 != w
            || prev.1 != h
            || prev.2 != quality
            || prev.3 != draw_cursor
            || prev.4 != draw_grid;
        *self.params.lock().unwrap() = (w, h, quality, draw_cursor, draw_grid);
        if changed || !active {
            *self.latest.lock().unwrap() = None;
            self.ring.lock().unwrap().clear();
        }
        self.active.store(active, Ordering::Relaxed);
    }

    /// Waits a moment until the feed shows the screen as it is after `t`. Blocking, 200 ms at most.
    pub fn wait_newer_than(&self, t: Instant) {
        let limit = Instant::now() + Duration::from_millis(200);
        while Instant::now() < limit {
            if self.latest.lock().unwrap().as_ref().is_some_and(|f| f.captured_at >= t) {
                return;
            }
            thread::sleep(Duration::from_millis(8));
        }
    }

    pub fn latest_fresh(&self, max_age_ms: u128, w: u32, h: u32) -> Option<CapturedFrame> {
        let guard = self.latest.lock().unwrap();
        let frame = guard.as_ref()?;
        let cur_view = crate::games::view();
        let mon_ok = cur_view.is_some() || frame.monitor == active_monitor_rect();
        if frame.target_w == w
            && frame.target_h == h
            && frame.view == cur_view
            && mon_ok
            && frame.captured_at.elapsed().as_millis() <= max_age_ms
        {
            Some(frame.clone())
        } else {
            None
        }
    }

    /// Returns up to `count` spaced frames from the rolling ring buffer (oldest -> newest)
    /// for instant (~0ms wait) 2-FPS live video clips fed to omni models.
    pub fn recent_clip(
        &self,
        count: usize,
        min_gap_ms: u128,
        max_age_ms: u128,
        w: u32,
        h: u32,
    ) -> Vec<CapturedFrame> {
        let r = self.ring.lock().unwrap();
        let cur_view = crate::games::view();
        let cur_mon = active_monitor_rect();
        let matching: Vec<&CapturedFrame> = r
            .iter()
            .filter(|f| {
                f.target_w == w
                    && f.target_h == h
                    && f.view == cur_view
                    && (cur_view.is_some() || f.monitor == cur_mon)
            })
            .collect();
        let ages: Vec<u128> = matching
            .iter()
            .map(|f| f.captured_at.elapsed().as_millis())
            .collect();
        let idxs = select_clip_indices(&ages, count, min_gap_ms, max_age_ms);
        idxs.into_iter().map(|i| matching[i].clone()).collect()
    }
}

fn blend_pixel(img: &mut RgbImage, x: i32, y: i32, color: [u8; 3], alpha: f32) {
    if x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 {
        return;
    }
    let p = img.get_pixel_mut(x as u32, y as u32);
    let inv = 1.0 - alpha;
    p[0] = (p[0] as f32 * inv + color[0] as f32 * alpha).round() as u8;
    p[1] = (p[1] as f32 * inv + color[1] as f32 * alpha).round() as u8;
    p[2] = (p[2] as f32 * inv + color[2] as f32 * alpha).round() as u8;
}

const DIGIT_BITMAPS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111], // 0
    [0b010, 0b110, 0b010, 0b010, 0b111], // 1
    [0b111, 0b001, 0b111, 0b100, 0b111], // 2
    [0b111, 0b001, 0b111, 0b001, 0b111], // 3
    [0b101, 0b101, 0b111, 0b001, 0b001], // 4
    [0b111, 0b100, 0b111, 0b001, 0b111], // 5
    [0b111, 0b100, 0b111, 0b101, 0b111], // 6
    [0b111, 0b001, 0b010, 0b010, 0b010], // 7
    [0b111, 0b101, 0b111, 0b101, 0b111], // 8
    [0b111, 0b101, 0b111, 0b001, 0b111], // 9
];

fn draw_number_badge(img: &mut RgbImage, x0: i32, y0: i32, value: u32) {
    let text = value.to_string();
    let scale = 2i32;
    let char_w = 3 * scale;
    let gap = 2i32;
    let total_w = (text.len() as i32) * char_w + ((text.len() as i32).saturating_sub(1)) * gap;
    let total_h = 5 * scale;
    let pad = 2i32;

    for by in (y0 - pad)..=(y0 + total_h + pad) {
        for bx in (x0 - pad)..=(x0 + total_w + pad) {
            blend_pixel(img, bx, by, [8, 12, 20], 0.65);
        }
    }

    let mut cx = x0;
    for ch in text.bytes() {
        let d = (ch.saturating_sub(b'0') as usize).min(9);
        let rows = DIGIT_BITMAPS[d];
        for (ry, &bits) in rows.iter().enumerate() {
            for rx in 0..3 {
                if (bits & (1 << (2 - rx))) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            blend_pixel(
                                img,
                                cx + rx * scale + sx,
                                y0 + ry as i32 * scale + sy,
                                [140, 245, 255],
                                0.92,
                            );
                        }
                    }
                }
            }
        }
        cx += char_w + gap;
    }
}

/// Draws a faint `100..900` normalized coordinate ruler grid onto Desktop screenshots
/// so VLMs pinpoint exact `(x, y)` click coordinates accurately without obscuring browser tabs.
pub fn draw_coord_grid(img: &mut RgbImage) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    if w < 100 || h < 100 {
        return;
    }
    let line_color = [0u8, 220u8, 255u8];
    for step in (100..=900).step_by(100) {
        let x = (step * w) / 1000;
        let y = (step * h) / 1000;
        for py in 0..h {
            blend_pixel(img, x, py, line_color, 0.18);
        }
        for px in 0..w {
            blend_pixel(img, px, y, line_color, 0.18);
        }
    }
    // X-axis badges safely above the taskbar (never over browser tabs!)
    let label_y = ((920 * h) / 1000).clamp(16, (h - 16).max(16));
    let label_x = ((10 * w) / 1000).clamp(4, (w - 30).max(4));
    for step in (100..=900).step_by(100) {
        let x = (step * w) / 1000;
        let y = (step * h) / 1000;
        draw_number_badge(img, (x - 11).clamp(4, (w - 28).max(4)), label_y, step as u32);
        draw_number_badge(img, label_x, (y - 5).clamp(4, (h - 16).max(4)), step as u32);
    }
}

fn draw_crosshair(img: &mut RgbImage, cx: i32, cy: i32, radius: i32) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let red = Rgb([255, 48, 48]);
    let white = Rgb([255, 255, 255]);

    for d in -radius..=radius {
        let px = cx + d;
        if px >= 0 && px < w {
            if cy - 1 >= 0 {
                img.put_pixel(px as u32, (cy - 1) as u32, white);
            }
            if cy >= 0 && cy < h {
                img.put_pixel(px as u32, cy as u32, red);
            }
            if cy + 1 < h {
                img.put_pixel(px as u32, (cy + 1) as u32, white);
            }
        }
        let py = cy + d;
        if py >= 0 && py < h {
            if cx - 1 >= 0 {
                img.put_pixel((cx - 1) as u32, py as u32, white);
            }
            if cx >= 0 && cx < w {
                img.put_pixel(cx as u32, py as u32, red);
            }
            if cx + 1 < w {
                img.put_pixel((cx + 1) as u32, py as u32, white);
            }
        }
    }
}

pub fn draw_click_marker(jpeg_bytes: &[u8], x_norm: i32, y_norm: i32) -> Option<Vec<u8>> {
    let mut img = image::load_from_memory(jpeg_bytes).ok()?.to_rgb8();
    let w = img.width() as i32;
    let h = img.height() as i32;
    let cx = (x_norm.clamp(0, 1000) * w) / 1000;
    let cy = (y_norm.clamp(0, 1000) * h) / 1000;
    let cyan = Rgb([0, 229, 255]);

    let r = 14i32;
    for angle in 0..360 {
        let rad = (angle as f32).to_radians();
        for thickness in 0..2 {
            let rr = (r + thickness) as f32;
            let px = cx + (rad.cos() * rr) as i32;
            let py = cy + (rad.sin() * rr) as i32;
            if px >= 0 && px < w && py >= 0 && py < h {
                img.put_pixel(px as u32, py as u32, cyan);
            }
        }
    }

    let mut out = Vec::with_capacity(jpeg_bytes.len());
    let mut enc = JpegEncoder::new_with_quality(Cursor::new(&mut out), 72);
    enc.encode_image(&img).ok()?;
    Some(out)
}

/// Draws Set-of-Marks numbered outlines (`1..=rects.len()`) over unlabeled UIA icon controls
/// mapped from virtual-screen coordinates into the screenshot image space.
pub fn draw_som_marks(
    jpeg_bytes: &[u8],
    rects: &[[i32; 4]],
    mon: [i32; 4],
    quality: u8,
) -> Option<(Vec<u8>, String)> {
    if rects.is_empty() {
        return None;
    }
    let mut img = image::load_from_memory(jpeg_bytes).ok()?.to_rgb8();
    let w = img.width() as i32;
    let h = img.height() as i32;
    let mw = (mon[2] - mon[0]).max(1) as i64;
    let mh = (mon[3] - mon[1]).max(1) as i64;
    let border = [255u8, 190u8, 40u8];

    for (idx, r) in rects.iter().enumerate() {
        let x0 = (((r[0] - mon[0]) as i64 * w as i64) / mw).clamp(0, (w - 1).max(0) as i64) as i32;
        let y0 = (((r[1] - mon[1]) as i64 * h as i64) / mh).clamp(0, (h - 1).max(0) as i64) as i32;
        let x1 = (((r[2] - mon[0]) as i64 * w as i64) / mw).clamp(0, (w - 1).max(0) as i64) as i32;
        let y1 = (((r[3] - mon[1]) as i64 * h as i64) / mh).clamp(0, (h - 1).max(0) as i64) as i32;
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        for px in x0..=x1 {
            blend_pixel(&mut img, px, y0, border, 0.80);
            blend_pixel(&mut img, px, y1, border, 0.80);
        }
        for py in y0..=y1 {
            blend_pixel(&mut img, x0, py, border, 0.80);
            blend_pixel(&mut img, x1, py, border, 0.80);
        }
        let bx = x0.clamp(2, (w - 28).max(2));
        let by = if y0 >= 16 { y0 - 14 } else { (y1 + 2).min((h - 14).max(2)) };
        draw_number_badge(&mut img, bx, by, (idx + 1) as u32);
    }

    let mut out = Vec::with_capacity(jpeg_bytes.len() + 4096);
    let mut enc = JpegEncoder::new_with_quality(Cursor::new(&mut out), quality.clamp(50, 95));
    enc.encode_image(&img).ok()?;
    let b64 = BASE64.encode(&out);
    Some((out, b64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thin_lines_survive_at_every_percentage() {
        let (w, h) = (640usize, 360usize);
        for p in [20, 30, 40, 50, 60, 70, 80, 90] {
            let (tw, th) = (w * p / 100, h * p / 100);
            for line in [100usize, 101, 102, 103] {
                let mut screen = vec![0u8; w * h * 4];
                screen[line * w * 4..(line + 1) * w * 4].fill(250);
                let mut out = vec![0u8; tw * th * 3];
                shrink(&screen, (w, h), (tw, th), &mut out);
                let brightest = *out.iter().max().unwrap();
                assert!(brightest as usize >= 250 * p / 100 / 2, "{p}% line {line}: {brightest}");
            }
            let mut out = vec![0u8; tw * th * 3];
            shrink(&vec![200u8; w * h * 4], (w, h), (tw, th), &mut out);
            assert!(out.iter().all(|v| *v == 200), "{p}%");
        }
    }

    #[test]
    fn test_changed_percent_sees_small_changes() {
        let base = RgbImage::from_pixel(1280, 720, Rgb([240, 240, 240]));
        let mut typed = base.clone();
        // A short word in a search box: a few dark strokes the old 16x9 sampling always missed
        for i in 0..5u32 {
            for y in 50..62 {
                for x in 0..2 {
                    typed.put_pixel(500 + i * 8 + x, y, Rgb([20, 20, 20]));
                }
            }
        }
        let (a, b) = (compute_luma_signature(&base), compute_luma_signature(&typed));
        assert_eq!(changed_percent(&a, &a), 0.0);
        assert!(changed_percent(&a, &b) > 0.0);
    }
    #[test]
    fn test_select_clip_indices() {
        // Oldest -> newest ages in ms
        let ages = vec![3000, 1200, 1000, 600, 400, 100];
        let picked = select_clip_indices(&ages, 3, 450, 2600);
        // Should skip 3000 (>2600), pick idx 5 (100), idx 3 (600, gap 500), idx 1 (1200, gap 600)
        assert_eq!(picked, vec![1, 3, 5]);

        let two = select_clip_indices(&ages, 2, 450, 2600);
        assert_eq!(two, vec![3, 5]);
        assert!(select_clip_indices(&[], 3, 450, 2600).is_empty());
    }

    /// Of the real screen: `cargo test real_closer -- --ignored`
    #[test]
    #[ignore]
    fn a_real_closer_look() {
        init_dpi_awareness();
        let m = active_monitor_rect();
        for (px, py) in [(m[0], m[1]), (m[2] - 1, m[3] - 1), ((m[0] + m[2]) / 2, (m[1] + m[3]) / 2)] {
            for share in [0.5, 0.375, 0.25] {
                let t = Instant::now();
                let (b64, part, mon, size) = capture_closer(px, py, share).unwrap();
                let img = image::load_from_memory(&BASE64.decode(b64).unwrap()).unwrap();
                println!("{part:?} -> {size:?} {}ms", t.elapsed().as_millis());
                assert_eq!((img.width(), img.height()), size);
                assert!(part[0] >= mon[0] && part[1] >= mon[1] && part[2] <= mon[2] && part[3] <= mon[3]);
                assert!((part[0]..=part[2]).contains(&px) && (part[1]..=part[3]).contains(&py));
            }
        }
        let to = std::env::temp_dir().join("skyrust_screen.jpg");
        save_screen(&to).unwrap();
        assert_eq!(image::image_dimensions(&to).unwrap(), ((m[2] - m[0]) as u32, (m[3] - m[1]) as u32));
        std::fs::remove_file(to).unwrap();
    }

    #[test]
    fn a_closer_look_keeps_its_shape() {
        assert_eq!(closer_size(1280, 720), (1920, 1080));
        assert_eq!(closer_size(200, 150), (600, 450));
        assert_eq!(closer_size(1080, 1920), (1080, 1920));
        assert_eq!(closer_size(2560, 720), (1920, 540));
    }

    #[test]
    fn test_draw_coord_grid() {
        for (w, h) in [(512u32, 288u32), (960, 540), (1280, 720)] {
            let mut img = RgbImage::from_pixel(w, h, Rgb([20, 20, 20]));
            draw_coord_grid(&mut img);
            // Center vertical line (x = 500/1000) must be tinted brighter than background
            let p = img.get_pixel((500 * w) / 1000, h / 2);
            assert!(p[2] > 20, "expected cyan tint on grid line for {w}x{h}");
        }
    }

    fn shrink_reference(bgra: &[u8], (sw_u, sh_u): (usize, usize), (tw, th): (usize, usize)) -> Vec<u8> {
        let spans = |from: usize, to: usize| -> Vec<(usize, Vec<u32>)> {
            (0..to)
                .map(|d| {
                    let (a, b) = (d * from, (d + 1) * from);
                    let first = a / to;
                    let last = (b - 1) / to;
                    (first, (first..=last).map(|p| (b.min((p + 1) * to) - a.max(p * to)) as u32).collect())
                })
                .collect()
        };
        let (xs, ys) = (spans(sw_u, tw), spans(sh_u, th));
        let all = (sw_u * sh_u) as u64;
        let mut out = vec![0u8; tw * th * 3];
        for (dy, (y0, wys)) in ys.iter().enumerate() {
            for (dx, (x0, wxs)) in xs.iter().enumerate() {
                let mut sum = [0u64; 3];
                for (j, wy) in wys.iter().enumerate() {
                    let at = ((y0 + j) * sw_u + x0) * 4;
                    for (px, wx) in bgra[at..].chunks_exact(4).zip(wxs) {
                        let w = (wy * wx) as u64;
                        sum[0] += px[2] as u64 * w;
                        sum[1] += px[1] as u64 * w;
                        sum[2] += px[0] as u64 * w;
                    }
                }
                let di = (dy * tw + dx) * 3;
                for c in 0..3 {
                    out[di + c] = ((sum[c] + all / 2) / all) as u8;
                }
            }
        }
        out
    }

    #[test]
    fn separable_shrink_matches_reference_exact() {
        for ((sw, sh), (tw, th)) in [
            ((640usize, 360usize), (400usize, 225usize)),
            ((253, 141), (117, 65)),
            ((320, 180), (96, 54)),
        ] {
            let mut bgra = vec![0u8; sw * sh * 4];
            for y in 0..sh {
                for x in 0..sw {
                    let i = (y * sw + x) * 4;
                    bgra[i] = ((x * 7 + y * 3) & 0xFF) as u8;
                    bgra[i + 1] = ((x * 5 + y * 11) & 0xFF) as u8;
                    bgra[i + 2] = ((x * 13 + y * 17) & 0xFF) as u8;
                    bgra[i + 3] = 255;
                }
            }
            let mut got = vec![0u8; tw * th * 3];
            shrink(&bgra, (sw, sh), (tw, th), &mut got);
            let want = shrink_reference(&bgra, (sw, sh), (tw, th));
            assert_eq!(got, want, "mismatch at {sw}x{sh} -> {tw}x{th}");
        }
    }

    #[test]
    fn multi_monitor_px_norm_roundtrip() {
        for mon in [
            [0, 0, 2560, 1440],
            [-1920, 0, 0, 1080],
            [2560, -200, 4480, 880],
        ] {
            for (xn, yn) in [(0, 0), (500, 500), (250, 750), (990, 990)] {
                let (px, py) = norm_to_px_in(xn, yn, mon);
                assert!(px >= mon[0] && px < mon[2] && py >= mon[1] && py < mon[3]);
                let (rx, ry) = px_to_norm_in(px, py, mon);
                assert!((rx - xn).abs() <= 2 && (ry - yn).abs() <= 2, "{mon:?} ({xn},{yn}) -> ({px},{py}) -> ({rx},{ry})");
            }
        }
    }

    #[test]
    fn som_marks_annotate_icons_cleanly() {
        let base = RgbImage::from_pixel(640, 360, Rgb([20, 24, 32]));
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(Cursor::new(&mut jpeg), 85)
            .encode_image(&base)
            .unwrap();
        let mon = [-1920, 0, 0, 1080];
        let rects = [
            [-1800, 60, -1720, 120],
            [-1500, 60, -1420, 120],
            [-200, 20, -120, 80],
        ];
        let (out_jpg, b64) = draw_som_marks(&jpeg, &rects, mon, 85).unwrap();
        assert!(!b64.is_empty());
        let after = image::load_from_memory(&out_jpg).unwrap().to_rgb8();
        assert_eq!(after.dimensions(), (640, 360));
        // Amber border at mapped first icon top edge must brighten the dark background
        let p = after.get_pixel(40, 20);
        assert!(p[0] > 40 && p[1] > 40, "expected SoM border tint, got {p:?}");
    }

    #[test]
    fn dxgi_or_gdi_capture_succeeds() {
        let f = capture_jpeg(320, 180, 75, false).unwrap();
        assert_eq!((f.target_w, f.target_h), (320, 180));
        assert!(!f.jpeg_bytes.is_empty() && !f.signature.is_empty());
        assert!(f.monitor[2] > f.monitor[0] && f.monitor[3] > f.monitor[1]);
    }
}
