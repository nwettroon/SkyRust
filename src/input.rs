use crate::cursor::AiCursorHud;
use crate::ollama::Urgency;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorSpeed {
    Slow,
    #[default]
    Normal,
    Fast,
    Turbo,
}

impl CursorSpeed {
    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "slow" => CursorSpeed::Slow,
            "fast" => CursorSpeed::Fast,
            "turbo" => CursorSpeed::Turbo,
            _ => CursorSpeed::Normal,
        }
    }

    pub fn multiplier(self) -> f32 {
        match self {
            CursorSpeed::Slow => 1.45,
            CursorSpeed::Normal => 1.0,
            CursorSpeed::Fast => 0.65,
            CursorSpeed::Turbo => 0.38,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MotionProfile {
    pub is_game: bool,
    pub urgency: Urgency,
    pub speed: CursorSpeed,
    pub is_precision: bool,
}

/// Fitts's-Law adaptive duration scaling based on distance, mode, urgency, precision, and user speed.
pub fn compute_move_duration_ms(dist_norm: f32, profile: MotionProfile) -> u64 {
    let base = 95.0 + 105.0 * (1.0 + dist_norm.max(0.0) / 100.0).ln();
    let mode_mul = if profile.is_game { 0.55 } else { 1.0 };
    let urgency_mul = match profile.urgency {
        Urgency::Urgent => 0.55,
        Urgency::Normal => 1.0,
        Urgency::Careful => 1.45,
    };
    let precision_mul = if profile.is_precision { 1.25 } else { 1.0 };
    let total = base * mode_mul * urgency_mul * precision_mul * profile.speed.multiplier();
    (total.round() as u64).clamp(45, 750)
}

/// Smooth Cubic-Bezier trajectory with quintic smooth-step easing (zero overshoot, exact endpoint).
pub fn generate_bezier_path(x0: i32, y0: i32, x1: i32, y1: i32, steps: usize) -> Vec<(i32, i32)> {
    let steps = steps.max(1);
    let dx = (x1 - x0) as f32;
    let dy = (y1 - y0) as f32;
    let dist = (dx * dx + dy * dy).sqrt();

    // Gentle human-like perpendicular arc (~4% of distance on longer moves)
    let (px, py) = if dist > 80.0 {
        let arc = (dist * 0.045).min(38.0);
        (-dy / dist * arc, dx / dist * arc)
    } else {
        (0.0, 0.0)
    };

    let c1x = x0 as f32 + dx * 0.30 + px * 0.65;
    let c1y = y0 as f32 + dy * 0.30 + py * 0.65;
    let c2x = x0 as f32 + dx * 0.72 + px * 0.35;
    let c2y = y0 as f32 + dy * 0.72 + py * 0.35;

    let mut path = Vec::with_capacity(steps);
    for i in 1..=steps {
        let u = i as f32 / steps as f32;
        // Quintic smooth-step: ultra-smooth acceleration & deceleration
        let t = u * u * u * (u * (u * 6.0 - 15.0) + 10.0);
        let inv = 1.0 - t;
        let x = inv * inv * inv * x0 as f32
            + 3.0 * inv * inv * t * c1x
            + 3.0 * inv * t * t * c2x
            + t * t * t * x1 as f32;
        let y = inv * inv * inv * y0 as f32
            + 3.0 * inv * inv * t * c1y
            + 3.0 * inv * t * t * c2y
            + t * t * t * y1 as f32;
        if i == steps {
            path.push((x1.clamp(0, 1000), y1.clamp(0, 1000)));
        } else {
            path.push((x.round().clamp(0.0, 1000.0) as i32, y.round().clamp(0.0, 1000.0) as i32));
        }
    }
    path
}
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE, MOUSEINPUT,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
    VIRTUAL_KEY, VK_F10, VK_F8, VK_F9,
};

#[derive(PartialEq, Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Click {
        x: i32,
        y: i32,
    },
    DoubleClick {
        x: i32,
        y: i32,
    },
    RightClick {
        x: i32,
        y: i32,
    },
    Move {
        x: i32,
        y: i32,
    },
    MouseMoveRel {
        dx: i32,
        dy: i32,
    },
    Drag {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
    },
    /// Smooth freehand multi-point drag path (ideal for drawing circles/shapes in Paint).
    DragPath {
        points: Vec<[i32; 2]>,
    },
    /// Launches a desktop application directly without guessing/clicking wallpaper icons.
    OpenApp {
        app: String,
    },
    /// Opens an http/https URL directly in the default browser.
    OpenUrl {
        url: String,
    },
    Scroll {
        delta: i32,
        #[serde(default)]
        x: Option<i32>,
        #[serde(default)]
        y: Option<i32>,
    },
    TypeText {
        text: String,
    },
    KeyPress {
        key: String,
    },
    KeyHold {
        key: String,
        ms: u64,
    },
    KeyDown {
        key: String,
    },
    KeyUp {
        key: String,
    },
    Hotkey {
        keys: Vec<String>,
    },
    /// Several keys and a mouse button held together while the camera turns towards x,y.
    Combo {
        #[serde(default = "middle")]
        x: i32,
        #[serde(default = "middle")]
        y: i32,
        #[serde(default)]
        keys: Vec<String>,
        #[serde(default)]
        mouse: String,
        #[serde(default = "moment")]
        ms: u64,
    },
    Wait {
        ms: u64,
    },
}

fn middle() -> i32 {
    500
}

fn moment() -> u64 {
    500
}

/// How far the picture of a first-person game reaches from its middle, as the tangent of the angle:
/// 70 degrees high on a wide screen, as in Minecraft.
pub const REACH: (f32, f32) = (1.245, 0.7);

/// Degrees from the middle of the picture to a place in it (0..1000).
pub fn angle(p: i32, reach: f32) -> f32 {
    ((p - 500) as f32 / 500.0 * reach).atan().to_degrees()
}

/// The place in the picture that lies this many degrees from its middle.
pub fn place(degrees: f32, reach: f32) -> i32 {
    500 + (degrees.clamp(-80.0, 80.0).to_radians().tan() / reach * 500.0).round() as i32
}

/// Mouse travel from straight down to straight up. Measured once per game, see `measure_look`.
static HALF_TURN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(USUAL_HALF_TURN);
const USUAL_HALF_TURN: u32 = 1200;

pub fn set_half_turn(px: u32) {
    HALF_TURN.store(if (400..=5000).contains(&px) { px } else { USUAL_HALF_TURN }, Ordering::Relaxed);
}

fn turn_by(dx: i32, dy: i32) {
    let steps = (dx.abs().max(dy.abs()) / 20).max(1);
    for i in 0..steps {
        let part = |d: i32| d * (i + 1) / steps - d * i / steps;
        send_mouse_flag(MOUSEEVENTF_MOVE.0, part(dx), part(dy), 0);
        thread::sleep(Duration::from_millis(8));
    }
}

/// Turns the camera to the horizon: all the way down, where games stop it, then half way up. Blocking.
pub fn level_camera() {
    let half = HALF_TURN.load(Ordering::Relaxed) as i32;
    turn_by(0, half * 3 / 2);
    thread::sleep(Duration::from_millis(60));
    turn_by(0, -half / 2);
    thread::sleep(Duration::from_millis(80));
}

/// The last step that still changed the picture, once it then stood still for a while. Plain ground
/// at the start does not change either, so waiting begins with the first change.
fn last_change(changes: &[f32]) -> Option<usize> {
    let last = changes.iter().rposition(|c| *c >= 3.0)?;
    (changes.len() - 1 - last >= 6).then_some(last + 1)
}

/// How much mouse travel a half turn takes in this game: from the ground up until the picture stands
/// still, plus the part of a clear sky above that, measured back down from the top. Players set very
/// different sensitivities. Blocking, two to four seconds.
pub fn measure_look(picture: impl Fn() -> Option<Vec<u8>>, stop: &AtomicBool) -> Option<u32> {
    const STEP: i32 = 60;
    let pass = |step: i32, done: &dyn Fn(&[f32]) -> Option<usize>| -> Option<usize> {
        turn_by(0, -step.signum() * 5000);
        thread::sleep(Duration::from_millis(80));
        let mut last = picture()?;
        let mut changes = Vec::new();
        for _ in 0..90 {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            turn_by(0, step);
            thread::sleep(Duration::from_millis(45));
            let now = picture()?;
            changes.push(crate::screen::changed_percent(&last, &now) as f32);
            last = now;
            if let Some(n) = done(&changes) {
                return Some(n);
            }
        }
        None
    };
    let seen = pass(-STEP, &last_change)?;
    let sky = pass(STEP, &|c| c.iter().position(|c| *c >= 3.0))?;
    Some(((seen + sky) as i32 * STEP) as u32).filter(|px| (400..=5000).contains(px))
}

/// True while a game keeps the mouse for looking around: there is no pointer to click with.
pub fn mouse_is_captured() -> bool {
    mouse_captured_now()
}

/// What was pressed since `watch_presses`, so that a repeated command need not be thought through every time.
static DONE: std::sync::Mutex<Option<Vec<Action>>> = std::sync::Mutex::new(None);

pub fn watch_presses() {
    *DONE.lock().unwrap() = Some(Vec::new());
}

pub fn presses_seen() -> Vec<Action> {
    DONE.lock().unwrap().take().unwrap_or_default()
}

