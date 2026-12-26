//! Works on one open program only, like sharing one window instead of the whole screen. Everything else is black in
//! the pictures, has no names, and gets no click and no key.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, ShowWindow, WindowFromPoint, GA_ROOT, GA_ROOTOWNER, SW_RESTORE,
};

#[derive(Debug, Clone)]
struct Only {
    hwnd: isize,
    pid: u32,
    thread: u32,
    /// Folders and Store apps share one process with others: there it is this very window.
    shared: bool,
    name: String,
}

static ONLY: RwLock<Option<Only>> = RwLock::new(None);
/// Something outside of the program was wanted and left alone.
static REFUSED: AtomicBool = AtomicBool::new(false);

fn owner(w: HWND) -> (u32, u32) {
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(w, Some(&mut pid)) };
    (pid, thread)
}

pub fn shares_process(exe: &str) -> bool {
    matches!(exe, "explorer" | "applicationframehost")
}

/// `None`: the whole computer. False when that window is gone already.
pub fn choose(window: Option<isize>) -> bool {
    let new = match window {
        None => None,
        Some(w) => {
            let Some(p) = crate::uia::programs().into_iter().find(|p| p.0 == w) else { return false };
            let (pid, thread) = owner(HWND(w as *mut _));
            Some(Only { hwnd: w, pid, thread, shared: shares_process(&p.2), name: p.1 })
        }
    };
    *ONLY.write().unwrap() = new;
    REFUSED.store(false, Ordering::Relaxed);
    crate::uia::forget_ahead();
    true
}

fn chosen() -> Option<Only> {
    ONLY.read().unwrap().clone()
}

pub fn on() -> bool {
    ONLY.read().unwrap().is_some()
}

/// The program as it was called when it was chosen, or as its window is called now.
pub fn name() -> Option<String> {
    let o = chosen()?;
    Some(crate::uia::programs().into_iter().find(|p| p.0 == o.hwnd).map_or(o.name, |p| p.1))
}

pub fn window() -> Option<isize> {
    let o = chosen()?;
    let first = HWND(o.hwnd as *mut _);
    if unsafe { IsWindow(first) }.as_bool() && owner(first).0 == o.pid {
        return Some(o.hwnd);
    }
    // Its first window was closed, another one of the same program is still there
    (!o.shared).then(|| crate::uia::programs().into_iter().map(|p| p.0).find(|w| owner(HWND(*w as *mut _)).0 == o.pid)).flatten()
}

pub fn gone() -> bool {
    on() && window().is_none()
}

/// Computes `(only_name, only_gone)` from an already-enumerated list of open programs,
/// avoiding duplicate `EnumWindows` / `OpenProcess` scans during `/api/status`.
pub fn status_from(programs: &[(isize, String, String)]) -> (String, bool) {
    let Some(o) = chosen() else {
        return (String::new(), false);
    };
    let Some(w) = window() else {
        return (o.name, true);
    };
    let name = programs
        .iter()
        .find(|p| p.0 == w)
        .map_or(o.name, |p| p.1.clone());
    (name, false)
}

fn belongs(o: &Only, w: HWND) -> bool {
    let (root, top) = unsafe { (GetAncestor(w, GA_ROOT), GetAncestor(w, GA_ROOTOWNER)) };
    if [w, root, top].iter().any(|x| x.0 as isize == o.hwnd) {
        return true;
    }
    let (pid, thread) = owner(w);
    if !o.shared {
        return pid == o.pid;
    }
    // The menu of a right click has no owner
    let mut buf = [0u16; 32];
    let n = unsafe { GetClassNameW(w, &mut buf) }.max(0) as usize;
    (pid, thread) == (o.pid, o.thread) && String::from_utf16_lossy(&buf[..n]) == "#32768"
}

/// Whether this window may be seen and touched.
pub fn allows(window: isize) -> bool {
    chosen().is_none_or(|o| belongs(&o, HWND(window as *mut _)))
}

pub fn front() -> bool {
    allows(unsafe { GetForegroundWindow() }.0 as isize)
}

/// Before every key and click: they go to whatever is in front, and that may have changed in the meantime.
pub fn lets_press(mouse: bool) -> bool {
    if !on() {
        return true;
    }
    let mut at = POINT::default();
    let ok = front() && (!mouse || unsafe { GetCursorPos(&mut at) }.is_ok() && allows(unsafe { WindowFromPoint(at) }.0 as isize));
    if !ok {
        REFUSED.store(true, Ordering::Relaxed);
    }
    ok
}

/// Starting programs, opening folders and settings: only with the whole computer.
pub fn may_leave() -> bool {
    if on() {
        REFUSED.store(true, Ordering::Relaxed);
    }
    !on()
}

/// Keys that lead out of a program.
pub fn leaves(keys: &[String]) -> bool {
    let has = |list: &[&str]| keys.iter().any(|k| list.contains(&k.trim().to_lowercase().as_str()));
    has(&["win", "windows", "super", "meta", "lwin", "rwin", "cmd", "printscreen"]) || has(&["alt"]) && has(&["tab", "esc", "escape"]) || has(&["ctrl", "control"]) && has(&["esc", "escape"])
}

/// Whether something was left alone since the last time this was asked.
pub fn refused() -> bool {
    REFUSED.swap(false, Ordering::Relaxed)
}

