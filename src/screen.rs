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
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
    HGDIOBJ, SRCCOPY,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowTextW, SM_CXSCREEN, SM_CYSCREEN,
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
    /// The part of the screen it shows, `None` for all of it.
    pub view: Option<[i32; 4]>,
}

pub fn init_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn screen_size() -> (i32, i32) {
    unsafe {
        let w = GetSystemMetrics(SM_CXSCREEN).max(1);
        let h = GetSystemMetrics(SM_CYSCREEN).max(1);
        (w, h)
    }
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

/// 2560 to 1600: every pixel counts by how much of it falls in. Leaving pixels out made thin lines vanish,
/// even the "minimize" sign of a window.
fn shrink(bgra: &[u8], (sw_u, sh_u): (usize, usize), (tw, th): (usize, usize), rgb_out: &mut [u8]) {
    let spans = |from: usize, to: usize| -> Vec<(usize, Vec<u32>)> {
        (0..to)
            .map(|d| {
                // In parts of 1/to of a pixel, so whole numbers are enough
                let (a, b) = (d * from, (d + 1) * from);
                let first = a / to;
                let last = (b - 1) / to;
                (first, (first..=last).map(|p| (b.min((p + 1) * to) - a.max(p * to)) as u32).collect())
            })
            .collect()
    };
    let (xs, ys) = (spans(sw_u, tw), spans(sh_u, th));
    let all = (sw_u * sh_u) as u64;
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
                rgb_out[di + c] = ((sum[c] + all / 2) / all) as u8;
            }
        }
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
    let (all_w, all_h) = screen_size();
    let v = view.unwrap_or([0, 0, all_w, all_h]);
    let (left, top) = (v[0].clamp(0, all_w - 2), v[1].clamp(0, all_h - 2));
    let (sw, sh) = ((v[2].min(all_w) - left).max(2), (v[3].min(all_h) - top).max(2));
    let (cx, cy) = cursor_pos();
    let (cx, cy) = (cx - left, cy - top);

    let mut bgra = unsafe {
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
        buf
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
    })
}

/// Cuts these rectangles (screen pixels) out of one sharp screenshot, as base64 JPEGs.
pub fn capture_parts(rects: &[[i32; 4]], max_width: u32) -> Result<Vec<String>> {
    let (sw, sh) = screen_size();
    let full = capture_view(sw as u32, sh as u32, 92, false, false, None)?;
    let img = image::load_from_memory(&full.jpeg_bytes)?.to_rgb8();
    let mut out = Vec::with_capacity(rects.len());
    for r in rects {
        let (x0, y0) = (r[0].clamp(0, sw - 2) as u32, r[1].clamp(0, sh - 2) as u32);
        let w = (r[2].clamp(0, sw) as u32).saturating_sub(x0).max(2);
        let h = (r[3].clamp(0, sh) as u32).saturating_sub(y0).max(2);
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
        if frame.target_w == w
            && frame.target_h == h
            && frame.view == crate::games::view()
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
        let matching: Vec<&CapturedFrame> = r
            .iter()
            .filter(|f| f.target_w == w && f.target_h == h && f.view == crate::games::view())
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
}