fn mouse_captured_now() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorInfo, CURSORINFO};
    let mut info = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
    // 0 = hidden, 1 = showing, 2 = hidden only because of touch input
    unsafe {
        GetCursorInfo(&mut info).is_ok()
            && (info.flags.0 == 0 || (info.flags.0 == 1 && (info.hCursor.is_invalid() || is_blank_cursor(info.hCursor))))
    }
}

/// Older games (Minecraft 1.8) do not hide the pointer but swap it for a fully transparent one.
unsafe fn is_blank_cursor(cursor: windows::Win32::UI::WindowsAndMessaging::HCURSOR) -> bool {
    use windows::Win32::Graphics::Gdi::{DeleteObject, GetBitmapBits, HBITMAP};
    use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, ICONINFO};
    let mut info = ICONINFO::default();
    if GetIconInfo(cursor, &mut info).is_err() {
        return false;
    }
    let bits = |b: HBITMAP| {
        let mut buf = vec![0u8; 65536];
        let n = if b.is_invalid() { 0 } else { GetBitmapBits(b, buf.len() as i32, buf.as_mut_ptr() as *mut _) };
        buf.truncate(n.max(0) as usize);
        buf
    };
    let (mask, color) = (bits(info.hbmMask), bits(info.hbmColor));
    for b in [info.hbmMask, info.hbmColor] {
        if !b.is_invalid() {
            let _ = DeleteObject(b);
        }
    }
    is_blank(&mask, &color)
}

/// The mask lets the screen through everywhere and nothing is drawn over it. Without a colour
/// picture the second half of the mask is what gets drawn.
fn is_blank(mask: &[u8], color: &[u8]) -> bool {
    let (keep, draw) = if color.is_empty() { mask.split_at(mask.len() / 2) } else { (mask, color) };
    !keep.is_empty() && keep.iter().all(|b| *b == 0xFF) && draw.iter().all(|b| *b == 0)
}

impl Action {
        pub fn last_click_norm(&self) -> Option<(i32, i32)> {
        match self {
            Action::Click { x, y }
            | Action::DoubleClick { x, y }
            | Action::RightClick { x, y }
            | Action::Move { x, y } => Some((*x, *y)),
            Action::Drag { x2, y2, .. } => Some((*x2, *y2)),
            Action::DragPath { points } => points.last().map(|p| (p[0], p[1])),
            _ => None,
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Action::Click { x, y } => format!("click({x},{y})"),
            Action::DoubleClick { x, y } => format!("double_click({x},{y})"),
            Action::RightClick { x, y } => format!("right_click({x},{y})"),
            Action::Move { x, y } => format!("move({x},{y})"),
            Action::MouseMoveRel { dx, dy } => format!("mouse_rel({dx},{dy})"),
            Action::Drag { x1, y1, x2, y2 } => format!("drag({x1},{y1}->{x2},{y2})"),
            Action::DragPath { points } => format!("draw_path({}pts)", points.len()),
            Action::OpenApp { app } => format!("open_app({app})"),
            Action::OpenUrl { url } => format!("open_url({url})"),
            Action::Scroll { delta, .. } => format!("scroll({delta})"),
            Action::TypeText { text } => {
                let short: String = text.chars().take(24).collect();
                format!("type(\"{short}\")")
            }
            Action::KeyPress { key } => format!("key({key})"),
            Action::KeyHold { key, ms } => format!("hold({key},{ms}ms)"),
            Action::KeyDown { key } => format!("down({key})"),
            Action::KeyUp { key } => format!("up({key})"),
            Action::Combo { x, y, keys, mouse, ms } => {
                let mut all = keys.join("+");
                if matches!(mouse.as_str(), "left" | "right") {
                    all.push_str(&format!("{}mouse_{mouse}", if all.is_empty() { "" } else { "+" }));
                }
                let turn = if (*x, *y) == (500, 500) { String::new() } else { format!(" look {x},{y}") };
                format!("together({all}{turn} {ms}ms)")
            }
            Action::Hotkey { keys } => format!("hotkey({})", keys.join("+")),
            Action::Wait { ms } => format!("wait({ms}ms)"),
        }
    }
}

pub fn norm_to_abs(n: i32) -> i32 {
    let clamped = n.clamp(0, 1000) as i64;
    ((clamped * 65535) / 1000) as i32
}

/// Maps normalized `(0..=1000, 0..=1000)` coordinates on `mon` into Windows
/// `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` `(0..=65535, 0..=65535)` coordinates
/// spanning the entire multi-monitor virtual desktop `virt`.
pub fn norm_to_virtual_abs_in(xn: i32, yn: i32, mon: [i32; 4], virt: [i32; 4]) -> (i32, i32) {
    let (px, py) = crate::screen::norm_to_px_in(xn, yn, mon);
    let vw = (virt[2] - virt[0] - 1).max(1) as i64;
    let vh = (virt[3] - virt[1] - 1).max(1) as i64;
    let ax = (((px - virt[0]) as i64 * 65535) / vw).clamp(0, 65535) as i32;
    let ay = (((py - virt[1]) as i64 * 65535) / vh).clamp(0, 65535) as i32;
    (ax, ay)
}

/// Maps key names to IBM Set 1 hardware scan codes `(scan_code, is_extended)`
/// so DirectInput / Raw Input games receive key events reliably.
pub fn key_to_scancode(name: &str) -> Option<(u16, bool)> {
    let k = name.trim().to_ascii_lowercase();
    let res = match k.as_str() {
        // Letters
        "a" => (0x1E, false),
        "b" => (0x30, false),
        "c" => (0x2E, false),
        "d" => (0x20, false),
        "e" => (0x12, false),
        "f" => (0x21, false),
        "g" => (0x22, false),
        "h" => (0x23, false),
        "i" => (0x17, false),
        "j" => (0x24, false),
        "k" => (0x25, false),
        "l" => (0x26, false),
        "m" => (0x32, false),
        "n" => (0x31, false),
        "o" => (0x18, false),
        "p" => (0x19, false),
        "q" => (0x10, false),
        "r" => (0x13, false),
        "s" => (0x1F, false),
        "t" => (0x14, false),
        "u" => (0x16, false),
        "v" => (0x2F, false),
        "w" => (0x11, false),
        "x" => (0x2D, false),
        "y" => (0x15, false),
        "z" => (0x2C, false),
        // Numbers
        "1" => (0x02, false),
        "2" => (0x03, false),
        "3" => (0x04, false),
        "4" => (0x05, false),
        "5" => (0x06, false),
        "6" => (0x07, false),
        "7" => (0x08, false),
        "8" => (0x09, false),
        "9" => (0x0A, false),
        "0" => (0x0B, false),
        // Function keys
        "f1" => (0x3B, false),
        "f2" => (0x3C, false),
        "f3" => (0x3D, false),
        "f4" => (0x3E, false),
        "f5" => (0x3F, false),
        "f6" => (0x40, false),
        "f7" => (0x41, false),
        "f8" => (0x42, false),
        "f9" => (0x43, false),
        "f10" => (0x44, false),
        "f11" => (0x57, false),
        "f12" => (0x58, false),
        // Control & editing
        "esc" | "escape" => (0x01, false),
        "enter" | "return" => (0x1C, false),
        "space" | "spacebar" | " " => (0x39, false),
        "tab" => (0x0F, false),
        "backspace" | "bs" => (0x0E, false),
        "capslock" => (0x3A, false),
        // Modifiers
        "shift" | "lshift" => (0x2A, false),
        "rshift" => (0x36, false),
        "ctrl" | "control" | "lctrl" => (0x1D, false),
        "rctrl" => (0x1D, true),
        "alt" | "lalt" => (0x38, false),
        "ralt" => (0x38, true),
        "win" | "lwin" | "super" | "meta" | "windows" => (0x5B, true),
        "rwin" => (0x5C, true),
        // Navigation (extended)
        "up" | "arrowup" => (0x48, true),
        "down" | "arrowdown" => (0x50, true),
        "left" | "arrowleft" => (0x4B, true),
        "right" | "arrowright" => (0x4D, true),
        "home" => (0x47, true),
        "end" => (0x4F, true),
        "pageup" | "pgup" => (0x49, true),
        "pagedown" | "pgdn" => (0x51, true),
        "insert" | "ins" => (0x52, true),
        "delete" | "del" => (0x53, true),
        // Punctuation
        "-" | "minus" => (0x0C, false),
        "=" | "equal" | "equals" => (0x0D, false),
        "[" => (0x1A, false),
        "]" => (0x1B, false),
        ";" => (0x27, false),
        "'" => (0x28, false),
        "`" | "grave" => (0x29, false),
        "\\" => (0x2B, false),
        "," | "comma" => (0x33, false),
        "." | "period" => (0x34, false),
        "/" | "slash" => (0x35, false),
        _ => return None,
    };
    Some(res)
}

pub struct InputController {
    held_keys: HashSet<(u16, bool)>,
    left_held: bool,
    right_held: bool,
    ai_cursor: Option<AiCursorHud>,
    virtual_mode: bool,
    ai_pos_norm: (i32, i32),
}

impl Default for InputController {
    fn default() -> Self {
        Self::new()
    }
}

impl InputController {
    pub fn new() -> Self {
        Self {
            held_keys: HashSet::new(),
            left_held: false,
            right_held: false,
            ai_cursor: None,
            virtual_mode: false,
            ai_pos_norm: (500, 500),
        }
    }

