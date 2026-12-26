//! The line under the floating bar where a command is written. It opens from the keyboard button of the bar, takes the
//! keyboard only while it is open, and gives it back to the program that had it, so that the command is meant for that one.
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DrawTextW, GetDC, GetMonitorInfoW, InvalidateRect, MonitorFromWindow, ReleaseDC, SelectObject, SetBkColor,
    SetBkMode, SetTextColor, SetWindowRgn, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_RTLREADING, DT_SINGLELINE, DT_VCENTER, HBRUSH, HDC, HFONT, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_A, VK_CONTROL, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetForegroundWindow, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, IsWindow, LoadCursorW,
    RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowDisplayAffinity, SetWindowPos, SetWindowTextW, ShowWindow, ES_AUTOHSCROLL,
    HMENU, HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE, SW_HIDE, SW_SHOW, WDA_EXCLUDEFROMCAPTURE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_CHAR, WM_CLEAR, WM_CTLCOLOREDIT, WM_CUT, WM_PASTE, WM_UNDO,
    WM_KEYDOWN, WM_PAINT, WM_SETFONT, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_EX_RIGHT, WS_EX_RTLREADING, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

// Sizes at 100% display scale
const WIDTH: f32 = 380.0;
const HEIGHT: f32 = 42.0;
const SIDE: f32 = 14.0;
const LINE: f32 = 24.0;
// 0x00BBGGRR
const BACK: COLORREF = COLORREF(0x0044_2A1C);
const EDGE: COLORREF = COLORREF(0x00BE_876E);
const INK: COLORREF = COLORREF(0x00FF_FFFF);
const FAINT: COLORREF = COLORREF(0x00B9_9A8C);
const EM_GETSEL: u32 = 0x00B0;
const EM_SETSEL: u32 = 0x00B1;
/// Written nothing for so long while the agent waits for the keyboard: the agent goes on.
const PATIENCE: Duration = Duration::from_secs(20);

static BOX: AtomicIsize = AtomicIsize::new(0);
/// The line in use, one of the two: from the right for Arabic, from the left for the rest. Windows does not let one line
/// change its side while it is written in.
static EDIT: AtomicIsize = AtomicIsize::new(0);
static LINES: [AtomicIsize; 2] = [AtomicIsize::new(0), AtomicIsize::new(0)];
static FONT: AtomicIsize = AtomicIsize::new(0);
static BRUSH: AtomicIsize = AtomicIsize::new(0);
/// The window that had the keyboard before.
static BEFORE: AtomicIsize = AtomicIsize::new(0);
static OPEN: AtomicBool = AtomicBool::new(false);
static GIVE_WAY: AtomicBool = AtomicBool::new(false);
static SENT: AtomicU32 = AtomicU32::new(0);
static TEXT: Mutex<Option<String>> = Mutex::new(None);
static LAST_KEY: Mutex<Option<Instant>> = Mutex::new(None);

fn handle(h: &AtomicIsize) -> HWND {
    HWND(h.load(Ordering::Relaxed) as *mut _)
}

pub fn is_open() -> bool {
    OPEN.load(Ordering::SeqCst)
}

/// What was written and sent, once.
pub fn take_sent() -> Option<String> {
    TEXT.lock().unwrap().take()
}

