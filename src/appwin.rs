//! Keeps SkyRust's own window out of the way while the agent looks at or controls the screen.

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow,
    SetWindowDisplayAffinity, ShowWindowAsync, SW_MINIMIZE, SW_RESTORE, WDA_EXCLUDEFROMCAPTURE,
    WDA_NONE,
};

/// The same in both languages: the window is found by it.
pub const TITLE: &str = "SkyRust — AI Control";

/// The app window of this process; `None` when running without a window.
fn own_window() -> Option<HWND> {
    let title = HSTRING::from(TITLE);
    let mut prev = HWND::default();
    // Another copy of SkyRust may have a window with the same title
    loop {
        unsafe {
            prev = FindWindowExW(None, prev, PCWSTR::null(), &title).ok()?;
            let mut pid = 0;
            GetWindowThreadProcessId(prev, Some(&mut pid));
            if pid == std::process::id() {
                return Some(prev);
            }
        }
    }
}

pub fn is_minimized() -> bool {
    own_window().is_some_and(|h| unsafe { IsIconic(h).as_bool() && IsWindowVisible(h).as_bool() })
}

/// A game or video of another program fills the whole screen. Returns its window.
pub fn full_screen_in_front() -> Option<isize> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowRect};
    unsafe {
        let front = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(front, Some(&mut pid));
        if front.0.is_null() || pid == std::process::id() {
            return None;
        }
        let mut buf = [0u16; 64];
        let n = GetClassNameW(front, &mut buf).max(0) as usize;
        if matches!(String::from_utf16_lossy(&buf[..n]).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "XamlExplorerHostIslandWindow") {
            return None;
        }
        let mut r = RECT::default();
        let mut m = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetWindowRect(front, &mut r).ok()?;
        if !GetMonitorInfoW(MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST), &mut m).as_bool() {
            return None;
        }
        let s = m.rcMonitor;
        (r.left <= s.left && r.top <= s.top && r.right >= s.right && r.bottom >= s.bottom).then_some(front.0 as isize)
    }
}

/// The floating bar stands in for the window: when that is minimized or behind a full-screen game.
pub fn bar_wanted() -> bool {
    is_minimized() || (own_window().is_some() && full_screen_in_front().is_some())
}

/// Minimizes the window so commands reach the app behind it. True if it was in the way.
pub fn step_aside() -> bool {
    let Some(hwnd) = own_window() else { return false };
    unsafe {
        if IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
    }
    true
}

/// Leaves the window on the user's screen but invisible to screenshots.
pub fn hide_from_capture(hidden: bool) {
    if let Some(hwnd) = own_window() {
        let affinity = if hidden { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
        unsafe {
            let _ = SetWindowDisplayAffinity(hwnd, affinity);
        }
    }
}

pub fn show() -> bool {
    let Some(hwnd) = own_window() else { return false };
    unsafe {
        let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
    }
    true
}