    pub fn with_cursor(ai_cursor: AiCursorHud, virtual_mode: bool) -> Self {
        let pos = ai_cursor.position_norm();
        Self {
            held_keys: HashSet::new(),
            left_held: false,
            right_held: false,
            ai_cursor: Some(ai_cursor),
            virtual_mode,
            ai_pos_norm: pos,
        }
    }

    pub fn set_virtual_mode(&mut self, virtual_mode: bool) {
        self.virtual_mode = virtual_mode;
    }

    fn current_origin_norm(&self) -> (i32, i32) {
        if self.virtual_mode {
            if let Some(c) = &self.ai_cursor {
                return c.position_norm();
            }
            return self.ai_pos_norm;
        }
        let (cx, cy) = crate::screen::cursor_pos();
        crate::screen::px_to_norm(cx, cy)
    }

    /// Smoothly glides the active cursor (glowing AI second cursor OR real OS mouse)
    /// along an eased Cubic-Bezier curve at ~120 Hz.
    pub fn smooth_move(
        &mut self,
        tx: i32,
        ty: i32,
        profile: MotionProfile,
        stop_flag: &AtomicBool,
    ) {
        let tx = tx.clamp(0, 1000);
        let ty = ty.clamp(0, 1000);
        let (ox, oy) = self.current_origin_norm();
        let dx = (tx - ox) as f32;
        let dy = (ty - oy) as f32;
        let dist = (dx * dx + dy * dy).sqrt();
        if dist < 2.0 {
            self.ai_pos_norm = (tx, ty);
            if self.virtual_mode {
                if let Some(c) = &self.ai_cursor {
                    c.move_to_norm(tx, ty);
                }
            }
            return;
        }

        let duration_ms = compute_move_duration_ms(dist, profile);
        let steps = (duration_ms / 8).clamp(5, 80) as usize;
        let step_delay = Duration::from_micros(((duration_ms * 1000) / steps as u64).max(4000));
        let path = generate_bezier_path(ox, oy, tx, ty, steps);

        for (px, py) in path {
            if stop_flag.load(Ordering::Relaxed) {
                break;
            }
            if self.virtual_mode {
                if let Some(c) = &self.ai_cursor {
                    c.move_to_norm(px, py);
                }
            } else {
                send_mouse_abs(px, py, 0);
            }
            self.ai_pos_norm = (px, py);
            thread::sleep(step_delay);
        }
    }

    /// In virtual cursor mode, briefly snaps the OS pointer to perform the click and
    /// immediately returns the user's real mouse to its exact previous spot.
    fn with_virtual_click(&self, tx: i32, ty: i32, click_fn: impl FnOnce()) {
        if self.virtual_mode {
            if let Some(c) = &self.ai_cursor {
                c.flash_click();
            }
            let home = crate::screen::cursor_pos();
            send_mouse_abs(tx, ty, 0);
            thread::sleep(Duration::from_millis(22));
            click_fn();
            thread::sleep(Duration::from_millis(25));
            put_back(home);
        } else {
            click_fn();
        }
    }

    pub fn release_all_keys(&mut self) {
        let keys: Vec<(u16, bool)> = self.held_keys.drain().collect();
        for (sc, ext) in keys {
            send_scancode(sc, ext, true);
        }
        if self.left_held {
            send_mouse_flag(MOUSEEVENTF_LEFTUP.0, 0, 0, 0);
            self.left_held = false;
        }
        if self.right_held {
            send_mouse_flag(MOUSEEVENTF_RIGHTUP.0, 0, 0, 0);
            self.right_held = false;
        }
    }