/// Before every key and click of the agent: while the user writes here, they would land in this line. False when a new
/// command was sent in the meantime or the work was stopped, so the old one does nothing any more. Blocking.
pub fn wait_for_user(stop: &AtomicBool) -> bool {
    if !is_open() {
        return true;
    }
    let sent = SENT.load(Ordering::SeqCst);
    while is_open() {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        if LAST_KEY.lock().unwrap().is_none_or(|t| t.elapsed() > PATIENCE) {
            GIVE_WAY.store(true, Ordering::Relaxed);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    // The window from before is only just getting the keyboard back
    std::thread::sleep(Duration::from_millis(80));
    SENT.load(Ordering::SeqCst) == sent
}

/// Arabic from the right, everything else from the left; empty like the rest of the app.
fn from_right(text: &str) -> bool {
    text.chars().find(|c| c.is_alphabetic()).is_none_or(|c| crate::ollama::script_of(&c.to_string()) == Some(crate::ollama::Language::Ar))
}

unsafe fn written() -> String {
    let edit = handle(&EDIT);
    let mut buf = vec![0u16; GetWindowTextLengthW(edit).max(0) as usize + 1];
    let n = GetWindowTextW(edit, &mut buf).max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

unsafe fn set_side() {
    let text = written();
    let (old, new) = (handle(&EDIT), handle(&LINES[usize::from(!from_right(&text))]));
    if new == old || new.0.is_null() {
        return;
    }
    let (mut from, mut to) = (0u32, 0u32);
    SendMessageW(old, EM_GETSEL, WPARAM(&mut from as *mut _ as usize), LPARAM(&mut to as *mut _ as isize));
    EDIT.store(new.0 as isize, Ordering::Relaxed);
    let _ = SetWindowTextW(new, &windows::core::HSTRING::from(text));
    SendMessageW(new, EM_SETSEL, WPARAM(from as usize), LPARAM(to as isize));
    let _ = ShowWindow(new, SW_SHOW);
    if is_open() {
        let _ = SetFocus(new);
    }
    let _ = ShowWindow(old, SW_HIDE);
}

unsafe fn close(give_back: bool) {
    if !OPEN.swap(false, Ordering::SeqCst) {
        return;
    }
    let before = handle(&BEFORE);
    if give_back && !before.0.is_null() && IsWindow(before).as_bool() {
        let _ = SetForegroundWindow(before);
    }
    let _ = ShowWindow(handle(&BOX), SW_HIDE);
}

unsafe fn send() {
    let text = written().trim().to_string();
    if !text.is_empty() {
        *TEXT.lock().unwrap() = Some(text);
        SENT.fetch_add(1, Ordering::SeqCst);
        let _ = SetWindowTextW(handle(&EDIT), w!(""));
        set_side();
    }
    close(true);
}

/// The button of the bar. What was written and not sent is still there the next time.
pub unsafe fn toggle() {
    if is_open() {
        return close(true);
    }
    let hwnd = handle(&BOX);
    if hwnd.0.is_null() {
        return;
    }
    BEFORE.store(GetForegroundWindow().0 as isize, Ordering::Relaxed);
    *LAST_KEY.lock().unwrap() = Some(Instant::now());
    GIVE_WAY.store(false, Ordering::Relaxed);
    OPEN.store(true, Ordering::SeqCst);
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(handle(&EDIT));
}

/// Every frame of the bar: stays under it, or above it in the lower half of the screen.
pub unsafe fn follow(bar: HWND, wanted: bool) {
    if !is_open() {
        return;
    }
    if GIVE_WAY.swap(false, Ordering::Relaxed) || !wanted {
        return close(true);
    }
    let hwnd = handle(&BOX);
    let (mut b, mut r) = (RECT::default(), RECT::default());
    let mut m = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetWindowRect(bar, &mut b).is_err() || GetWindowRect(hwnd, &mut r).is_err() || !GetMonitorInfoW(MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST), &mut m).as_bool() {
        return;
    }
    let (w, h, s) = (r.right - r.left, r.bottom - r.top, m.rcWork);
    let x = ((b.left + b.right - w) / 2).clamp(s.left, (s.right - w).max(s.left));
    // The bar's window has a margin for its shadow, so the two nearly touch
    let above = b.top > (s.top + s.bottom) / 2;
    let y = if above { b.top - h } else { b.bottom };
    if (x, y) != (r.left, r.top) {
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
    }
}

unsafe extern "system" fn box_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CTLCOLOREDIT => {
            let dc = HDC(wp.0 as *mut _);
            SetTextColor(dc, INK);
            SetBkColor(dc, BACK);
            LRESULT(BRUSH.load(Ordering::Relaxed))
        }
        // The user clicked somewhere else: that window has the keyboard now
        WM_ACTIVATE if wp.0 & 0xFFFF == 0 => {
            close(false);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn edit_proc(edit: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
    // A letter that was on its way while the lines changed places
    if msg == WM_CHAR && edit != handle(&EDIT) {
        return SendMessageW(handle(&EDIT), msg, wp, lp);
    }
    match msg {
        WM_KEYDOWN => {
            *LAST_KEY.lock().unwrap() = Some(Instant::now());
            let key = wp.0 as u16;
            if key == VK_RETURN.0 {
                send();
                return LRESULT(0);
            }
            if key == VK_ESCAPE.0 {
                close(true);
                return LRESULT(0);
            }
            if key == VK_A.0 && GetKeyState(VK_CONTROL.0 as i32) < 0 {
                SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
                return LRESULT(0);
            }
        }
        // Enter, Escape and ctrl+a would only beep
        WM_CHAR if [13, 27, 1].contains(&wp.0) => return LRESULT(0),
        WM_PAINT => {
            let done = DefSubclassProc(edit, msg, wp, lp);
            if GetWindowTextLengthW(edit) == 0 {
                let dc = GetDC(edit);
                let old = SelectObject(dc, HGDIOBJ(FONT.load(Ordering::Relaxed) as *mut _));
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, FAINT);
                let mut r = RECT::default();
                let _ = GetClientRect(edit, &mut r);
                r.right -= 4;
                let mut hint: Vec<u16> = crate::say::t("اكتب الأمر واضغط Enter", "Type a command and press Enter").encode_utf16().collect();
                let side = if crate::say::english() { DT_LEFT } else { DT_RIGHT | DT_RTLREADING };
                DrawTextW(dc, &mut hint, &mut r, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | side);
                SelectObject(dc, old);
                ReleaseDC(edit, dc);
            }
            return done;
        }
        WM_CHAR | WM_PASTE | WM_CUT | WM_CLEAR | WM_UNDO => {}
        _ => return DefSubclassProc(edit, msg, wp, lp),
    }
    let done = DefSubclassProc(edit, msg, wp, lp);
    set_side();
    if GetWindowTextLengthW(edit) <= 1 {
        // The hint goes and comes with the first letter
        let _ = InvalidateRect(edit, None, true);
    }
    done
}

/// Made once by the thread of the bar, which also handles its messages.
pub unsafe fn create(instance: HINSTANCE, scale: f32) {
    let px = |v: f32| (v * scale).round() as i32;
    let brush: HBRUSH = CreateSolidBrush(BACK);
    BRUSH.store(brush.0 as isize, Ordering::Relaxed);
    let class = WNDCLASSW {
        lpfnWndProc: Some(box_proc),
        hInstance: instance,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hbrBackground: brush,
        lpszClassName: w!("SkyRustAsk"),
        ..Default::default()
    };
    RegisterClassW(&class);
    let Ok(hwnd) = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        w!("SkyRustAsk"),
        w!("SkyRust"),
        WS_POPUP | WS_CLIPCHILDREN,
        0,
        0,
        px(WIDTH),
        px(HEIGHT),
        None,
        None,
        instance,
        None,
    ) else {
        return;
    };
    let round = DWMWCP_ROUND;
    let rounded = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as *const _, std::mem::size_of_val(&round) as u32);
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &EDGE as *const _ as *const _, 4);
    if rounded.is_err() {
        // Windows 10 has no round corners of its own
        SetWindowRgn(hwnd, CreateRoundRectRgn(0, 0, px(WIDTH) + 1, px(HEIGHT) + 1, px(16.0), px(16.0)), false);
    }
    if std::env::var_os("SKYRUST_SHOW_BAR_IN_CAPTURE").is_none() {
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    }
    let font: HFONT = CreateFontW(-px(16.0), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, w!("Segoe UI"));
    FONT.store(font.0 as isize, Ordering::Relaxed);
    let sides = [(WINDOW_EX_STYLE(WS_EX_RIGHT.0 | WS_EX_RTLREADING.0), WS_VISIBLE), (WINDOW_EX_STYLE(0), WINDOW_STYLE(0))];
    for (line, (side, shown)) in LINES.iter().zip(sides) {
        let Ok(edit) = CreateWindowExW(
            side,
            w!("EDIT"),
            w!(""),
            WS_CHILD | shown | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            px(SIDE),
            px((HEIGHT - LINE) / 2.0),
            px(WIDTH - 2.0 * SIDE),
            px(LINE),
            hwnd,
            HMENU::default(),
            instance,
            None,
        ) else {
            return;
        };
        SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        line.store(edit.0 as isize, Ordering::Relaxed);
        let _ = SetWindowSubclass(edit, Some(edit_proc), 1, 0);
    }
    EDIT.store(LINES[0].load(Ordering::Relaxed), Ordering::Relaxed);
    BOX.store(hwnd.0 as isize, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_language_from_its_own_side() {
        assert!(from_right("") && from_right("افتح YouTube") && from_right("123 افتح"));
        assert!(!from_right("open اليوتيوب") && !from_right("play"));
    }

    #[test]
    fn the_agent_waits_while_the_user_writes() {
        let go = AtomicBool::new(false);
        assert!(wait_for_user(&go), "closed: nothing to wait for");
        *LAST_KEY.lock().unwrap() = Some(Instant::now());
        for (sent, goes_on) in [(true, false), (false, true)] {
            OPEN.store(true, Ordering::SeqCst);
            let user = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(120));
                SENT.fetch_add(u32::from(sent), Ordering::SeqCst);
                OPEN.store(false, Ordering::SeqCst);
            });
            let t = Instant::now();
            assert_eq!(wait_for_user(&go), goes_on, "a new command ends the old one");
            assert!(t.elapsed() >= Duration::from_millis(100));
            user.join().unwrap();
        }
        // Stopped while it waits
        OPEN.store(true, Ordering::SeqCst);
        assert!(!wait_for_user(&AtomicBool::new(true)));
        OPEN.store(false, Ordering::SeqCst);
    }
}
