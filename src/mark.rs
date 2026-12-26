//! Draws a circle, box, triangle, line or arrow on top of the screen to point something out.
//! Clicks go through it, and the models never see it in their screenshots.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW, GdiFlush, SelectObject,
    SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, DIB_RGB_COLORS, DT_CENTER, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, HGDIOBJ, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW, RegisterClassW,
    SetWindowDisplayAffinity, ShowWindow, UpdateLayeredWindow, MSG, PM_REMOVE, SW_SHOWNOACTIVATE, ULW_ALPHA,
    WDA_EXCLUDEFROMCAPTURE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Circle,
    Square,
    Triangle,
    Line,
    Arrow,
}

/// Room around the thing for the outline and its glow.
const PAD: i32 = 46;
const STROKE: f32 = 4.5;
const COLOR: [f32; 3] = [255.0, 176.0, 32.0];

/// Raised by every new mark and by `hide`, which ends the one on screen.
static CURRENT: AtomicU64 = AtomicU64::new(0);

pub fn hide() {
    CURRENT.fetch_add(1, Ordering::SeqCst);
}

/// Points at `rect` (left, top, right, bottom in screen pixels) for `ms` milliseconds.
pub fn show(shape: Shape, rect: [i32; 4], ms: u64) {
    let id = CURRENT.fetch_add(1, Ordering::SeqCst) + 1;
    spawn(id, shape, rect, ms, 0);
}

/// Frames all of them at once with the numbers 1, 2, 3...
pub fn show_numbers(rects: &[[i32; 4]], ms: u64) {
    let id = CURRENT.fetch_add(1, Ordering::SeqCst) + 1;
    for (i, r) in rects.iter().enumerate() {
        spawn(id, Shape::Square, *r, ms, i + 1);
    }
}

fn spawn(id: u64, shape: Shape, rect: [i32; 4], ms: u64, number: usize) {
    std::thread::Builder::new()
        .name("skyrust-mark".to_string())
        .spawn(move || unsafe { run(id, shape, rect, Duration::from_millis(ms), number) })
        .ok();
}

const BADGE: i32 = 40;

/// Puts a round number on the corner at `cx`, `cy` of the finished pixels.
unsafe fn draw_number(px: &mut [u8], fw: i32, cx: i32, cy: i32, number: usize) {
    let dc = CreateCompatibleDC(None);
    let mut bits = std::ptr::null_mut();
    if let Ok(bmp) = CreateDIBSection(dc, &crate::orb::bitmap_info(BADGE, BADGE), DIB_RGB_COLORS, &mut bits, None, 0) {
        if !bits.is_null() {
            let old = SelectObject(dc, HGDIOBJ(bmp.0));
            let font = CreateFontW(-26, 0, 0, 0, 800, 0, 0, 0, 1, 0, 0, 4, 0, w!("Segoe UI"));
            let old_font = SelectObject(dc, HGDIOBJ(font.0));
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x00FF_FFFF));
            let mut text: Vec<u16> = number.to_string().encode_utf16().collect();
            let mut r = RECT { left: 0, top: 0, right: BADGE, bottom: BADGE };
            DrawTextW(dc, &mut text, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            let _ = GdiFlush();
            let glyph = std::slice::from_raw_parts(bits as *const u8, (BADGE * BADGE * 4) as usize);
            for y in 0..BADGE {
                for x in 0..BADGE {
                    let (sx, sy) = (cx - BADGE / 2 + x, cy - BADGE / 2 + y);
                    let i = ((sy * fw + sx) * 4) as usize;
                    if sx < 0 || sy < 0 || sx >= fw || i + 3 >= px.len() {
                        continue;
                    }
                    let mid = BADGE as f32 / 2.0;
                    let d = (x as f32 + 0.5 - mid).hypot(y as f32 + 0.5 - mid);
                    let cover = (mid - 0.5 - d).clamp(0.0, 1.0);
                    let ring = (d - mid + 3.5).clamp(0.0, 1.0);
                    let ink = (glyph[((y * BADGE + x) * 4 + 1) as usize] as f32 / 255.0).max(ring);
                    for (c, v) in [COLOR[2], COLOR[1], COLOR[0]].into_iter().enumerate() {
                        let v = v * (1.0 - ink) + 22.0 * ink;
                        px[i + c] = (v * cover + px[i + c] as f32 * (1.0 - cover)) as u8;
                    }
                    px[i + 3] = (255.0 * cover + px[i + 3] as f32 * (1.0 - cover)).ceil() as u8;
                }
            }
            SelectObject(dc, old_font);
            let _ = DeleteObject(HGDIOBJ(font.0));
            SelectObject(dc, old);
        }
        let _ = DeleteObject(HGDIOBJ(bmp.0));
    }
    let _ = DeleteDC(dc);
}