    pub fn execute(
        &mut self,
        action: &Action,
        profile: MotionProfile,
        stop_flag: &AtomicBool,
    ) -> Option<(i32, i32)> {
        // The user is writing in the bar: the keys would land there
        if !crate::ask_bar::wait_for_user(stop_flag) {
            return None;
        }
        // Only one program is allowed: nothing is started beside it, and a page opens in it if it is a browser
        if crate::only::on() {
            match action {
                Action::OpenApp { .. } => {
                    crate::only::may_leave();
                    return None;
                }
                Action::OpenUrl { url } => {
                    crate::only::come_forward();
                    if !crate::only::front() || !crate::uia::front_is_browser() {
                        crate::only::may_leave();
                        return None;
                    }
                    let safe = sanitize_url(url)?;
                    for a in [Action::Hotkey { keys: vec!["ctrl".into(), "t".into()] }, Action::Wait { ms: 350 }, Action::TypeText { text: safe }, Action::KeyPress { key: "enter".into() }, Action::Wait { ms: 500 }] {
                        self.execute(&a, profile, stop_flag);
                    }
                    return None;
                }
                Action::Hotkey { keys } | Action::Combo { keys, .. } if crate::only::leaves(keys) => {
                    crate::only::may_leave();
                    return None;
                }
                Action::Wait { .. } => {}
                _ => {
                    crate::only::come_forward();
                }
            }
        }
        // Paying, deleting and sending wait for the user's yes, every time
        if !profile.is_game && !crate::danger::may(action, stop_flag) {
            return None;
        }
        // Debug builds can be tried out without touching the real mouse and keyboard
        if let Some(done) = DONE.lock().unwrap().as_mut().filter(|_| !matches!(action, Action::Wait { .. })) {
            done.push(action.clone());
        }
        if cfg!(debug_assertions) && std::env::var_os("SKYRUST_DRY_RUN").is_some() {
            return None;
        }
        let _pass = crate::orb::pass_through();
        if stop_flag.load(Ordering::Relaxed) {
            return None;
        }
        crate::uia::forget_ahead();
        match action {
            Action::Move { x, y } => {
                self.smooth_move(*x, *y, profile, stop_flag);
                Some((*x, *y))
            }
            Action::Click { x, y } => {
                self.smooth_move(*x, *y, profile, stop_flag);
                if stop_flag.load(Ordering::Relaxed) {
                    return Some((*x, *y));
                }
                self.with_virtual_click(*x, *y, || {
                    send_mouse_flag(MOUSEEVENTF_LEFTDOWN.0, 0, 0, 0);
                    thread::sleep(Duration::from_millis(22));
                    send_mouse_flag(MOUSEEVENTF_LEFTUP.0, 0, 0, 0);
                });
                Some((*x, *y))
            }
            Action::DoubleClick { x, y } => {
                let mut prec = profile;
                prec.is_precision = true;
                self.smooth_move(*x, *y, prec, stop_flag);
                if stop_flag.load(Ordering::Relaxed) {
                    return Some((*x, *y));
                }
                self.with_virtual_click(*x, *y, || {
                    for _ in 0..2 {
                        send_mouse_flag(MOUSEEVENTF_LEFTDOWN.0, 0, 0, 0);
                        thread::sleep(Duration::from_millis(18));
                        send_mouse_flag(MOUSEEVENTF_LEFTUP.0, 0, 0, 0);
                        thread::sleep(Duration::from_millis(50));
                    }
                    thread::sleep(Duration::from_millis(30));
                });
                Some((*x, *y))
            }
            Action::RightClick { x, y } => {
                self.smooth_move(*x, *y, profile, stop_flag);
                if stop_flag.load(Ordering::Relaxed) {
                    return Some((*x, *y));
                }
                self.with_virtual_click(*x, *y, || {
                    send_mouse_flag(MOUSEEVENTF_RIGHTDOWN.0, 0, 0, 0);
                    thread::sleep(Duration::from_millis(22));
                    send_mouse_flag(MOUSEEVENTF_RIGHTUP.0, 0, 0, 0);
                });
                Some((*x, *y))
            }
            Action::MouseMoveRel { dx, dy } => {
                // Smooth quintic-eased relative camera movement (~120 Hz)
                let dist = ((*dx as f32).powi(2) + (*dy as f32).powi(2)).sqrt();
                let steps = ((dist / 24.0).round() as usize).clamp(3, 18);
                let mut sent_x = 0i32;
                let mut sent_y = 0i32;
                for i in 1..=steps {
                    if stop_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    let u = i as f32 / steps as f32;
                    let t = u * u * u * (u * (u * 6.0 - 15.0) + 10.0);
                    let target_x = (*dx as f32 * t).round() as i32;
                    let target_y = (*dy as f32 * t).round() as i32;
                    let step_x = target_x - sent_x;
                    let step_y = target_y - sent_y;
                    sent_x = target_x;
                    sent_y = target_y;
                    if step_x != 0 || step_y != 0 {
                        send_mouse_flag(MOUSEEVENTF_MOVE.0, step_x, step_y, 0);
                    }
                    thread::sleep(Duration::from_millis(7));
                }
                None
            }
            Action::Drag { x1, y1, x2, y2 } => {
                let mut prec = profile;
                prec.is_precision = true;
                self.smooth_move(*x1, *y1, prec, stop_flag);
                if stop_flag.load(Ordering::Relaxed) {
                    return Some((*x1, *y1));
                }
                let home = crate::screen::cursor_pos();

                if self.virtual_mode {
                    if let Some(c) = &self.ai_cursor {
                        c.flash_click();
                    }
                    send_mouse_abs(*x1, *y1, 0);
                }
                thread::sleep(Duration::from_millis(18));
                send_mouse_flag(MOUSEEVENTF_LEFTDOWN.0, 0, 0, 0);
                self.left_held = true;

                let dx = (*x2 - *x1) as f32;
                let dy = (*y2 - *y1) as f32;
                let dist = (dx * dx + dy * dy).sqrt();
                let dur = compute_move_duration_ms(dist, prec);
                let steps = (dur / 9).clamp(8, 70) as usize;
                let delay = Duration::from_micros(((dur * 1000) / steps as u64).max(5000));
                for (px, py) in generate_bezier_path(*x1, *y1, *x2, *y2, steps) {
                    if stop_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    send_mouse_abs(px, py, 0);
                    if self.virtual_mode {
                        if let Some(c) = &self.ai_cursor {
                            c.move_to_norm(px, py);
                        }
                    }
                    self.ai_pos_norm = (px, py);
                    thread::sleep(delay);
                }
                send_mouse_flag(MOUSEEVENTF_LEFTUP.0, 0, 0, 0);
                self.left_held = false;
                if self.virtual_mode {
                    thread::sleep(Duration::from_millis(12));
                    put_back(home);
                }
                Some((*x2, *y2))
            }
            Action::DragPath { points } => {
                if points.len() < 2 {
                    return None;
                }
                let capped = &points[..points.len().min(64)];
                let mut prec = profile;
                prec.is_precision = true;
                let (sx, sy) = (capped[0][0].clamp(0, 1000), capped[0][1].clamp(0, 1000));
                self.smooth_move(sx, sy, prec, stop_flag);
                if stop_flag.load(Ordering::Relaxed) {
                    return Some((sx, sy));
                }

                let home = crate::screen::cursor_pos();

                if self.virtual_mode {
                    if let Some(c) = &self.ai_cursor {
                        c.flash_click();
                    }
                    send_mouse_abs(sx, sy, 0);
                }
                thread::sleep(Duration::from_millis(16));
                send_mouse_flag(MOUSEEVENTF_LEFTDOWN.0, 0, 0, 0);
                self.left_held = true;

                let mut last = (sx, sy);
                for win in capped.windows(2) {
                    if stop_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    let (x1, y1) = (win[0][0].clamp(0, 1000), win[0][1].clamp(0, 1000));
                    let (x2, y2) = (win[1][0].clamp(0, 1000), win[1][1].clamp(0, 1000));
                    let dist = (((x2 - x1) as f32).powi(2) + ((y2 - y1) as f32).powi(2)).sqrt();
                    let sub_steps = ((dist / 12.0).ceil() as usize).clamp(2, 12);
                    for i in 1..=sub_steps {
                        if stop_flag.load(Ordering::Relaxed) {
                            break;
                        }
                        let t = i as f32 / sub_steps as f32;
                        let px = (x1 as f32 + (x2 - x1) as f32 * t).round() as i32;
                        let py = (y1 as f32 + (y2 - y1) as f32 * t).round() as i32;
                        send_mouse_abs(px, py, 0);
                        if self.virtual_mode {
                            if let Some(c) = &self.ai_cursor {
                                c.move_to_norm(px, py);
                            }
                        }
                        self.ai_pos_norm = (px, py);
                        last = (px, py);
                        thread::sleep(Duration::from_millis(7));
                    }
                }

                send_mouse_flag(MOUSEEVENTF_LEFTUP.0, 0, 0, 0);
                self.left_held = false;
                if self.virtual_mode {
                    thread::sleep(Duration::from_millis(12));
                    put_back(home);
                }
                Some(last)
            }
            Action::OpenApp { app } => {
                if let Some(target) = resolve_app_target(app) {
                    if target == DEFAULT_BROWSER {
                        launch_shell_target(&default_browser().unwrap_or_else(|| "msedge".into()));
                    } else {
                        launch_shell_target(&target);
                    }
                    interruptible_sleep(Duration::from_millis(500), stop_flag);
                }
                None
            }
            // Tests open pages in their own browser, not in the user's
            #[cfg(debug_assertions)]
            Action::OpenUrl { url } if std::env::var_os("SKYRUST_TEST_BROWSER").is_some() => {
                let given = std::env::var("SKYRUST_TEST_BROWSER").unwrap_or_default();
                if let Some((exe, profile)) = given.split_once('|') {
                    let _ = std::process::Command::new(exe).arg(format!("--user-data-dir={profile}")).arg(url).spawn();
                }
                None
            }
            Action::OpenUrl { url } => {
                if let Some(safe) = sanitize_url(url) {
                    launch_shell_target(&safe);
                    interruptible_sleep(Duration::from_millis(550), stop_flag);
                }
                None
            }
            Action::Scroll { delta, x, y } => {
                let wheel = (*delta).clamp(-10, 10) * 120;
                if let (Some(px), Some(py)) = (x, y) {
                    self.smooth_move(*px, *py, profile, stop_flag);
                    self.with_virtual_click(*px, *py, || {
                        send_mouse_flag(MOUSEEVENTF_WHEEL.0, 0, 0, wheel);
                    });
                } else {
                    send_mouse_flag(MOUSEEVENTF_WHEEL.0, 0, 0, wheel);
                }
                None
            }
            Action::TypeText { text } => {
                send_unicode_text(text, stop_flag);
                None
            }
            Action::KeyPress { key } => {
                if let Some((sc, ext)) = key_to_scancode(key) {
                    send_scancode(sc, ext, false);
                    thread::sleep(Duration::from_millis(25));
                    send_scancode(sc, ext, true);
                } else if key.chars().count() == 1 {
                    send_unicode_text(key, stop_flag);
                }
                None
            }
            Action::KeyHold { key, ms } => {
                let dur = Duration::from_millis((*ms).clamp(20, 3000));
                if let Some((sc, ext)) = key_to_scancode(key) {
                    send_scancode(sc, ext, false);
                    self.held_keys.insert((sc, ext));
                    interruptible_sleep(dur, stop_flag);
                    send_scancode(sc, ext, true);
                    self.held_keys.remove(&(sc, ext));
                }
                None
            }
            Action::KeyDown { key } => {
                if let Some((sc, ext)) = key_to_scancode(key) {
                    send_scancode(sc, ext, false);
                    self.held_keys.insert((sc, ext));
                }
                None
            }
            Action::KeyUp { key } => {
                if let Some((sc, ext)) = key_to_scancode(key) {
                    send_scancode(sc, ext, true);
                    self.held_keys.remove(&(sc, ext));
                }
                None
            }
            Action::Combo { x, y, keys, mouse, ms } => {
                if is_blocked_hotkey(keys) {
                    return None;
                }
                let want: Vec<(u16, bool)> = keys.iter().filter_map(|k| key_to_scancode(k)).collect();
                // What the last move kept pressed goes on without a gap; the rest is let go
                let old: Vec<(u16, bool)> = self.held_keys.iter().copied().filter(|k| !want.contains(k)).collect();
                for k in old {
                    send_scancode(k.0, k.1, true);
                    self.held_keys.remove(&k);
                }
                for k in &want {
                    if self.held_keys.insert(*k) {
                        send_scancode(k.0, k.1, false);
                        thread::sleep(Duration::from_millis(12));
                    }
                }
                let started = Instant::now();
                let (left, right) = (mouse == "left", mouse == "right");
                // Let go before turning, otherwise the wrong thing gets hit
                if self.left_held && !left {
                    send_mouse_flag(MOUSEEVENTF_LEFTUP.0, 0, 0, 0);
                    self.left_held = false;
                }
                if self.right_held && !right {
                    send_mouse_flag(MOUSEEVENTF_RIGHTUP.0, 0, 0, 0);
                    self.right_held = false;
                }
                let per_degree = HALF_TURN.load(Ordering::Relaxed) as f32 / 180.0;
                let (dx, dy) = ((angle(*x, REACH.0) * per_degree) as i32, (angle(*y, REACH.1) * per_degree) as i32);
                let steps = (dx.abs().max(dy.abs()) / 20).clamp(1, 24);
                let mut sent = (0, 0);
                for i in 1..=steps {
                    if stop_flag.load(Ordering::Relaxed) || (dx, dy) == (0, 0) {
                        break;
                    }
                    let now = (dx * i / steps, dy * i / steps);
                    send_mouse_flag(MOUSEEVENTF_MOVE.0, now.0 - sent.0, now.1 - sent.1, 0);
                    sent = now;
                    thread::sleep(Duration::from_millis(8));
                }
                if left && !self.left_held {
                    send_mouse_flag(MOUSEEVENTF_LEFTDOWN.0, 0, 0, 0);
                    self.left_held = true;
                }
                if right && !self.right_held {
                    send_mouse_flag(MOUSEEVENTF_RIGHTDOWN.0, 0, 0, 0);
                    self.right_held = true;
                }
                let stay = Duration::from_millis((*ms).clamp(40, 60_000));
                interruptible_sleep(stay.saturating_sub(started.elapsed()), stop_flag);
                // In a game longer moves go on until the next decision: no stutter while it thinks
                if !profile.is_game || *ms < 600 || stop_flag.load(Ordering::Relaxed) {
                    self.release_all_keys();
                }
                None
            }
            Action::Hotkey { keys } => {
                if is_blocked_hotkey(keys) {
                    tracing::warn!("Blocked unsafe hotkey: {}", keys.join("+"));
                    return None;
                }
                let mut pressed = Vec::new();
                for k in keys {
                    if let Some((sc, ext)) = key_to_scancode(k) {
                        send_scancode(sc, ext, false);
                        pressed.push((sc, ext));
                        thread::sleep(Duration::from_millis(15));
                    }
                }
                thread::sleep(Duration::from_millis(35));
                for (sc, ext) in pressed.into_iter().rev() {
                    send_scancode(sc, ext, true);
                    thread::sleep(Duration::from_millis(10));
                }
                None
            }
            Action::Wait { ms } => {
                interruptible_sleep(Duration::from_millis((*ms).min(5000)), stop_flag);
                None
            }
        }
    }
}

