//! Small floating bar at the top of the screen while the app window is minimized: app icon, a
//! moving wave that tells what SkyRust is doing, and a stop / listen button. Click the rest of it
//! to bring the window back, drag it to move it. The models never see it in their screenshots.
use crate::agent::AppState;
use crate::appwin;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW, GdiFlush,
    SelectObject, SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, DIB_RGB_COLORS, DT_CALCRECT, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_RTLREADING,
    DT_SINGLELINE, DT_WORDBREAK, HGDIOBJ, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetSystemMetrics, GetWindowLongW, GetWindowRect,
    LoadCursorW, PeekMessageW, TranslateMessage, RegisterClassW, SetWindowDisplayAffinity, SetWindowLongW,
    SetWindowPos, ShowWindow, SystemParametersInfoW, UpdateLayeredWindow, GWL_EXSTYLE,
    HWND_TOPMOST, IDC_HAND, MSG, PM_REMOVE, SM_CYSCREEN, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, ULW_ALPHA,
    WDA_EXCLUDEFROMCAPTURE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

// Sizes at 100% display scale. The margin around the bar holds its shadow.
const BODY_W: f32 = 216.0;
const BODY_H: f32 = 42.0;
const MARGIN: f32 = 8.0;
// Centres of the icon and the button, measured from the left and right end of the bar
const ICON_IN: f32 = 20.0;
const BUTTON_IN: f32 = 18.0;
/// The keyboard button, which opens the line to write in.
const KEYS_IN: f32 = 49.0;
/// Widest line of a reply before it wraps.
const TEXT_W: f32 = 400.0;

/// A reply waiting to be shown: text and how long it stays, in milliseconds.
static REPLY: Mutex<Option<(String, u64)>> = Mutex::new(None);

/// Shows a reply inside the bar. False when the bar is not on screen, so the caller can show it
/// somewhere else.
pub fn show_reply(text: &str, ms: u64) -> bool {
    // The bar has unfolded with the question itself
    if is_enabled() && crate::agent::danger_question().is_some() {
        return true;
    }
    if !is_enabled() || !appwin::bar_wanted() {
        return false;
    }
    let mut text = crate::gui::clean(text);
    if text.chars().count() > 800 {
        text = text.chars().take(800).collect::<String>() + "…";
    }
    if !text.is_empty() {
        *REPLY.lock().unwrap() = Some((text, ms.max(2500)));
    }
    true
}

/// A reply drawn once as a coverage mask; the animation only reveals it.
struct Panel {
    mask: Vec<u8>,
    w: i32,
    h: i32,
    line_h: i32,
    rtl: bool,
    /// Lines revealed so far.
    shown: f32,
    lines_per_sec: f32,
}

impl Panel {
    unsafe fn new(text: &str, scale: f32) -> Panel {
        // The first letter decides, as in any text editor: an English reply may quote an Arabic name
        let rtl = text.chars().find(|c| c.is_alphabetic()).is_some_and(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
        let dc = CreateCompatibleDC(None);
        let font = CreateFontW(
            -(16.0 * scale) as i32, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0,
            4, // grayscale smoothing: colored fringes would break the mask
            0,
            w!("Segoe UI"),
        );
        let old_font = SelectObject(dc, HGDIOBJ(font.0));
        let mut chars: Vec<u16> = text.encode_utf16().collect();
        let side = if rtl { DT_RIGHT | DT_RTLREADING } else { DT_LEFT };
        let flags = DT_WORDBREAK | DT_NOPREFIX | side;
        let mut r = RECT { right: (TEXT_W * scale) as i32, ..Default::default() };
        DrawTextW(dc, &mut chars, &mut r, flags | DT_CALCRECT);
        let mut one = RECT::default();
        DrawTextW(dc, &mut [65u16], &mut one, DT_SINGLELINE | DT_CALCRECT);
        let (w, h) = ((r.right - r.left).max(1), (r.bottom - r.top).max(1));
        let mut mask = vec![0u8; (w * h) as usize];
        let mut bits = std::ptr::null_mut();
        if let Ok(bmp) = CreateDIBSection(dc, &bitmap_info(w, h), DIB_RGB_COLORS, &mut bits, None, 0) {
            if !bits.is_null() {
                let old = SelectObject(dc, HGDIOBJ(bmp.0));
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, COLORREF(0x00FF_FFFF));
                let mut r = RECT { left: 0, top: 0, right: w, bottom: h };
                DrawTextW(dc, &mut chars, &mut r, flags);
                let _ = GdiFlush();
                let px = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
                for (m, p) in mask.iter_mut().zip(px.chunks_exact(4)) {
                    *m = p[1];
                }
                SelectObject(dc, old);
            }
            let _ = DeleteObject(HGDIOBJ(bmp.0));
        }
        SelectObject(dc, old_font);
        let _ = DeleteObject(HGDIOBJ(font.0));
        let _ = DeleteDC(dc);
        let line_h = (one.bottom - one.top).max(1);
        let lines = h as f32 / line_h as f32;
        // About reading-aloud speed, but never a long wait
        let seconds = (text.chars().count() as f32 / 42.0).clamp(0.5, 5.0);
        Panel { mask, w, h, line_h, rtl, shown: 0.0, lines_per_sec: (lines + 0.5) / seconds }
    }