pub fn was_refused() -> bool {
    REFUSED.load(Ordering::Relaxed)
}

/// Brings the program to the front, also from the taskbar. False when it is closed. Blocking.
pub fn come_forward() -> bool {
    let Some(w) = window() else { return !on() };
    if front() {
        return true;
    }
    unsafe {
        if IsIconic(HWND(w as *mut _)).as_bool() {
            let _ = ShowWindow(HWND(w as *mut _), SW_RESTORE);
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    crate::uia::focus_window(w);
    true
}

/// The windows from front to back: whether they belong to the program, and where they are.
fn layers(o: &Only) -> Vec<(bool, [i32; 4])> {
    unsafe extern "system" fn each(w: HWND, data: LPARAM) -> BOOL {
        (*(data.0 as *mut Vec<HWND>)).push(w);
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize)) };
    let me = std::process::id();
    all.into_iter()
        .filter(|w| unsafe { IsWindowVisible(*w).as_bool() && !IsIconic(*w).as_bool() } && !crate::uia::is_phantom_window(w.0 as isize) && owner(*w).0 != me)
        .filter_map(|w| {
            let mut r = RECT::default();
            unsafe {
                // Without the shadow around it
                if DwmGetWindowAttribute(w, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32).is_err() {
                    GetWindowRect(w, &mut r).ok()?;
                }
            }
            Some((belongs(o, w), [r.left, r.top, r.right, r.bottom]))
        })
        .collect()
}

/// Blackens what is not the program in a picture of the screen that begins at `at`. What covers the program is black too.
pub fn cover(bgra: &mut [u8], at: (i32, i32), size: (i32, i32)) {
    if let Some(o) = chosen() {
        blacken(bgra, at, size, &layers(&o));
    }
}

fn blacken(bgra: &mut [u8], at: (i32, i32), size: (i32, i32), layers: &[(bool, [i32; 4])]) {
    let (w, h) = (size.0.max(0) as usize, size.1.max(0) as usize);
    let mut keep = vec![false; w * h];
    for (ours, r) in layers.iter().rev() {
        let (x0, x1) = ((r[0] - at.0).clamp(0, size.0) as usize, (r[2] - at.0).clamp(0, size.0) as usize);
        let (y0, y1) = ((r[1] - at.1).clamp(0, size.1) as usize, (r[3] - at.1).clamp(0, size.1) as usize);
        for y in y0..y1 {
            if x0 < x1 {
                keep[y * w + x0..y * w + x1].fill(*ours);
            }
        }
    }
    for (px, k) in bgra.chunks_exact_mut(4).zip(keep) {
        if !k {
            px[..3].fill(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_program_is_seen() {
        // 4 x 2, a picture that begins at (10, 10): the program on the left, a chat over its second column
        let mut p = vec![9u8; 4 * 2 * 4];
        blacken(&mut p, (10, 10), (4, 2), &[(false, [11, 10, 12, 20]), (true, [0, 0, 13, 11]), (false, [0, 0, 99, 99])]);
        let seen: Vec<bool> = p.chunks(4).map(|c| c[0] == 9).collect();
        assert_eq!(seen, [true, false, true, false, false, false, false, false]);
        blacken(&mut p, (10, 10), (4, 2), &[]);
        assert!(p.chunks(4).all(|c| c[0] == 0));
    }

    #[test]
    fn keys_that_lead_away() {
        let k = |t: &str| leaves(&t.split('+').map(String::from).collect::<Vec<_>>());
        assert!(k("win") && k("win+d") && k("alt+Tab") && k("ctrl+esc") && k("ctrl+shift+esc"));
        assert!(!k("ctrl+tab") && !k("alt+left") && !k("escape") && !k("ctrl+s"));
    }

    #[test]
    fn the_whole_computer_by_default() {
        assert!(!on() && !gone() && allows(1) && lets_press(true) && may_leave());
        assert!(!choose(Some(1)) && !on());
    }

    /// `SKYRUST_ONLY_TITLE`: a small window of the tester behind another one. Presses nothing, starts nothing.
    #[test]
    #[ignore]
    fn nothing_beside_the_program() {
        use crate::input::{Action, CursorSpeed, InputController, MotionProfile};
        use crate::ollama::Urgency;
        let title = std::env::var("SKYRUST_ONLY_TITLE").unwrap();
        let w = crate::uia::programs().into_iter().find(|p| p.1 == title).unwrap().0;
        assert!(front() && choose(Some(w)));
        assert!(!front() && !lets_press(false) && !lets_press(true) && refused());
        assert!(crate::screen::foreground_title().is_empty() && crate::uia::taskbar().is_empty());
        assert_eq!(crate::uia::window_ids(), [w]);
        let profile = MotionProfile { is_game: false, urgency: Urgency::Normal, speed: CursorSpeed::Normal, is_precision: false };
        let mut hand = InputController::new();
        for a in [Action::OpenApp { app: "notepad".into() }, Action::Hotkey { keys: vec!["win".into(), "d".into()] }] {
            hand.execute(&a, profile, &AtomicBool::new(false));
            assert!(refused());
        }
        assert!(come_forward() && front() && lets_press(false) && !refused());
        assert_eq!(crate::screen::foreground_title(), title);
        assert!(choose(None) && may_leave());
    }
}