impl Drop for InputController {
    fn drop(&mut self) {
        self.release_all_keys();
    }
}

fn interruptible_sleep(total: Duration, stop_flag: &AtomicBool) {
    let start = Instant::now();
    while start.elapsed() < total {
        if stop_flag.load(Ordering::Relaxed) {
            break;
        }
        let remaining = total.saturating_sub(start.elapsed());
        thread::sleep(remaining.min(Duration::from_millis(25)));
    }
}

fn send_mouse_abs(x_norm: i32, y_norm: i32, extra_flags: u32) {
    let (ax, ay) = norm_to_virtual_abs_in(
        x_norm,
        y_norm,
        crate::screen::active_monitor_rect(),
        crate::screen::virtual_screen_rect(),
    );
    let flags = MOUSEEVENTF_ABSOLUTE.0 | MOUSEEVENTF_VIRTUALDESK.0 | MOUSEEVENTF_MOVE.0 | extra_flags;
    send_mouse_flag(flags, ax, ay, 0);
}

/// A trial with its own window presses nothing anywhere else: what it wrote once landed in the user's chat.
#[cfg(debug_assertions)]
fn outside_trial(mouse: bool) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, WindowFromPoint};
    let Ok(only) = std::env::var("SKYRUST_TEST_WINDOWS") else { return false };
    let ours = |w: windows::Win32::Foundation::HWND| {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(w, Some(&mut pid)) };
        only.split(',').any(|o| o == pid.to_string() || o == format!("h{}", w.0 as isize))
    };
    if !ours(unsafe { GetForegroundWindow() }) {
        return true;
    }
    let mut at = windows::Win32::Foundation::POINT::default();
    mouse && (unsafe { GetCursorPos(&mut at) }.is_err() || !ours(unsafe { WindowFromPoint(at) }))
}

fn send_mouse_flag(flags: u32, dx: i32, dy: i32, mouse_data: i32) {
    #[cfg(debug_assertions)]
    if outside_trial(flags & (MOUSEEVENTF_LEFTDOWN.0 | MOUSEEVENTF_RIGHTDOWN.0 | MOUSEEVENTF_WHEEL.0) != 0) {
        return;
    }
    if flags & (MOUSEEVENTF_LEFTDOWN.0 | MOUSEEVENTF_RIGHTDOWN.0 | MOUSEEVENTF_WHEEL.0) != 0 && !crate::only::lets_press(true) {
        return;
    }
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: mouse_data as u32,
                dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS(flags),
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

fn send_scancode(scan_code: u16, is_extended: bool, key_up: bool) {
    #[cfg(debug_assertions)]
    if !key_up && outside_trial(false) {
        return;
    }
    if !key_up && crate::only::on() && (is_extended && matches!(scan_code, 0x5B | 0x5C) || !crate::only::lets_press(false)) {
        crate::only::may_leave();
        return;
    }
    let mut flags = KEYEVENTF_SCANCODE;
    if is_extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: scan_code,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

fn send_unicode_text(text: &str, stop_flag: &AtomicBool) {
    let units: Vec<u16> = text.encode_utf16().collect();
    for ch in units {
        if stop_flag.load(Ordering::Relaxed) {
            break;
        }
        #[cfg(debug_assertions)]
        if outside_trial(false) {
            break;
        }
        if !crate::only::lets_press(false) {
            break;
        }
        if ch == b'\n' as u16 {
            send_scancode(0x1C, false, false);
            thread::sleep(Duration::from_millis(12));
            send_scancode(0x1C, false, true);
            continue;
        }
        let down = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: ch,
                    dwFlags: KEYEVENTF_UNICODE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let up = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: ch,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            // Notepad mixes up letters that arrive faster than this (measured)
            let _ = SendInput(&[down], std::mem::size_of::<INPUT>() as i32);
            thread::sleep(Duration::from_millis(8));
            let _ = SendInput(&[up], std::mem::size_of::<INPUT>() as i32);
        }
        thread::sleep(Duration::from_millis(8));
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HotkeyState {
    pub ptt_f8_down: bool,
    pub stop_f9_down: bool,
    pub mode_f10_down: bool,
}

pub fn poll_hotkeys() -> HotkeyState {
    unsafe {
        HotkeyState {
            ptt_f8_down: (GetAsyncKeyState(VK_F8.0 as i32) as u16 & 0x8000) != 0,
            stop_f9_down: (GetAsyncKeyState(VK_F9.0 as i32) as u16 & 0x8000) != 0,
            mode_f10_down: (GetAsyncKeyState(VK_F10.0 as i32) as u16 & 0x8000) != 0,
        }
    }
}

pub fn is_mouse_in_failsafe_corner() -> bool {
    let (x, y) = crate::screen::cursor_pos();
    let mon = crate::screen::active_monitor_rect();
    ((x - mon[0]).abs() <= 5 && (y - mon[1]).abs() <= 5)
        || ((0..=5).contains(&x) && (0..=5).contains(&y))
}

pub fn is_blocked_hotkey(keys: &[String]) -> bool {
    let lower: Vec<String> = keys
        .iter()
        .map(|k| k.trim().to_ascii_lowercase())
        .collect();
    let has_win = lower
        .iter()
        .any(|k| matches!(k.as_str(), "win" | "lwin" | "rwin" | "super" | "meta" | "windows"));
    let has_l = lower.iter().any(|k| k == "l");
    if has_win && has_l {
        return true;
    }
    let has_ctrl = lower
        .iter()
        .any(|k| matches!(k.as_str(), "ctrl" | "control" | "lctrl" | "rctrl"));
    let has_alt = lower
        .iter()
        .any(|k| matches!(k.as_str(), "alt" | "lalt" | "ralt"));
    let has_del = lower.iter().any(|k| matches!(k.as_str(), "del" | "delete"));
    has_ctrl && has_alt && has_del
}

/// Safely resolves Arabic/English app names into Windows launch targets.
pub fn resolve_app_target(name: &str) -> Option<String> {
    let clean = name.trim();
    if clean.is_empty() {
        return None;
    }
    let lower = clean.to_lowercase();
    // Found out already, and asked again when it is launched: refused there, Steam and Edge never opened
    if [DEFAULT_BROWSER, "msedge", "steam://open/main"].contains(&lower.as_str()) {
        return Some(lower);
    }
    let mapped = match lower.as_str() {
        "chrome" | "google chrome" | "كروم" | "قوقل كروم" | "جوجل كروم" | "chrome browser" | "google chrome browser" | "متصفح كروم"
        | "متصفح قوقل كروم" => "chrome",
        "edge browser" | "microsoft edge browser" | "متصفح ايدج" | "متصفح إيدج" => "msedge",
        "firefox browser" | "متصفح فايرفوكس" => "firefox",
        // No name: the one this PC uses by itself, whichever that is
        "browser" | "the browser" | "my browser" | "web browser" | "default browser" | "the default browser" | "المتصفح" | "متصفح"
        | "المتصفح الافتراضي" => DEFAULT_BROWSER,
        "edge" | "microsoft edge" | "ايدج" | "إيدج" | "ms edge" | "مايكروسوفت ايدج" | "مايكروسوفت إيدج" => "msedge",
        "firefox" | "فايرفوكس" => "firefox",
        "paint" | "mspaint" | "microsoft paint" | "ms paint" | "the paint" | "paint app" | "paint program" | "painter" | "the painter" | "drawing"
        | "drawing app" | "drawing program" | "الرسام" | "رسام" | "الرسم" | "حق الرسم" | "برنامج الرسم" | "برنامج الرسام" | "تطبيق الرسم" => "mspaint",
        "notepad" | "المفكرة" | "مفكرة" => "notepad",
        "settings" | "windows settings" | "اعدادات" | "الاعدادات" | "الإعدادات"
        | "اعدادات الكمبيوتر" | "إعدادات الكمبيوتر" => "ms-settings:",
        "calc" | "calculator" | "الحاسبة" | "حاسبة" => "calc",
        "explorer" | "file explorer" | "files" | "folders" | "المجلدات" | "الملفات" | "مستكشف الملفات" => "explorer",
        "taskmgr" | "task manager" | "مدير المهام" => "taskmgr",
        "cmd" | "command prompt" => "cmd",
        "powershell" => "powershell",
        "terminal" | "wt" => "wt",
        "discord" | "ديسكورد" => "discord:",
        "steam" | "ستيم" => "steam://open/main",
        "spotify" | "سبوتيفاي" => "spotify:",
        "word" | "winword" => "winword",
        "excel" => "excel",
        "code" | "vscode" => "code",
        // Popular websites commonly emitted via open_app instead of open_url
        "youtube" | "youtube app" | "يوتيوب" | "اليوتيوب" | "يوت يوب" => {
            "https://www.youtube.com"
        }
        "google" | "قوقل" | "جوجل" => "https://www.google.com",
        "gmail" | "جيميل" => "https://mail.google.com",
        "chatgpt" | "شات جي بي تي" => "https://chatgpt.com",
        "github" => "https://github.com",
        "twitch" | "تويتش" => "https://www.twitch.tv",
        "netflix" | "نتفلكس" => "https://www.netflix.com",
        "twitter" | "x" | "تويتر" => "https://x.com",
        "instagram" | "انستقرام" | "انستا" => "https://www.instagram.com",
        "tiktok" | "تيك توك" => "https://www.tiktok.com",
        "whatsapp" | "واتساب" | "واتس" => "https://web.whatsapp.com",
        "reddit" => "https://www.reddit.com",
        _ => {
            if lower.starts_with("http://") || lower.starts_with("https://") {
                return sanitize_url(clean);
            }
            let is_bare_domain = !clean.contains(' ')
                && clean.contains('.')
                && [".com", ".org", ".net", ".tv", ".gg", ".io", ".ai", ".sa"]
                    .iter()
                    .any(|tld| lower.ends_with(tld));
            if is_bare_domain {
                return sanitize_url(clean);
            }
            let safe_chars = clean
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | ':'));
            if !safe_chars {
                return None;
            }
            let is_uri_scheme = clean.contains(':');
            let exists_on_disk = std::path::Path::new(clean).exists();
            let exists_in_path = !clean.contains(' ')
                && std::env::var_os("PATH")
                    .map(|paths| {
                        let exe_name = if lower.ends_with(".exe") {
                            clean.to_string()
                        } else {
                            format!("{clean}.exe")
                        };
                        std::env::split_paths(&paths)
                            .any(|dir| dir.join(clean).is_file() || dir.join(&exe_name).is_file())
                    })
                    .unwrap_or(false);
            if is_uri_scheme || exists_on_disk || exists_in_path {
                clean
            } else {
                return None;
            }
        }
    };
    Some(mapped.to_string())
}

pub fn is_valid_youtube_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[allow(dead_code)]
pub fn is_youtube_watch_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.contains("youtube.com/watch") || lower.contains("youtu.be/")
}