    /// Coverage and "freshness" (1 = just appeared) of the text at a pixel.
    fn at(&self, x: i32, y: i32) -> (f32, f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return (0.0, 0.0);
        }
        let m = self.mask[(y * self.w + x) as usize];
        if m == 0 {
            return (0.0, 0.0);
        }
        let along = x as f32 / self.w as f32;
        let along = if self.rtl { 1.0 - along } else { along };
        let age = self.shown - (y / self.line_h) as f32 - along;
        let a = (age / 0.18).clamp(0.0, 1.0);
        (m as f32 / 255.0 * a, 1.0 - (age / 0.7).clamp(0.0, 1.0))
    }
}
static ENABLED: AtomicBool = AtomicBool::new(true);

// The two buttons under a question, at 100% display scale
const ASK_H: f32 = 48.0;
const ASK_W: f32 = 104.0;
const ASK_GAP: f32 = 12.0;
/// A question with its buttons is unfolded and takes clicks.
static ASKING: AtomicBool = AtomicBool::new(false);
/// What was pressed under it: 1 yes, 2 no.
static ANSWER: AtomicI32 = AtomicI32::new(0);

/// The buttons under a question, "yes" on the side where reading begins.
struct Ask {
    yes: Panel,
    no: Panel,
    arabic: bool,
    /// Seconds since it came up.
    time: f32,
    /// The button under the mouse.
    under: Option<bool>,
}

impl Ask {
    unsafe fn new(arabic: bool, scale: f32) -> Ask {
        let label = |text: &str| Panel { shown: 1000.0, ..Panel::new(text, scale) };
        let (yes, no) = if arabic { ("نعم", "لا") } else { ("Yes", "No") };
        Ask { yes: label(yes), no: label(no), arabic, time: 0.0, under: None }
    }

    /// Size of a button: it pops up a little too big and settles, the second one a moment later.
    fn pop(&self, yes: bool) -> f32 {
        let t = ((self.time - if yes { 0.30 } else { 0.40 }) / 0.32).clamp(0.0, 1.0) - 1.0;
        1.0 + 2.7 * t * t * t + 1.7 * t * t
    }
}

/// Middle of a button, measured from the middle of the bar.
fn ask_x(yes: bool, arabic: bool) -> f32 {
    let side = (ASK_W + ASK_GAP) / 2.0;
    if yes == arabic { side } else { -side }
}

