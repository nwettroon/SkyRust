//! Minecraft's own full screen draws past Windows, so nothing can be shown over it. The same picture in a window
//! without borders over the whole screen leaves room for the floating bar.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId, IsZoomed, SetForegroundWindow, SetWindowLongW, SetWindowPos,
    ShowWindow, GWL_STYLE, SWP_FRAMECHANGED, SWP_NOZORDER, SWP_SHOWWINDOW, SW_RESTORE, WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU,
    WS_THICKFRAME,
};

/// The user's choice.
pub static ON: AtomicBool = AtomicBool::new(true);
static BUSY: AtomicBool = AtomicBool::new(false);
/// The process whose window was made borderless.
static MADE: AtomicU32 = AtomicU32::new(0);
/// Attempts that did not work out: a game with other keys is left alone.
static FAILED: AtomicU32 = AtomicU32::new(0);

pub fn exclusive() -> bool {
    unsafe { SHQueryUserNotificationState().is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN) }
}

fn title(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn is_minecraft(title: &str) -> bool {
    let t = title.trim().to_lowercase();
    t.starts_with("minecraft") && !t.contains("launcher") && !crate::intent::is_browser_title(title)
}

/// Whether this window can be helped.
pub fn can_help(handle: isize) -> bool {
    ON.load(Ordering::Relaxed) && !BUSY.load(Ordering::Relaxed) && FAILED.load(Ordering::Relaxed) < 2 && is_minecraft(&title(HWND(handle as *mut _)))
}

pub enum Done {
    /// Now over the whole screen without borders.
    Borderless,
    /// It was already so, and the user pressed F11 to get an ordinary window.
    Window,
    Failed,
}

/// Blocking, up to a few seconds. Only for the window in front.
pub fn help(handle: isize) -> Done {
    if BUSY.swap(true, Ordering::SeqCst) {
        return Done::Failed;
    }
    let done = change(HWND(handle as *mut _));
    match done {
        Done::Failed => FAILED.fetch_add(1, Ordering::Relaxed),
        _ => FAILED.swap(0, Ordering::Relaxed),
    };
    BUSY.store(false, Ordering::SeqCst);
    done
}

fn change(hwnd: HWND) -> Done {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if GetForegroundWindow() != hwnd || pid == 0 {
            return Done::Failed;
        }
    }
    crate::input::press_f11();
    let mut left = false;
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(100));
        if !exclusive() {
            left = true;
            break;
        }
    }
    if !left {
        return Done::Failed;
    }
    std::thread::sleep(Duration::from_millis(700));
    if MADE.swap(0, Ordering::Relaxed) == pid {
        return Done::Window;
    }
    // Older versions make a new window when they leave full screen
    let Some(hwnd) = crate::uia::window_of(pid).map(|h| HWND(h as *mut _)) else { return Done::Failed };
    unsafe {
        if IsZoomed(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let mut m = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut m).as_bool() {
            return Done::Failed;
        }
        let frame = (WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU).0 as i32;
        SetWindowLongW(hwnd, GWL_STYLE, GetWindowLongW(hwnd, GWL_STYLE) & !frame);
        let r = m.rcMonitor;
        // One line more than the screen: a window of exactly its size is taken for full screen again by graphics drivers
        if SetWindowPos(hwnd, HWND::default(), r.left, r.top, r.right - r.left, r.bottom - r.top + 1, SWP_FRAMECHANGED | SWP_NOZORDER | SWP_SHOWWINDOW).is_err() {
            return Done::Failed;
        }
        let _ = SetForegroundWindow(hwnd);
    }
    MADE.store(pid, Ordering::Relaxed);
    Done::Borderless
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_game_itself() {
        assert!(super::is_minecraft("Minecraft 1.8.9"));
        assert!(super::is_minecraft("Minecraft* 1.20.1 - Singleplayer"));
        for t in ["Minecraft Launcher", "Minecraft videos - YouTube - Google Chrome", "SkyRust"] {
            assert!(!super::is_minecraft(t), "{t}");
        }
    }
}