/// Extracts a loose YouTube search query URL from natural-language goals like
/// `"User wants to search for Minecraft and open the second video"`.
#[allow(dead_code)]
pub fn extract_youtube_search_query_loose(goal: &str) -> Option<String> {
    let trimmed = goal.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    let markers = ["search for ", "search ", "ابحث عن ", "بحث عن "];
    let mut after: Option<&str> = None;
    for m in markers {
        if let Some(pos) = lower.find(m) {
            let start = pos + m.len();
            if start <= trimmed.len() {
                // Safe byte slicing only if ASCII marker or matching UTF-8 boundary
                if let Some(sub) = trimmed.get(start..) {
                    after = Some(sub);
                    break;
                }
            }
        }
    }
    let mut q = after?.trim();
    if q.is_empty() {
        return None;
    }
    let stop_clauses = [
        " and open",
        " and click",
        " and play",
        " and watch",
        " then ",
        " on youtube",
        " in youtube",
        " وافتح",
        " واضغط",
        " وشغل",
        " في اليوتيوب",
        " باليوتيوب",
        " على اليوتيوب",
        " في يوتيوب",
    ];
    let q_lower = q.to_lowercase();
    let mut cut = q.len();
    for s in stop_clauses {
        if let Some(idx) = q_lower.find(s) {
            if idx < cut {
                cut = idx;
            }
        }
    }
    if let Some(sliced) = q.get(..cut) {
        q = sliced;
    }
    let q = q
        .trim()
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '.' | '!' | '?' | '؟' | '،' | '…'));
    if q.is_empty() {
        return None;
    }
    Some(format!(
        "https://www.youtube.com/results?search_query={}",
        url_encode_query(q)
    ))
}

/// Validates and normalizes an http/https URL, blocking shell metacharacters
/// and hallucinated YouTube watch video IDs.
pub fn sanitize_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|c| {
            c.is_whitespace() || matches!(c, '&' | '|' | ';' | '>' | '<' | '"' | '`' | '$')
        })
    {
        return None;
    }
    let normalized = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let normalized = if normalized.contains("youtube.com/search?q=") {
        normalized.replace("/search?q=", "/results?search_query=")
    } else {
        normalized
    };
    let lower_norm = normalized.to_ascii_lowercase();
    if lower_norm.contains("youtube.com/watch") {
        if let Some(query) = normalized.split('?').nth(1) {
            for pair in query.split('#').next().unwrap_or("").split('&') {
                if let Some(val) = pair.strip_prefix("v=") {
                    if !is_valid_youtube_video_id(val) {
                        return None;
                    }
                }
            }
        }
    }
    if normalized.len() < 11 {
        return None;
    }
    Some(normalized)
}

pub fn url_encode_query(q: &str) -> String {
    let mut out = String::new();
    for b in q.trim().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Instant local fast-path (<50ms) for unambiguous launch / YouTube-search commands.
/// Immediately returns `None` if the user requests any in-app visual follow-up
/// (e.g. drawing in Paint, clicking the first video, typing, scrolling, pausing).
pub fn try_fast_command(goal: &str) -> Option<(Vec<Action>, String, String)> {
    let cleaned = goal
        .trim()
        .trim_end_matches(|c: char| matches!(c, '.' | '!' | '?' | '؟' | '،' | '…'))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        return None;
    }
    let lower = cleaned.to_lowercase();

    // Pure single-scroll commands (checked BEFORE VISUAL_FOLLOWUPS so "scroll up/down" executes ONCE with exact sign!)
    let has_scroll_followup = ["until", "find", "to ", "حتى", "لحد", "ابحث", "and ", " و"]
        .iter()
        .any(|k| lower.contains(k));
    if !has_scroll_followup {
        const SCROLL_UP_EXACT: &[&str] = &[
            "scroll up",
            "go up",
            "up",
            "up one time",
            "scroll up once",
            "scroll up one time",
            "scroll up a bit",
            "اطلع",
            "اطلع فوق",
            "اطلع لفوق",
            "اطلع شوي",
            "مرر لفوق",
            "فوق",
        ];
        if SCROLL_UP_EXACT.contains(&lower.as_str()) {
            return Some((
                vec![Action::Scroll {
                    delta: 4,
                    x: None,
                    y: None,
                }],
                "تم التمرير للأعلى.".to_string(),
                "Scrolled up.".to_string(),
            ));
        }
        const SCROLL_DOWN_EXACT: &[&str] = &[
            "scroll down",
            "go down",
            "down",
            "down one time",
            "scroll down once",
            "scroll down one time",
            "scroll down a bit",
            "انزل",
            "انزل تحت",
            "انزل لتحت",
            "انزل شوي",
            "مرر لتحت",
            "تحت",
        ];
        if SCROLL_DOWN_EXACT.contains(&lower.as_str()) {
            return Some((
                vec![Action::Scroll {
                    delta: -4,
                    x: None,
                    y: None,
                }],
                "تم التمرير للأسفل.".to_string(),
                "Scrolled down.".to_string(),
            ));
        }
    }

    // Bail out for any visual/in-app follow-up action so VLM mouse/drawing stays 100% intact
    const VISUAL_FOLLOWUPS: &[&str] = &[
        "draw",
        "circle",
        "square",
        "paint a",
        "ارسم",
        "دائرة",
        "دائره",
        "first video",
        "أول فيديو",
        "اول فيديو",
        "click",
        "اضغط",
        "type ",
        "write ",
        "اكتب",
        "pause",
        "وقف",
        "like",
        "لايك",
        "scroll",
        "انزل",
        "اطلع",
        "close",
        "قفل",
        "اغلق",
        "أغلق",
    ];
    if VISUAL_FOLLOWUPS.iter().any(|k| lower.contains(k)) {
        return None;
    }

    // Pattern A: Direct YouTube search (EN & AR)
    let yt_search_prefixes = [
        "open the youtube and search for ",
        "open youtube and search for ",
        "open the youtube and search ",
        "open youtube and search ",
        "search the youtube for ",
        "search youtube for ",
        "search the youtube ",
        "search youtube ",
        "افتح اليوتيوب وابحث عن ",
        "افتح يوتيوب وابحث عن ",
        "ابحث في اليوتيوب عن ",
        "ابحث في يوتيوب عن ",
        "ابحث عن ",
    ];
    for pref in yt_search_prefixes {
        if lower.starts_with(pref) {
            let mut q = cleaned[pref.len()..].trim().to_string();
            let ql = q.to_lowercase();
            // For generic "ابحث عن ...", require explicit YouTube mention
            if pref == "ابحث عن " {
                if let Some(pos) = ql.find(" في اليوتيوب").or_else(|| ql.find(" في يوتيوب")) {
                    q = q[..pos].trim().to_string();
                } else {
                    continue;
                }
            }
            if !q.is_empty() && q.chars().count() <= 80 {
                let url = format!(
                    "https://www.youtube.com/results?search_query={}",
                    url_encode_query(&q)
                );
                return Some((
                    vec![Action::OpenUrl { url }],
                    format!("تم فتح البحث في يوتيوب عن: {q}"),
                    format!("Opened YouTube search for: {q}"),
                ));
            }
        }
    }
    if lower.starts_with("search for ") || lower.starts_with("search ") {
        let rest = if lower.starts_with("search for ") {
            &cleaned["search for ".len()..]
        } else {
            &cleaned["search ".len()..]
        };
        let rest_l = rest.to_lowercase();
        for suffix in [" on youtube", " in youtube", " on the youtube", " in the youtube"] {
            if rest_l.ends_with(suffix) {
                let q = rest[..rest.len() - suffix.len()].trim();
                if !q.is_empty() && q.chars().count() <= 80 {
                    let url = format!(
                        "https://www.youtube.com/results?search_query={}",
                        url_encode_query(q)
                    );
                    return Some((
                        vec![Action::OpenUrl { url }],
                        format!("تم فتح البحث في يوتيوب عن: {q}"),
                        format!("Opened YouTube search for: {q}"),
                    ));
                }
            }
        }
    }

    // Pattern B: Pure Open YouTube
    const OPEN_YOUTUBE_EXACT: &[&str] = &[
        "open youtube",
        "open the youtube",
        "i want you to open youtube",
        "i want you to open the youtube",
        "can you open youtube",
        "can you open the youtube",
        "افتح يوتيوب",
        "افتح اليوتيوب",
        "شغل يوتيوب",
        "شغل اليوتيوب",
    ];
    if OPEN_YOUTUBE_EXACT.contains(&lower.as_str()) {
        return Some((
            vec![Action::OpenUrl {
                url: "https://www.youtube.com".to_string(),
            }],
            "تم فتح يوتيوب.".to_string(),
            "Opened YouTube.".to_string(),
        ));
    }

    // Pattern C: Pure Open Windows Settings
    let word_count = lower.split_whitespace().count();
    let has_settings_word = [
        "settings",
        "setting",
        "sitting",
        "الاعدادات",
        "الإعدادات",
        "اعدادات",
        "إعدادات",
    ]
    .iter()
    .any(|w| lower.contains(w));
    let has_open_verb = [
        "open", "go to", "show", "افتح", "ادخل", "روح", "اذهب",
    ]
    .iter()
    .any(|v| lower.contains(v));
    if has_settings_word && has_open_verb && word_count <= 8 && !lower.contains(" and ") {
        return Some((
            vec![Action::OpenApp {
                app: "settings".to_string(),
            }],
            "تم فتح إعدادات ويندوز.".to_string(),
            "Opened Windows Settings.".to_string(),
        ));
    }

    // Pattern D: Pure Open Known Desktop App
    const OPEN_APP_PREFIXES: &[&str] = &[
        "i want you to open the ",
        "i want you to open ",
        "can you open the ",
        "can you open ",
        "please open the ",
        "please open ",
        "open the ",
        "open ",
        "launch the ",
        "launch ",
        "start the ",
        "start ",
        "افتح ",
        "شغل ",
    ];
    for pref in OPEN_APP_PREFIXES {
        if lower.starts_with(pref) {
            let target_phrase = cleaned[pref.len()..].trim();
            if target_phrase.contains(" and ") || target_phrase.contains(" و") {
                continue;
            }
            let tp_low = target_phrase.to_lowercase();
            const KNOWN_APP_KEYS: &[&str] = &[
                "chrome",
                "google chrome",
                "كروم",
                "قوقل كروم",
                "جوجل كروم",
                "edge",
                "microsoft edge",
                "ايدج",
                "إيدج",
                "firefox",
                "فايرفوكس",
                "paint",
                "mspaint",
                "الرسام",
                "رسام",
                "برنامج الرسم",
                "notepad",
                "المفكرة",
                "مفكرة",
                "calc",
                "calculator",
                "الحاسبة",
                "حاسبة",
                "explorer",
                "file explorer",
                "files",
                "folders",
                "المجلدات",
                "الملفات",
                "مستكشف الملفات",
                "taskmgr",
                "task manager",
                "مدير المهام",
                "discord",
                "ديسكورد",
                "steam",
                "ستيم",
                "spotify",
                "سبوتيفاي",
                "terminal",
                "cmd",
                "powershell",
            ];
            if KNOWN_APP_KEYS.contains(&tp_low.as_str()) {
                if let Some(resolved) = resolve_app_target(target_phrase) {
                    return Some((
                        vec![Action::OpenApp {
                            app: resolved.clone(),
                        }],
                        format!("تم فتح {target_phrase}."),
                        format!("Opened {target_phrase}."),
                    ));
                }
            }
        }
    }

    None
}