/// The button at a place: `x` from the middle of the bar, `up` from its lower edge.
fn ask_button(x: f32, up: f32, arabic: bool) -> Option<bool> {
    let row = (up - ASK_H / 2.0 - 2.0).abs() <= 17.0;
    [true, false].into_iter().find(|yes| row && (x - ask_x(*yes, arabic)).abs() <= ASK_W / 2.0)
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mood {
    Idle,
    Listening,
    Hearing,
    Working,
    Acting,
    Speaking,
}

/// Everything that is blended smoothly when the mood changes.
#[derive(Clone, Copy)]
struct Look {
    tint: [f32; 3],
    height: f32,
    speed: f32,
    /// How much of each shape is seen, 0 to 1. The wave takes what is left.
    bars: f32,
    dots: f32,
    /// The light that runs along the dots.
    run: f32,
}
impl Mood {
    /// Three shapes, to tell them apart without the colour: a wave speaks, bars listen to the user, dots work. While
    /// it thinks they breathe in place; a light runs along them while it moves the mouse or presses keys.
    fn look(self) -> Look {
        let look = |tint, height, speed| Look { tint, height, speed, bars: 0.0, dots: 0.0, run: 0.0 };
        match self {
            Mood::Idle => look([120.0, 140.0, 175.0], 2.0, 0.8),
            Mood::Listening => look([56.0, 189.0, 248.0], 5.0, 1.8),
            Mood::Hearing => Look { bars: 1.0, ..look([52.0, 211.0, 153.0], 0.0, 6.0) },
            Mood::Working => Look { dots: 1.0, ..look([96.0, 150.0, 255.0], 0.0, 4.0) },
            Mood::Acting => Look { dots: 1.0, run: 1.0, ..look([255.0, 165.0, 60.0], 0.0, 7.0) },
            Mood::Speaking => look([192.0, 110.0, 250.0], 18.0, 6.0),
        }
    }
}

const BARS: usize = 11;
const DOTS: usize = 8;

/// Half the height of every bar.
fn bars(phase: f32) -> [f32; BARS] {
    std::array::from_fn(|i| {
        let from_middle = (i as f32 + 0.5) / BARS as f32 * 2.0 - 1.0;
        let swing = ((phase * 1.3 + i as f32 * 1.9).sin() * (phase * 0.7 + i as f32 * 0.8).cos()).abs();
        2.0 + 10.0 * (1.0 - from_middle * from_middle * 0.7) * (0.25 + 0.75 * swing)
    })
}

/// Radius and light (0 to 1) of every dot.
fn dots(phase: f32, run: f32) -> [(f32, f32); DOTS] {
    let head = (phase * 0.16).fract() * 1.5;
    std::array::from_fn(|i| {
        let behind = head - (i as f32 + 0.5) / DOTS as f32;
        let light = if behind >= 0.0 { 1.0 - behind / 0.5 } else { 1.0 + behind / 0.1 }.max(0.0) * run;
        let breath = (0.5 + 0.5 * (phase - i as f32 * 0.7).sin()) * (1.0 - run);
        (1.8 + 1.0 * breath + 2.8 * light, light)
    })
}
impl Look {
    fn toward(self, goal: Look, k: f32) -> Look {
        let mix = |a: f32, b: f32| a + (b - a) * k;
        Look {
            tint: std::array::from_fn(|i| mix(self.tint[i], goal.tint[i])),
            height: mix(self.height, goal.height),
            speed: mix(self.speed, goal.speed),
            bars: mix(self.bars, goal.bars),
            dots: mix(self.dots, goal.dots),
            run: mix(self.run, goal.run),
        }
    }
}
/// Distance from a point to a rounded box centred on (0, 0); negative inside.
fn rounded(x: f32, y: f32, half_w: f32, half_h: f32, r: f32) -> f32 {
    let dx = x.abs() - (half_w - r);
    let dy = y.abs() - (half_h - r);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
}

/// Share of the pixel covered by the white pointer of the app icon.
fn pointer(x: f32, y: f32, scale: f32) -> f32 {
    let mut hits = 0;
    for i in 0..16 {
        let sub = |n: i32| ((n as f32 + 0.5) / 4.0 - 0.5) / scale;
        // Same shape as the window icon, which is drawn on a 64 pixel grid
        let dx = (x + sub(i % 4)) * 64.0 / 28.0 + 12.0;
        let dy = (y + sub(i / 4)) * 64.0 / 28.0 + 18.0;
        hits += (dx >= 0.0 && dy >= dx && dy + dx / 2.0 <= 36.0) as i32;
    }
    hits as f32 / 16.0
}

/// Height of one wave layer at `x`, which runs from -1 to 1 across the wave.
fn wave(x: f32, phase: f32, layer: f32, height: f32) -> f32 {
    let envelope = (1.0 - x * x).max(0.0).powf(1.5);
    let swing = (x * 5.0 + phase + layer * 2.1).sin() * 0.6 + (x * 9.0 - phase * 1.3 + layer).sin() * 0.4;
    envelope * (1.5 + height * (0.6 + 0.4 * swing))
}

/// One frame as premultiplied BGRA. `active` shows the stop square, otherwise a microphone.
///
/// `ask`: the panel is a question with two buttons under it.
/// `open` goes from 0 (small bar) to 1 (unfolded to show the whole reply). `writing`: the line to write in is open.
fn render(scale: f32, phase: f32, look: &Look, active: bool, writing: bool, panel: Option<&Panel>, ask: Option<&Ask>, open: f32) -> (i32, i32, Vec<u8>) {
    let (mut body_w, mut body_h) = (BODY_W, BODY_H);
    if let Some(p) = panel {
        let full_w = (p.w as f32 / scale + 36.0).max(BODY_W + 40.0);
        body_w += (full_w - BODY_W) * open;
        body_h += (p.h as f32 / scale + 14.0) * open;
        if ask.is_some() {
            body_h += ASK_H * open;
        }
    }
    // An even width keeps the bar centred while it grows
    let w = ((body_w + 2.0 * MARGIN) * scale / 2.0).round() as i32 * 2;
    let h = ((body_h + 2.0 * MARGIN) * scale).round() as i32;
    let (full_w, full_h) = (w as f32 / scale, h as f32 / scale);
    let text_x = panel.map_or(0, |p| (w - p.w) / 2);
    let text_y = ((MARGIN + BODY_H + 1.0) * scale).round() as i32;
    let text_alpha = ((open - 0.55) / 0.45).clamp(0.0, 1.0);
    let icon_x = ICON_IN - body_w / 2.0;
    let button_x = body_w / 2.0 - BUTTON_IN;
    let keys_x = body_w / 2.0 - KEYS_IN;
    // Between the icon and the two buttons
    let (from, to) = (icon_x + 22.0, keys_x - 18.0);
    let (mid, half) = ((from + to) / 2.0, (to - from) / 2.0);
    let (bars, dots) = (bars(phase), dots(phase, look.run));
    let still = (1.0 - look.bars - look.dots).clamp(0.0, 1.0);
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for iy in 0..h {
        for ix in 0..w {
            let x = (ix as f32 + 0.5) / scale - full_w / 2.0;
            let from_middle = (iy as f32 + 0.5) / scale - full_h / 2.0;
            let cover = |d: f32| (0.5 - d * scale).clamp(0.0, 1.0);
            let d = rounded(x, from_middle, body_w / 2.0, body_h / 2.0, 11.0);
            // Icon, wave and button stay in the first row
            let y = (iy as f32 + 0.5) / scale - MARGIN - BODY_H / 2.0;
            let fade = (1.0 - d.max(0.0) / (MARGIN - 1.0)).max(0.0);
            // Layers from back to front, starting with the shadow
            let mut rgb = [0.0f32; 3];
            let mut a = 0.28 * fade * fade;
            let mut over = |color: [f32; 3], alpha: f32| {
                let out = alpha + a * (1.0 - alpha);
                if out > 0.0 {
                    rgb = std::array::from_fn(|c| (color[c] * alpha + rgb[c] * a * (1.0 - alpha)) / out);
                }
                a = out;
            };
            let down = (from_middle / body_h + 0.5).clamp(0.0, 1.0);
            over([38.0 - 16.0 * down, 56.0 - 22.0 * down, 98.0 - 34.0 * down], cover(d));
            over([110.0, 135.0, 190.0], cover((d + 0.7).abs() - 0.5) * 0.35);
            if let Some(q) = ask {
                // An amber edge that breathes: something waits for the user
                let glow = (0.65 + 0.35 * (q.time * 3.5).sin()) * open;
                over([255.0, 176.0, 64.0], cover((d + 0.9).abs() - 0.9) * glow);
                let up = body_h / 2.0 - from_middle;
                for yes in [true, false] {
                    let size = q.pop(yes);
                    if size <= 0.02 || text_alpha <= 0.0 {
                        continue;
                    }
                    let (bx, by) = (x - ask_x(yes, q.arabic), ASK_H / 2.0 + 2.0 - up);
                    let inside = cover(rounded(bx / size, by / size, ASK_W / 2.0, 17.0, 10.0) * size) * text_alpha;
                    if inside > 0.0 {
                        let color = if yes { [46.0, 111.0, 236.0] } else { [58.0, 72.0, 108.0] };
                        let lit = if q.under == Some(yes) { 28.0 } else { 0.0 };
                        over(color.map(|c: f32| c + lit), inside);
                        let label = if yes { &q.yes } else { &q.no };
                        let at = |v: f32, whole: i32| (v / size * scale + whole as f32 / 2.0 + 0.25).floor() as i32; // never just between two pixels
                        over([255.0; 3], label.at(at(bx, label.w), at(by, label.h)).0 * inside);
                    }
                }
            }

            let (px_x, px_y) = (x - icon_x, y);
            let shade = (px_y / 28.0 + 0.5).clamp(0.0, 1.0);
            let icon = cover(rounded(px_x, px_y, 14.0, 14.0, 6.0));
            if icon > 0.0 {
                over([70.0 - 20.0 * shade, 165.0 - 75.0 * shade, 250.0], icon);
                over([255.0; 3], pointer(px_x, px_y, scale) * icon);
            }

            let wx = (x - mid) / half;
            // One bar or dot every so many units; the pixel only has to look at the nearest
            let nearest = |n: usize| {
                let i = (((wx + 1.0) / 2.0 * n as f32) as usize).min(n - 1);
                (i, x - mid - ((i as f32 + 0.5) / n as f32 * 2.0 - 1.0) * half)
            };
            if wx.abs() < 1.0 && look.bars > 0.01 {
                let (i, off) = nearest(BARS);
                over(look.tint, cover(rounded(off, y, 1.7, bars[i].max(1.8), 1.7)) * look.bars);
            }
            if wx.abs() < 1.0 && look.dots > 0.01 {
                let (i, off) = nearest(DOTS);
                let (r, light) = dots[i];
                let color = std::array::from_fn(|c| look.tint[c] + (255.0 - look.tint[c]) * light * light * 0.7);
                over(color, cover(off.hypot(y) - r) * (0.6 + 0.4 * light) * look.dots);
            }
            // Three layers rising from one baseline: two tinted, the front one white
            if wx.abs() < 1.0 && still > 0.01 {
                let white = [255.0; 3];
                for (layer, color, alpha, part) in
                    [(0.0, look.tint, 0.45, 1.0), (1.0, look.tint, 0.85, 0.8), (2.0, white, 0.95, 0.55)]
                {
                    let top = 11.0 - wave(wx, phase, layer, look.height * part);
                    over(color, cover(top - y) * cover(y - 11.0) * alpha * still);
                }
            }

            // A small keyboard, quiet next to the round button
            let kx = x - keys_x;
            if kx.abs() < 15.0 && y.abs() < 13.0 {
                if writing {
                    over([90.0, 140.0, 230.0], cover(rounded(kx, y, 14.0, 12.0, 5.0)));
                }
                let frame = rounded(kx, y, 10.0, 7.0, 2.6).abs() - 0.7;
                let key = |at: f32| rounded(kx - at, y + 2.3, 1.0, 1.0, 0.5);
                let keys = key(-5.0).min(key(-1.7)).min(key(1.7)).min(key(5.0)).min(rounded(kx, y - 2.4, 4.0, 0.9, 0.6));
                over(if writing { [255.0; 3] } else { [185.0, 203.0, 238.0] }, cover(frame.min(keys)));
            }

            let bx = x - button_x;
            let button = cover(bx.hypot(y) - 15.0);
            if button > 0.0 {
                let navy = [24.0, 34.0, 62.0];
                over([255.0; 3], button);
                if active {
                    over(navy, cover(rounded(bx, y, 3.8, 3.8, 1.2)));
                } else {
                    let head = rounded(bx, y + 2.0, 2.6, 5.0, 2.6);
                    let arc = ((bx.hypot(y) - 5.4).abs() - 0.7).max(-y);
                    let stem = rounded(bx, y - 7.0, 0.7, 1.6, 0.5);
                    over(navy, cover(head.min(arc).min(stem)));
                }
            }
            if let (Some(p), true) = (panel, text_alpha > 0.0) {
                let (m, fresh) = p.at(ix - text_x, iy - text_y);
                if m > 0.0 {
                    let color = std::array::from_fn(|c| 255.0 + (look.tint[c] - 255.0) * fresh);
                    over(color, m * text_alpha * cover(d));
                }
            }
            for c in [2, 1, 0] {
                px.push((rgb[c] * a).round().clamp(0.0, 255.0) as u8);
            }
            px.push((a * 255.0).round() as u8);
        }
    }
    (w, h, px)
}

pub(crate) fn bitmap_info(w: i32, h: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    }
}