fn segment(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((px - a.0) * dx + (py - a.1) * dy) / (dx * dx + dy * dy).max(1.0)).clamp(0.0, 1.0);
    (px - a.0 - t * dx).hypot(py - a.1 - t * dy)
}

/// Distance from a point to the outline. The thing itself is `w` x `h` with its middle at 0,0.
fn outline(shape: Shape, x: f32, y: f32, w: f32, h: f32) -> f32 {
    let (hw, hh) = (w / 2.0, h / 2.0);
    let lines = |p: &[(f32, f32)]| {
        p.windows(2).map(|s| segment(x, y, s[0], s[1])).fold(f32::MAX, f32::min)
    };
    match shape {
        Shape::Circle => {
            let (a, b) = (hw + 16.0, hh + 16.0);
            let k = (x / a).hypot(y / b);
            let slope = (x / (a * a)).hypot(y / (b * b)).max(1e-5);
            ((k - 1.0) * k / slope).abs().min(((k - 1.0) * a.min(b)).abs().max(0.0) * 1.6)
        }
        Shape::Square => {
            let r = 12.0;
            let (qx, qy) = (x.abs() - (hw + 10.0 - r), y.abs() - (hh + 10.0 - r));
            (qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r).abs()
        }
        Shape::Triangle => {
            let (top, left, right) = ((0.0, -hh - 36.0), (-hw - 34.0, hh + 14.0), (hw + 34.0, hh + 14.0));
            lines(&[top, left, right, top])
        }
        Shape::Line => lines(&[(-hw, hh), (hw, hh)]),
        Shape::Arrow => {
            // Comes in from the lower right and ends at the middle of the thing
            let (tip, tail) = ((0.0, 0.0), (hw + 38.0, hh + 38.0));
            let len = tail.0.hypot(tail.1).max(1.0);
            let (ux, uy) = (tail.0 / len, tail.1 / len);
            let head = 26.0;
            let wing = |s: f32| (ux * head - uy * s * head * 0.6, uy * head + ux * s * head * 0.6);
            lines(&[tail, tip]).min(lines(&[wing(1.0), tip, wing(-1.0)]))
        }
    }
}