const DEFAULT_BROWSER: &str = "default-browser";

/// The program Windows opens web pages with.
pub fn default_browser() -> Option<String> {
    use windows::core::{w, PWSTR};
    use windows::Win32::UI::Shell::{AssocQueryStringW, ASSOCF_NONE, ASSOCSTR_EXECUTABLE};
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    let r = unsafe { AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_EXECUTABLE, w!("https"), w!("open"), PWSTR(buf.as_mut_ptr()), &mut len) };
    let path = String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0)?]);
    (r.is_ok() && std::path::Path::new(&path).is_file()).then_some(path)
}

/// The key that switches full screen in many games. Blocking.
pub fn press_f11() {
    if let Some((sc, ext)) = key_to_scancode("f11") {
        send_scancode(sc, ext, false);
        thread::sleep(Duration::from_millis(80));
        send_scancode(sc, ext, true);
    }
}

/// The user's pointer goes back to the very pixel it was on. Through the grid of 1000 steps it moved a little each time.
fn put_back(at: (i32, i32)) {
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::SetCursorPos(at.0, at.1) };
}

#[test]
fn what_was_found_can_be_launched() {
    for name in ["steam", "edge", "microsoft edge", "the browser", "chrome", "firefox", "discord", "spotify", "settings", "word", "excel", "task manager", "paint", "files", "calculator", "notepad", "youtube", "terminal"] {
        let found = resolve_app_target(name).unwrap();
        assert_eq!(resolve_app_target(&found), Some(found), "{name}");
    }
}