unsafe fn paint(hwnd: HWND, w: i32, h: i32, px: &[u8], opacity: f32) {
    // Grow around the same middle; downwards from the top half of the screen, else upwards
    let mut r = RECT::default();
    let _ = GetWindowRect(hwnd, &mut r);
    let (old_w, old_h) = (r.right - r.left, r.bottom - r.top);
    let upwards = r.top > GetSystemMetrics(SM_CYSCREEN) / 2;
    let at = POINT {
        x: r.left + (old_w - w) / 2,
        y: if upwards { r.top + old_h - h } else { r.top },
    };
    let dc = CreateCompatibleDC(None);
    let info = bitmap_info(w, h);
    let mut bits = std::ptr::null_mut();
    if let Ok(bmp) = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
        if !bits.is_null() {
            std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
            let old = SelectObject(dc, HGDIOBJ(bmp.0));
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: (opacity.clamp(0.0, 1.0) * 255.0) as u8,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            let (size, origin) = (SIZE { cx: w, cy: h }, POINT::default());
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
            SelectObject(dc, old);
        }
        let _ = DeleteObject(HGDIOBJ(bmp.0));
    }
    let _ = DeleteDC(dc);
}

// Drag in progress: where the mouse grabbed the capsule, and whether it has moved since
static GRAB_X: AtomicI32 = AtomicI32::new(i32::MIN);
static GRAB_Y: AtomicI32 = AtomicI32::new(0);
static MOVED: AtomicBool = AtomicBool::new(false);
static BUTTON_PRESSED: AtomicBool = AtomicBool::new(false);

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static VISIBLE: AtomicBool = AtomicBool::new(false);
static AGENT_INPUTS: AtomicI32 = AtomicI32::new(0);
/// The last key or click of the agent. Between two of them the bar does not change its shape.
static LAST_INPUT: Mutex<Option<Instant>> = Mutex::new(None);