/// Premultiplied BGRA pixels of the whole mark.
fn render(shape: Shape, w: i32, h: i32) -> Vec<u8> {
    let (fw, fh) = (w + 2 * PAD, h + 2 * PAD);
    let mut px = vec![0u8; (fw * fh * 4) as usize];
    for y in 0..fh {
        for x in 0..fw {
            let d = outline(
                shape,
                x as f32 + 0.5 - fw as f32 / 2.0,
                y as f32 + 0.5 - fh as f32 / 2.0,
                w as f32,
                h as f32,
            );
            let line = (STROKE / 2.0 + 0.5 - d).clamp(0.0, 1.0);
            // A dark rim keeps the line visible on bright pictures
            let rim = (STROKE / 2.0 + 2.5 - d).clamp(0.0, 1.0) * 0.75;
            let glow = (1.0 - d / 15.0).clamp(0.0, 1.0).powi(2) * 0.35;
            let under = rim.max(glow);
            let alpha = line + under * (1.0 - line);
            if alpha <= 0.0 {
                continue;
            }
            let tint = if rim > glow { 0.12 } else { 1.0 };
            let i = ((y * fw + x) * 4) as usize;
            for (c, v) in [COLOR[2], COLOR[1], COLOR[0]].into_iter().enumerate() {
                px[i + c] = (v * line + v * tint * under * (1.0 - line)).min(255.0 * alpha) as u8;
            }
            px[i + 3] = (alpha * 255.0) as u8;
        }
    }
    px
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe fn run(id: u64, shape: Shape, rect: [i32; 4], stay: Duration, number: usize) {
    SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let instance = GetModuleHandleW(None).unwrap_or_default();
    let class = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: instance.into(),
        lpszClassName: w!("SkyRustMark"),
        ..Default::default()
    };
    RegisterClassW(&class); // fails harmlessly when it already exists
    let (w, h) = ((rect[2] - rect[0]).clamp(24, 4000), (rect[3] - rect[1]).clamp(if shape == Shape::Line { 10 } else { 24 }, 3000));
    let (fw, fh) = (w + 2 * PAD, h + 2 * PAD);
    let at = POINT {
        x: (rect[0] + rect[2]) / 2 - fw / 2,
        y: (rect[1] + rect[3]) / 2 - fh / 2,
    };
    let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
    let Ok(hwnd) = CreateWindowExW(
        style,
        w!("SkyRustMark"),
        w!("SkyRustMark"),
        WS_POPUP,
        at.x,
        at.y,
        fw,
        fh,
        None,
        None,
        instance,
        None,
    ) else {
        return;
    };
    // The variable is only for checking its look
    if std::env::var_os("SKYRUST_SHOW_BAR_IN_CAPTURE").is_none() {
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    }
    let mut px = render(shape, w, h);
    if number > 0 {
        // Outside the corner so the text stays readable; on the other side at the edge of the screen
        let cx = if rect[0] < 34 { fw - PAD + 12 } else { PAD - 12 };
        let cy = if rect[1] < 34 { fh - PAD + 12 } else { PAD - 12 };
        draw_number(&mut px, fw, cx, cy, number);
    }
    let dc = CreateCompatibleDC(None);
    let info = crate::orb::bitmap_info(fw, fh);
    let mut bits = std::ptr::null_mut();
    if let Ok(bmp) = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
        if !bits.is_null() {
            std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
            let old = SelectObject(dc, HGDIOBJ(bmp.0));
            let started = Instant::now();
            let mut opacity = 0.0f32;
            let mut shown = false;
            loop {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                let t = started.elapsed();
                let ending = t >= stay || CURRENT.load(Ordering::SeqCst) != id;
                opacity = (opacity + if ending { -0.16 } else { 0.14 }).clamp(0.0, 1.0);
                if ending && opacity <= 0.0 {
                    break;
                }
                // Two soft blinks catch the eye, then it rests
                let s = t.as_secs_f32();
                let blink = if s < 1.6 { 0.75 + 0.25 * (s * 7.8).cos() } else { 1.0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    SourceConstantAlpha: (opacity * blink * 255.0) as u8,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                    ..Default::default()
                };
                let (size, origin) = (SIZE { cx: fw, cy: fh }, POINT::default());
                let _ = UpdateLayeredWindow(
                    hwnd,
                    None,
                    Some(&at),
                    Some(&size),
                    dc,
                    Some(&origin),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
                if !shown {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    shown = true;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            SelectObject(dc, old);
        }
        let _ = DeleteObject(HGDIOBJ(bmp.0));
    }
    let _ = DeleteDC(dc);
    let _ = DestroyWindow(hwnd);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_drawn_on_the_corner() {
        let (w, h) = (90, 26);
        let (fw, fh) = (w + 2 * PAD, h + 2 * PAD);
        let mut seen: Vec<Vec<u8>> = Vec::new();
        for n in 1..=9 {
            let mut px = render(Shape::Square, w, h);
            unsafe { draw_number(&mut px, fw, PAD - 12, PAD - 12, n) };
            assert!(px.chunks(4).all(|p| p[..3].iter().all(|c| *c <= p[3].saturating_add(1))), "{n}");
            assert!(!seen.contains(&px), "{n} looks like another number");
            if let Ok(dir) = std::env::var("SKYRUST_ORB_DUMP") {
                let img = image::RgbImage::from_fn(fw as u32, fh as u32, |x, y| {
                    let p = &px[((y as i32 * fw + x as i32) * 4) as usize..];
                    let under = 255 - p[3] as u32;
                    image::Rgb([2, 1, 0].map(|c: usize| (p[c] as u32 + under).min(255) as u8))
                });
                img.save(format!("{dir}/number{n}.png")).unwrap();
            }
            seen.push(px);
        }
    }

    #[test]
    fn shapes_surround_the_thing_without_covering_it() {
        for shape in [Shape::Circle, Shape::Square, Shape::Triangle, Shape::Line, Shape::Arrow] {
            let (w, h) = (200, 120);
            let px = render(shape, w, h);
            let fw = w + 2 * PAD;
            let alpha = |x: i32, y: i32| px[((y * fw + x) * 4 + 3) as usize];
            assert!(px.chunks(4).any(|p| p[3] > 240), "{shape:?} is visible");
            if shape != Shape::Arrow {
                assert_eq!(alpha(fw / 2, PAD + h / 2), 0, "{shape:?} leaves the middle free");
            }
            // Colours are premultiplied, so none may exceed its alpha
            assert!(px.chunks(4).all(|p| p[..3].iter().all(|c| *c <= p[3].saturating_add(1))), "{shape:?}");
        }
    }
}