fn launch_shell_target(target: &str) {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("cmd");
    if target.eq_ignore_ascii_case("taskmgr") {
        // By itself it starts as administrator, and then no ordinary program may click in it or close it
        cmd.env("__COMPAT_LAYER", "RunAsInvoker");
    }
    cmd.args(["/C", "start", "", target])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000);
    let _ = cmd.spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `SKYRUST_TEST_WINDOWS=1` (nobody's program): not even the pointer moves. Moves it back at once if it does.
    #[test]
    #[ignore]
    fn a_trial_stays_in_its_window() {
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let at = || {
            let mut p = windows::Win32::Foundation::POINT::default();
            unsafe { GetCursorPos(&mut p) }.unwrap();
            (p.x, p.y)
        };
        let was = at();
        send_mouse_flag(MOUSEEVENTF_MOVE.0, 3, 3, 0);
        thread::sleep(Duration::from_millis(60));
        let moved = at() != was;
        if moved {
            send_mouse_flag(MOUSEEVENTF_MOVE.0, -3, -3, 0);
        }
        assert_eq!(moved, std::env::var_os("SKYRUST_TEST_WINDOWS").is_none());
    }

    #[test]
    fn places_in_the_picture_are_angles() {
        assert!((angle(1000, REACH.1) - 35.0).abs() < 0.1 && (angle(0, REACH.0) + 51.2).abs() < 0.1);
        assert_eq!((angle(500, REACH.0), place(0.0, REACH.1)), (0.0, 500));
        assert_eq!(place(angle(720, REACH.1), REACH.1), 720);
    }

    #[test]
    fn plain_ground_is_not_the_end_of_the_turn() {
        let sky_then_ground = [vec![0.0; 8], vec![20.0; 10], vec![0.0; 6]].concat();
        assert_eq!(last_change(&sky_then_ground), Some(18));
        assert_eq!(last_change(&sky_then_ground[..22]), None);
        assert_eq!(last_change(&[0.0; 30]), None);
    }

    #[test]
    fn a_browser_without_a_name_is_the_default_one() {
        assert_eq!(resolve_app_target("المتصفح").as_deref(), Some(DEFAULT_BROWSER));
        assert_eq!(resolve_app_target("the browser").as_deref(), Some(DEFAULT_BROWSER));
        assert_eq!(resolve_app_target("متصفح كروم").as_deref(), Some("chrome"));
        assert_eq!(resolve_app_target("firefox browser").as_deref(), Some("firefox"));
        println!("default browser: {:?}", default_browser());
        assert!(default_browser().is_some());
    }

    #[test]
    fn blank_pointers_are_recognised() {
        // Measured: Minecraft 1.8.9 while playing, and the usual arrow
        assert!(is_blank(&[0xFF; 128], &[0; 4096]));
        assert!(is_blank(&[[0xFF; 128], [0; 128]].concat(), &[]));
        assert!(!is_blank(&[0xFF; 128], &[7; 4096]) && !is_blank(&[0x0F; 128], &[0; 4096]) && !is_blank(&[], &[]));
    }

    #[test]
    fn test_norm_to_abs_bounds() {
        assert_eq!(norm_to_abs(-50), 0);
        assert_eq!(norm_to_abs(0), 0);
        assert_eq!(norm_to_abs(500), 32767);
        assert_eq!(norm_to_abs(1000), 65535);
        assert_eq!(norm_to_abs(1200), 65535);
    }

    #[test]
    fn test_scancode_lookup() {
        assert_eq!(key_to_scancode("W"), Some((0x11, false)));
        assert_eq!(key_to_scancode("a"), Some((0x1E, false)));
        assert_eq!(key_to_scancode("space"), Some((0x39, false)));
        assert_eq!(key_to_scancode("ctrl"), Some((0x1D, false)));
        assert_eq!(key_to_scancode("up"), Some((0x48, true)));
        assert_eq!(key_to_scancode("win"), Some((0x5B, true)));
        assert_eq!(key_to_scancode("nonexistent"), None);
    }

    #[test]
    fn test_action_deserialize() {
        let j = r#"{"type":"click","x":500,"y":250}"#;
        let a: Action = serde_json::from_str(j).unwrap();
        assert_eq!(a.last_click_norm(), Some((500, 250)));

        let j2 = r#"{"type":"key_hold","key":"w","ms":600}"#;
        let a2: Action = serde_json::from_str(j2).unwrap();
        assert_eq!(a2.summary(), "hold(w,600ms)");

        let j3 = r#"{"type":"mouse_move_rel","dx":120,"dy":-15}"#;
        let a3: Action = serde_json::from_str(j3).unwrap();
        assert_eq!(a3.summary(), "mouse_rel(120,-15)");

        let j4 = r#"{"type":"type_text","text":"مرحبا بالعالم"}"#;
        let a4: Action = serde_json::from_str(j4).unwrap();
        assert!(matches!(a4, Action::TypeText { .. }));
    }

    #[test]
    fn test_adaptive_duration_ms() {
        let base = MotionProfile {
            is_game: false,
            urgency: Urgency::Normal,
            speed: CursorSpeed::Normal,
            is_precision: false,
        };
        let short = compute_move_duration_ms(60.0, base);
        let long = compute_move_duration_ms(900.0, base);
        assert!(short < long);

        let urgent = compute_move_duration_ms(
            500.0,
            MotionProfile {
                urgency: Urgency::Urgent,
                ..base
            },
        );
        let normal = compute_move_duration_ms(500.0, base);
        let careful = compute_move_duration_ms(
            500.0,
            MotionProfile {
                urgency: Urgency::Careful,
                ..base
            },
        );
        assert!(urgent < normal);
        assert!(normal < careful);

        let game = compute_move_duration_ms(
            500.0,
            MotionProfile {
                is_game: true,
                ..base
            },
        );
        assert!(game < normal);

        let turbo = compute_move_duration_ms(
            500.0,
            MotionProfile {
                speed: CursorSpeed::Turbo,
                ..base
            },
        );
        let slow = compute_move_duration_ms(
            500.0,
            MotionProfile {
                speed: CursorSpeed::Slow,
                ..base
            },
        );
        assert!(turbo < normal && normal < slow);
    }

    #[test]
    fn test_bezier_path_endpoints_and_smoothness() {
        let path = generate_bezier_path(100, 200, 800, 600, 20);
        assert_eq!(path.len(), 20);
        assert_eq!(*path.last().unwrap(), (800, 600));
        // First step must be tiny (smooth ease-in, no teleporting!)
        let (fx, fy) = path[0];
        let first_step = (((fx - 100) as f32).powi(2) + ((fy - 200) as f32).powi(2)).sqrt();
        assert!(first_step < 20.0, "first step too large: {first_step}");
    }

    #[test]
    fn test_urgency_parse() {
        let u: Urgency = serde_json::from_str(r#""urgent""#).unwrap();
        assert_eq!(u, Urgency::Urgent);
        assert_eq!(Urgency::default(), Urgency::Normal);
    }

    #[test]
    fn test_resolve_app_target() {
        assert_eq!(resolve_app_target("كروم").as_deref(), Some("chrome"));
        assert_eq!(resolve_app_target("Google Chrome").as_deref(), Some("chrome"));
        assert_eq!(resolve_app_target("الرسام").as_deref(), Some("mspaint"));
        assert_eq!(
            resolve_app_target("الإعدادات").as_deref(),
            Some("ms-settings:")
        );
        assert_eq!(
            resolve_app_target("youtube").as_deref(),
            Some("https://www.youtube.com")
        );
        assert_eq!(
            resolve_app_target("يوتيوب").as_deref(),
            Some("https://www.youtube.com")
        );
        assert_eq!(
            resolve_app_target("github.com").as_deref(),
            Some("https://github.com")
        );
        assert_eq!(resolve_app_target("nonexistent_fake_app_xyz"), None);
        assert_eq!(resolve_app_target("calc & whoami"), None);
    }

    #[test]
    fn test_sanitize_url() {
        assert_eq!(
            sanitize_url("youtube.com").as_deref(),
            Some("https://youtube.com")
        );
        assert_eq!(
            sanitize_url("https://www.google.com").as_deref(),
            Some("https://www.google.com")
        );
        assert_eq!(sanitize_url("https://evil.com & calc"), None);
        assert_eq!(sanitize_url("bad url with spaces"), None);
        assert_eq!(
            sanitize_url("https://www.youtube.com/watch?v=SecondMinecraftVideo"),
            None
        );
        assert!(sanitize_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ").is_some());
        assert_eq!(
            extract_youtube_search_query_loose(
                "User wants to search for Minecraft and open the second video"
            )
            .as_deref(),
            Some("https://www.youtube.com/results?search_query=Minecraft")
        );
        assert_eq!(
            extract_youtube_search_query_loose("ابحث عن ماينكرافت وافتح ثاني فيديو")
                .as_deref(),
            Some("https://www.youtube.com/results?search_query=%D9%85%D8%A7%D9%8A%D9%86%D9%83%D8%B1%D8%A7%D9%81%D8%AA")
        );
    }

    #[test]
    fn test_drag_path_deserialize() {
        let j = r#"{"type":"drag_path","points":[[400,400],[500,350],[600,400],[500,500],[400,400]]}"#;
        let a: Action = serde_json::from_str(j).unwrap();
        assert_eq!(a.summary(), "draw_path(5pts)");
        assert_eq!(a.last_click_norm(), Some((400, 400)));
    }

    #[test]
    fn test_blocked_hotkeys() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(is_blocked_hotkey(&s(&["win", "l"])));
        assert!(is_blocked_hotkey(&s(&["LWin", "L"])));
        assert!(is_blocked_hotkey(&s(&["ctrl", "alt", "delete"])));
        assert!(!is_blocked_hotkey(&s(&["ctrl", "l"])));
        assert!(!is_blocked_hotkey(&s(&["ctrl", "w"])));
        assert!(!is_blocked_hotkey(&s(&["alt", "left"])));
    }

    #[test]
    fn test_youtube_search_url_fix() {
        assert_eq!(
            sanitize_url("https://www.youtube.com/search?q=Minecraft").as_deref(),
            Some("https://www.youtube.com/results?search_query=Minecraft")
        );
    }

    #[test]
    fn test_try_fast_command() {
        let (a1, _, _) = try_fast_command("Open the YouTube and search for Minecraft.").unwrap();
        assert_eq!(
            a1[0].summary(),
            "open_url(https://www.youtube.com/results?search_query=Minecraft)"
        );

        let (a2, _, _) = try_fast_command("افتح اليوتيوب وابحث عن ماينكرافت").unwrap();
        assert!(a2[0]
            .summary()
            .starts_with("open_url(https://www.youtube.com/results?search_query="));

        let (a3, _, _) = try_fast_command("Open YouTube.").unwrap();
        assert_eq!(a3[0].summary(), "open_url(https://www.youtube.com)");

        let (a4, _, _) = try_fast_command("go to the settings for this device").unwrap();
        assert_eq!(a4[0].summary(), "open_app(settings)");

        let (a5, _, _) = try_fast_command("افتح الإعدادات").unwrap();
        assert_eq!(a5[0].summary(), "open_app(settings)");

        let (a6, _, _) = try_fast_command("افتح الرسام").unwrap();
        assert_eq!(a6[0].summary(), "open_app(mspaint)");

        assert!(try_fast_command("open paint and draw a circle").is_none());
        assert!(
            try_fast_command("open youtube and search for minecraft and open the first video")
                .is_none()
        );

        let (su1, _, _) = try_fast_command("Scroll up.").unwrap();
        assert_eq!(su1[0].summary(), "scroll(4)");
        let (su2, _, _) = try_fast_command("Go up.").unwrap();
        assert_eq!(su2[0].summary(), "scroll(4)");
        let (su3, _, _) = try_fast_command("اطلع فوق").unwrap();
        assert_eq!(su3[0].summary(), "scroll(4)");

        let (sd1, _, _) = try_fast_command("Scroll down.").unwrap();
        assert_eq!(sd1[0].summary(), "scroll(-4)");
        let (sd2, _, _) = try_fast_command("down one time.").unwrap();
        assert_eq!(sd2[0].summary(), "scroll(-4)");
        let (sd3, _, _) = try_fast_command("انزل تحت").unwrap();
        assert_eq!(sd3[0].summary(), "scroll(-4)");

        assert!(try_fast_command("scroll down until you see comments").is_none());
    }

    #[test]
    fn virtual_desktop_abs_maps_secondary_monitors() {
        let virt = [-1920, 0, 2560, 1440];
        let left_mon = [-1920, 0, 0, 1080];
        let right_mon = [0, 0, 2560, 1440];
        let (lx, ly) = norm_to_virtual_abs_in(500, 500, left_mon, virt);
        let (rx, ry) = norm_to_virtual_abs_in(500, 500, right_mon, virt);
        assert!(lx < rx, "left monitor center ({lx}) must be left of primary center ({rx})");
        assert!(ly < ry, "1080p center ({ly}) must be above 1440p center ({ry})");
        // Verify edges map inside [0..=65535]
        let (l0, t0) = norm_to_virtual_abs_in(0, 0, left_mon, virt);
        let (r1, b1) = norm_to_virtual_abs_in(1000, 1000, right_mon, virt);
        assert_eq!((l0, t0, r1, b1), (0, 0, 65535, 65535));
    }
}