fn acting() -> bool {
    AGENT_INPUTS.load(Ordering::SeqCst) > 0 || LAST_INPUT.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_millis(900))
}

/// While this is held, clicks go through the bar to whatever is underneath.
pub struct PassThrough;

/// Called around the agent's own mouse and keyboard input, so it can never press the bar.
pub fn pass_through() -> PassThrough {
    if AGENT_INPUTS.fetch_add(1, Ordering::SeqCst) == 0 && VISIBLE.load(Ordering::Relaxed) {
        unsafe { set_click_through(HWND(WINDOW.load(Ordering::Relaxed) as *mut _), true) };
    }
    PassThrough
}

impl Drop for PassThrough {
    fn drop(&mut self) {
        *LAST_INPUT.lock().unwrap() = Some(Instant::now());
        // The bar's own thread makes it clickable again
        AGENT_INPUTS.fetch_sub(1, Ordering::SeqCst);
    }
}

unsafe fn set_click_through(hwnd: HWND, on: bool) {
    let cur = GetWindowLongW(hwnd, GWL_EXSTYLE);
    let bit = WS_EX_TRANSPARENT.0 as i32;
    let new = if on { cur | bit } else { cur & !bit };
    if new != cur {
        SetWindowLongW(hwnd, GWL_EXSTYLE, new);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Where this message happened inside the bar; can be negative while dragging
    let (at_x, at_y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    let mut r = RECT::default();
    match msg {
        WM_LBUTTONDOWN => {
            GRAB_X.store(at_x, Ordering::Relaxed);
            GRAB_Y.store(at_y, Ordering::Relaxed);
            MOVED.store(false, Ordering::Relaxed);
            SetCapture(hwnd);
        }
        WM_MOUSEMOVE if GRAB_X.load(Ordering::Relaxed) != i32::MIN && wp.0 & 1 != 0 => {
            let _ = GetWindowRect(hwnd, &mut r);
            let dx = at_x - GRAB_X.load(Ordering::Relaxed);
            let dy = at_y - GRAB_Y.load(Ordering::Relaxed);
            // A shaky click is still a click
            if MOVED.load(Ordering::Relaxed) || dx.abs() + dy.abs() > 6 {
                MOVED.store(true, Ordering::Relaxed);
                let flags = SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER;
                let _ = SetWindowPos(hwnd, None, r.left + dx, r.top + dy, 0, 0, flags);
            }
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let grab = GRAB_X.swap(i32::MIN, Ordering::Relaxed);
            if grab != i32::MIN && !MOVED.load(Ordering::Relaxed) {
                let _ = GetWindowRect(hwnd, &mut r);
                let scale = GetDpiForSystem() as f32 / 96.0;
                let from_right = (r.right - r.left - grab) as f32 / scale - MARGIN;
                if ASKING.load(Ordering::Relaxed) {
                    let up = (r.bottom - r.top - GRAB_Y.load(Ordering::Relaxed)) as f32 / scale - MARGIN;
                    let x = (grab as f32 - (r.right - r.left) as f32 / 2.0) / scale;
                    if let Some(yes) = ask_button(x, up, !crate::say::english()) {
                        ANSWER.store(if yes { 1 } else { 2 }, Ordering::Relaxed);
                    }
                    // Just beside a button: nothing, and above all not the window of the app
                    if GRAB_Y.load(Ordering::Relaxed) as f32 / scale > MARGIN + BODY_H {
                        return LRESULT(0);
                    }
                }
                let dy = GRAB_Y.load(Ordering::Relaxed) as f32 / scale - MARGIN - BODY_H / 2.0;
                if (from_right - BUTTON_IN).hypot(dy) <= 15.5 {
                    BUTTON_PRESSED.store(true, Ordering::Relaxed);
                } else if (from_right - KEYS_IN).abs() <= 15.5 && dy.abs() <= BODY_H / 2.0 {
                    crate::ask_bar::toggle();
                } else {
                    appwin::show();
                }
            }
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

/// The round button: stops whatever is going on, or starts listening when nothing is.
fn press_button(rt: &tokio::runtime::Handle, port: u16, busy: bool, listening: bool) {
    let (path, body) = if busy {
        ("stop", serde_json::json!({}))
    } else {
        ("voice/always-listen", serde_json::json!({ "enabled": !listening }))
    };
    tell(rt, port, path, body, 0);
}

fn tell(rt: &tokio::runtime::Handle, port: u16, path: &'static str, body: serde_json::Value, after_ms: u64) {
    rt.spawn(async move {
        tokio::time::sleep(Duration::from_millis(after_ms)).await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap_or_default();
        let _ = client.post(format!("http://127.0.0.1:{port}/api/{path}")).json(&body).send().await;
    });
}

pub fn start(state: Arc<AppState>) {
    let rt = tokio::runtime::Handle::current();
    std::thread::Builder::new()
        .name("skyrust-orb".to_string())
        .spawn(move || unsafe { run(state, rt) })
        .ok();
}

unsafe fn run(state: Arc<AppState>, rt: tokio::runtime::Handle) {
    SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let instance = GetModuleHandleW(None).unwrap_or_default();
    let class = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: instance.into(),
        hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
        lpszClassName: w!("SkyRustOrb"),
        ..Default::default()
    };
    RegisterClassW(&class);
    let scale = GetDpiForSystem() as f32 / 96.0;
    let (w, h, _) = render(scale, 0.0, &Mood::Idle.look(), false, false, None, None, 0.0);
    let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;
    let hwnd = match CreateWindowExW(
        style,
        w!("SkyRustOrb"),
        w!("SkyRustOrb"),
        WS_POPUP,
        0,
        0,
        w,
        h,
        None,
        None,
        instance,
        None,
    ) {
        Ok(hwnd) => hwnd,
        Err(e) => {
            tracing::warn!("floating indicator failed: {e}");
            return;
        }
    };
    WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);
    crate::ask_bar::create(instance.into(), scale);
    // Screenshots must not show the bar to the model; the variable is only for checking its look
        if std::env::var_os("SKYRUST_SHOW_BAR_IN_CAPTURE").is_none() {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        }
    // Top centre of the screen
    let mut area = RECT::default();
    let _ = SystemParametersInfoW(
        SPI_GETWORKAREA,
        0,
        Some(&mut area as *mut RECT as *mut _),
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
    );
    let (x, y) = ((area.left + area.right - w) / 2, area.top);
    let mut screen = crate::screen::screen_size();
    let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);

    let speaking = state.tts.speaking_flag();
    let mut look = Mood::Idle.look();
    let (mut phase, mut opacity) = (0.0f32, 0.0f32);
    let mut last = Instant::now();
    let mut panel: Option<Panel> = None;
    let mut shown_text = String::new();
    let mut open = 0.0f32;
    let mut keep_until = Instant::now();
    let mut raised = Instant::now();
    let mut warned = 0isize;
    let mut ask: Option<Ask> = None;
    // The question on show, and whether it was answered here already
    let (mut asked, mut answered) = (String::new(), false);
    loop {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let dt = last.elapsed().as_secs_f32().min(0.1);
        last = Instant::now();
        // The user changed the resolution: back to the top centre
        let now = crate::screen::screen_size();
        if now != screen {
            screen = now;
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut area as *mut RECT as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
            let x = (area.left + area.right - w) / 2;
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, area.top, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        }
        // The line to write in takes the front from a full-screen game, and the bar was gone with it
        // Before paying, deleting or sending it comes out by itself, also beside the open window of the app
        let question = crate::agent::danger_question().filter(|_| is_enabled()).map(|(ar, en)| crate::say::t(&ar, &en).to_string());
        if question.is_none() {
            (asked, answered) = (String::new(), false);
        }
        let asks = question.is_some() && !answered;
        let want = is_enabled() && (asks || appwin::bar_wanted() || crate::ask_bar::is_open());
        crate::ask_bar::follow(hwnd, want);
        if let Some(text) = crate::ask_bar::take_sent() {
            // The program from before gets the keyboard back first: the command is about that one
            tell(&rt, state.config.web_port, "command", serde_json::json!({ "text": text }), 150);
        }
        if want && raised.elapsed() >= Duration::from_millis(400) {
            raised = Instant::now();
            // Full-screen games put themselves above everything when they start: go back on top
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            // Exclusive full screen draws past Windows: nothing can be shown over it
            let game = appwin::full_screen_in_front().unwrap_or(0);
            let past = game != 0 && SHQueryUserNotificationState().is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN);
            if past && crate::borderless::can_help(game) {
                let st = state.clone();
                let rt = rt.clone();
                std::thread::spawn(move || {
                    use crate::borderless::Done;
                    let say = match crate::borderless::help(game) {
                        Done::Borderless => "🎮 خليت ماينكرافت على الشاشة كاملة بدون حدود، عشان يطلع الشريط فوقها. F11 ترجعها نافذة عادية.",
                        Done::Window => "🎮 رجعت ماينكرافت نافذة عادية.",
                        Done::Failed => "ما قدرت أحول ماينكرافت لشاشة كاملة بدون حدود، فالشريط ما يطلع فوقها وهي بملء الشاشة.",
                    };
                    rt.spawn(async move { st.push_log("info", say).await });
                });
            } else if past && game != warned {
                warned = game;
                let st = state.clone();
                rt.spawn(async move {
                    st.push_log("warn", "اللعبة تشتغل بملء شاشة حصري، وويندوز ما يسمح لأي شريط يظهر فوقها. خلها من إعدادات اللعبة Borderless أو Windowed Fullscreen.").await;
                });
            }
        }
        if !want && opacity <= 0.0 {
            if VISIBLE.swap(false, Ordering::Relaxed) {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            panel = None;
            open = 0.0;
            std::thread::sleep(Duration::from_millis(150));
            continue;
        }
        let on = |f: &AtomicBool| f.load(Ordering::Relaxed);
        let working = on(&state.running_flag);
        let mood = if on(&state.vad_hearing_flag) || on(&state.recording_flag) {
            Mood::Hearing
        } else if on(&speaking) {
            Mood::Speaking
        } else if working {
            if acting() { Mood::Acting } else { Mood::Working }
        } else if on(&state.always_listen_flag) {
            Mood::Listening
        } else {
            Mood::Idle
        };
        let busy = working || on(&speaking);
        let listening = on(&state.always_listen_flag);
        if BUTTON_PRESSED.swap(false, Ordering::Relaxed) {
            press_button(&rt, state.config.web_port, busy, listening);
        }
        set_click_through(hwnd, AGENT_INPUTS.load(Ordering::SeqCst) > 0);
        if let Some(text) = question.as_ref().filter(|q| **q != asked) {
            (asked, answered) = (text.clone(), false);
            ANSWER.store(0, Ordering::Relaxed);
            panel = Some(Panel::new(&crate::gui::clean(text), scale));
            ask = Some(Ask::new(!crate::say::english(), scale));
            shown_text = String::new();
            open = 0.0;
        }
        let pressed = ANSWER.swap(0, Ordering::Relaxed);
        if pressed != 0 && asks {
            answered = true;
            let text = if pressed == 1 { "yes" } else { "no" };
            tell(&rt, state.config.web_port, "command", serde_json::json!({ "text": text }), 0);
        }
        let asks = question.is_some() && !answered;
        if ask.is_some() {
            keep_until = Instant::now() + if asks { Duration::from_secs(1) } else { Duration::ZERO };
        }
        let mut reply = REPLY.lock().unwrap().take();
        if asks {
            reply = None;
        } else if reply.is_some() {
            ask = None;
        }
        if let Some((text, ms)) = reply {
            let mut new = Panel::new(&text, scale);
            // The same reply, a little longer: what is visible stays visible
            if let Some(old) = panel.as_ref().filter(|_| !shown_text.is_empty() && text.starts_with(&shown_text)) {
                new.shown = old.shown.min(old.h as f32 / old.line_h as f32);
                new.lines_per_sec = new.lines_per_sec.max(4.0);
            }
            shown_text = text;
            panel = Some(new);
            keep_until = Instant::now() + Duration::from_millis(ms);
        }
        if on(&speaking) {
            // Stay readable until the voice has finished
            keep_until = keep_until.max(Instant::now() + Duration::from_millis(1500));
        }
        let goal = if panel.is_some() && Instant::now() < keep_until { 1.0 } else { 0.0 };
        open += (goal - open) * (dt * 10.0).min(1.0);
        if (goal - open).abs() < 0.004 {
            open = goal;
        }
        if open == 0.0 && goal == 0.0 {
            panel = None;
            ask = None;
        }
        ASKING.store(asks && open > 0.9, Ordering::Relaxed);
        if let Some(q) = ask.as_mut() {
            q.time += dt;
            let (mut at, mut r) = (POINT::default(), RECT::default());
            let there = GetCursorPos(&mut at).is_ok() && GetWindowRect(hwnd, &mut r).is_ok();
            let x = (at.x as f32 - (r.left + r.right) as f32 / 2.0) / scale;
            q.under = if there { ask_button(x, (r.bottom - at.y) as f32 / scale - MARGIN, q.arabic) } else { None };
        }
        if let Some(p) = panel.as_mut().filter(|_| open > 0.6) {
            p.shown += dt * p.lines_per_sec;
        }
        opacity = (opacity + if want { dt * 5.0 } else { -dt * 7.0 }).clamp(0.0, 1.0);
        look = look.toward(mood.look(), (dt * 7.0).min(1.0));
        phase += dt * look.speed;
        let writing = crate::ask_bar::is_open();
        let (w, h, px) = render(scale, phase, &look, busy || listening, writing, panel.as_ref(), ask.as_ref(), open);
        paint(hwnd, w, h, &px, opacity);
        if !VISIBLE.swap(true, Ordering::Relaxed) {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        let calm = matches!(mood, Mood::Idle | Mood::Listening) && opacity >= 1.0 && panel.is_none();
        // Written letters should not wait for the next frame
        std::thread::sleep(Duration::from_millis(if writing { 15 } else if calm { 50 } else { 25 }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_is_revealed_in_reading_order() {
        for (i, text) in [
            "لقيت الملف وفتحته لك، وهذا رد أطول شوي عشان نشوف كيف ينزل على سطرين داخل الشريط.",
            "Opened the folder V.",
        ]
        .into_iter()
        .enumerate()
        {
            let mut p = unsafe { Panel::new(text, 1.0) };
            let ink = |p: &Panel, x0: i32, x1: i32| -> f32 {
                (0..p.line_h).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| p.at(x, y).0).sum()
            };
            assert!(p.w <= TEXT_W as i32 && p.mask.iter().any(|m| *m > 200));
            assert_eq!(ink(&p, 0, p.w), 0.0, "nothing before the animation starts");
            p.shown = 0.5;
            let (left, right) = (ink(&p, 0, p.w / 3), ink(&p, p.w * 2 / 3, p.w));
            assert!(if p.rtl { right > left } else { left > right }, "{text}");
            for (n, shown) in [0.6, 1.4, 9.0].into_iter().enumerate() {
                p.shown = shown;
                let (w, h, px) = render(1.0, 1.7, &Mood::Speaking.look(), true, false, Some(&p), None, 1.0);
                assert!(h > p.h + BODY_H as i32 && w % 2 == 0);
                dump(&format!("reply{i}{n}"), w, h, &px);
            }
        }
    }

    #[test]
    fn a_question_has_two_buttons() {
        for arabic in [true, false] {
            // Yes where reading begins, and nothing between them or above
            assert_eq!(ask_button(ask_x(true, arabic), 26.0, arabic), Some(true));
            assert_eq!(ask_button(ask_x(false, arabic), 26.0, arabic), Some(false));
            assert_eq!(ask_x(true, arabic) > 0.0, arabic);
            assert!(ask_button(0.0, 26.0, arabic).is_none() && ask_button(ask_x(true, arabic), 60.0, arabic).is_none());
            let text = if arabic { "هذا حذف: «Delete picture» في «Paint shop». تبيني أكمل؟" } else { "This deletes: \"Delete picture\" in \"Paint shop\". Shall I do it?" };
            let (mut p, mut q) = unsafe { (Panel::new(text, 2.0), Ask::new(arabic, 2.0)) };
            for (n, (time, open)) in [(0.1, 0.3), (0.42, 0.9), (0.55, 0.98), (1.6, 1.0)].into_iter().enumerate() {
                (p.shown, q.time, q.under) = (time * 3.0, time, (n == 3).then_some(true));
                let (w, h, px) = render(2.0, 1.7, &Mood::Working.look(), true, false, Some(&p), Some(&q), open);
                assert!(px.chunks_exact(4).all(|p| p[..3].iter().all(|c| *c <= p[3])));
                dump(&format!("ask{}{n}", if arabic { "ar" } else { "en" }), w, h, &px);
            }
            assert!(q.pop(true) > 0.99 && Ask { time: 0.0, ..q }.pop(true).abs() < 0.01);
        }
    }

    fn dump(name: &str, w: i32, h: i32, px: &[u8]) {
        if let Ok(dir) = std::env::var("SKYRUST_ORB_DUMP") {
            let img = image::RgbImage::from_fn(w as u32, h as u32, |x, y| {
                let p = &px[((y as i32 * w + x as i32) * 4) as usize..];
                let under = (255 - p[3] as u32) * 120 / 255;
                image::Rgb([2, 1, 0].map(|c: usize| (p[c] as u32 + under).min(255) as u8))
            });
            img.save(format!("{dir}/{name}.png")).unwrap();
        }
    }

    #[test]
    fn work_and_talk_have_their_own_shapes() {
        let shape = |m: Mood| (m.look().bars, m.look().dots, m.look().run);
        let all = [Mood::Speaking, Mood::Hearing, Mood::Working, Mood::Acting].map(shape);
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| a != b));
        }
        // The light really goes from the first dot to the last
        let brightest = |phase: f32| (0..DOTS).max_by(|a, b| dots(phase, 1.0)[*a].1.total_cmp(&dots(phase, 1.0)[*b].1)).unwrap();
        assert!(brightest(0.4) < brightest(2.0) && brightest(2.0) < brightest(3.9));
        for step in 0..60 {
            assert!(bars(step as f32 * 0.3).iter().all(|h| (2.0..=12.0).contains(h)));
        }
    }

    #[test]
    fn bar_is_drawn_with_soft_edges() {
        for (i, mood) in [Mood::Idle, Mood::Listening, Mood::Hearing, Mood::Working, Mood::Acting, Mood::Speaking]
            .into_iter()
            .enumerate()
        {
            let (w, h, px) = render(2.0, 3.7, &mood.look(), mood != Mood::Idle, mood == Mood::Listening, None, None, 0.0);
            assert_eq!(px.len(), (w * h * 4) as usize);
            assert!(px[3] < 6, "corner must be transparent");
            let mid = ((h / 2 * w + w / 2 + 8) * 4) as usize;
            assert!(px[mid + 3] > 200, "body must be solid");
            // Premultiplied: a color can never exceed its alpha
            assert!(px.chunks_exact(4).all(|p| p[..3].iter().all(|c| *c <= p[3])));
            dump(&format!("orb{i}"), w, h, &px);
        }
    }
}
