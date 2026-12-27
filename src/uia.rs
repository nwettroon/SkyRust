//! Reads the real names and positions of on-screen elements from Windows UI Automation, so files,
//! links and buttons are clicked exactly instead of being estimated from a picture.

use std::time::{Duration, Instant};
use windows::core::{Interface, BSTR, PWSTR, VARIANT};
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, SetForegroundWindow, IsWindow, PostMessageW, SendMessageTimeoutW, GetWindowTextW, IsIconic,
    IsWindowVisible, WindowFromPoint, GA_ROOT, GWL_EXSTYLE, SMTO_ABORTIFHUNG, WM_CLOSE, WM_NCHITTEST, WS_EX_TRANSPARENT,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// File, folder or desktop icon: opens with a double click.
    File,
    Link,
    /// A bar with a handle that is dragged.
    Slider,
    /// A box text can be typed into.
    Field,
    Control,
}

#[derive(Debug, Clone)]
pub struct UiItem {
    pub name: String,
    pub url: String,
    pub kind: ItemKind,
    /// Visible part, in screen pixels: left, top, right, bottom.
    pub rect: [i32; 4],
}

impl UiItem {
    pub fn center_px(&self) -> (i32, i32) {
        (
            (self.rect[0] + self.rect[2]) / 2,
            (self.rect[1] + self.rect[3]) / 2,
        )
    }

    /// Center on the 0..1000 grid used by click actions, relative to the active monitor.
    pub fn center_norm(&self) -> (i32, i32) {
        let (x, y) = self.center_px();
        crate::screen::px_to_norm(x, y)
    }
}

#[derive(Debug, Clone)]
pub struct UiWindow {
    pub title: String,
    pub items: Vec<UiItem>,
    /// Desktop icons hidden behind other windows.
    pub covered: Vec<UiItem>,
    /// Interactive icon/input controls without accessible text labels (for Set-of-Marks).
    pub unnamed: Vec<UiItem>,
}

struct TopWindow {
    hwnd: HWND,
    title: String,
    is_shell: bool,
    is_desktop: bool,
}

/// Suspended Store apps and click-through overlays report as visible although nobody can use them.
unsafe fn is_phantom(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    let _ = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut _,
        std::mem::size_of::<u32>() as u32,
    );
    cloaked != 0 || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 != 0
}

unsafe extern "system" fn enum_proc(hwnd: HWND, data: LPARAM) -> BOOL {
    let (list, minimized) = &mut *(data.0 as *mut (Vec<TopWindow>, bool));
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() != *minimized || is_phantom(hwnd) {
        return true.into();
    }
    let mut buf = [0u16; 512];
    let n = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
    let title = String::from_utf16_lossy(&buf[..n]);
    let n = GetClassNameW(hwnd, &mut buf).max(0) as usize;
    let class = String::from_utf16_lossy(&buf[..n]);
    let is_desktop = matches!(class.as_str(), "Progman" | "WorkerW");
    let own = class.starts_with("SkyRust") || title.starts_with("SkyRust —") || title.contains("SkyRust — وكيل");
    let mut r = RECT::default();
    let big = *minimized || GetWindowRect(hwnd, &mut r).is_ok() && r.right - r.left > 120 && r.bottom - r.top > 80;
    if big && !own && (is_desktop || !title.is_empty()) {
        list.push(TopWindow {
            hwnd,
            title,
            is_shell: is_desktop || class == "CabinetWClass",
            is_desktop,
        });
    }
    true.into()
}

/// Visible windows from front to back, without SkyRust's own panel.
fn top_windows() -> Vec<TopWindow> {
    windows_that_are(false)
}

fn windows_that_are(minimized: bool) -> Vec<TopWindow> {
    let mut list: (Vec<TopWindow>, bool) = (Vec::new(), minimized);
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut list as *mut _ as isize));
    }
    // A trial must never touch the user's own windows: only those of these programs exist for it
    if let Some(only) = cfg!(debug_assertions).then(|| std::env::var("SKYRUST_TEST_WINDOWS").ok()).flatten() {
        list.0.retain(|w| {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(w.hwnd, Some(&mut pid)) };
            only.split(',').any(|o| o == pid.to_string() || o == format!("h{}", w.hwnd.0 as isize))
        });
    }
    list.0.retain(|w| crate::only::allows(w.hwnd.0 as isize));
    list.0
}

/// The open programs, each once: a window, what it is called, the program. Not SkyRust itself.
pub fn programs() -> Vec<(isize, String, String)> {
    let mut out: Vec<(isize, String, String)> = Vec::new();
    let mut seen = vec![std::process::id()];
    for minimized in [false, true] {
        let mut list: (Vec<TopWindow>, bool) = (Vec::new(), minimized);
        unsafe {
            let _ = EnumWindows(Some(enum_proc), LPARAM(&mut list as *mut _ as isize));
        }
        for w in list.0.into_iter().filter(|w| !w.is_desktop) {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(w.hwnd, Some(&mut pid)) };
            let exe = exe_name(w.hwnd);
            if !crate::only::shares_process(&exe) {
                if seen.contains(&pid) {
                    continue;
                }
                seen.push(pid);
            }
            out.push((w.hwnd.0 as isize, w.title, exe));
        }
    }
    out
}

pub fn program_of(window: isize) -> String {
    exe_name(HWND(window as *mut _))
}

pub fn is_phantom_window(window: isize) -> bool {
    unsafe { is_phantom(HWND(window as *mut _)) }
}

/// The minimized ones come last. "Close the Task Manager" did not find it down in the taskbar.
fn all_windows() -> Vec<TopWindow> {
    let mut all = top_windows();
    all.extend(windows_that_are(true));
    all.retain(|w| !w.is_desktop);
    all
}

/// Every window that can be arranged, from front to back and the minimized ones last: handle, title, program, minimized.
pub fn open_windows() -> Vec<(isize, String, String, bool)> {
    let of = |minimized: bool| windows_that_are(minimized).into_iter().filter(|w| !w.is_desktop).map(move |w| (w.hwnd.0 as isize, w.title, exe_name(w.hwnd), minimized));
    of(false).chain(of(true)).collect()
}

/// Handle and title of the window in front; `None` for the desktop and for SkyRust itself.
pub fn front_window() -> Option<(isize, String)> {
    let front = unsafe { GetForegroundWindow() };
    top_windows()
        .into_iter()
        .find(|w| w.hwnd == front && !w.is_desktop)
        .map(|w| (w.hwnd.0 as isize, w.title))
}

/// A game, a film or a presentation over the whole screen: the graphics card belongs to that.
pub fn front_fills_screen() -> bool {
    let front = unsafe { GetForegroundWindow() };
    let mut r = windows::Win32::Foundation::RECT::default();
    let m = crate::screen::monitor_of_window(front).unwrap_or_else(crate::screen::active_monitor_rect);
    let size = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(front, &mut r) };
    // The desktop itself is as large as the screen, and has no title
    size.is_ok()
        && r.left <= m[0]
        && r.top <= m[1]
        && r.right >= m[2]
        && r.bottom >= m[3]
        && front_window().is_some_and(|f| !f.1.is_empty())
}

/// The window in front if it belongs to this program: its place on the screen.
pub fn front_program(exe: &str) -> Option<[i32; 4]> {
    let front = unsafe { GetForegroundWindow() };
    if front.is_invalid() || !crate::only::front() || exe_name(front) != exe {
        return None;
    }
    let mut r = windows::Win32::Foundation::RECT::default();
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(front, &mut r) }.ok()?;
    Some([r.left, r.top, r.right, r.bottom])
}

/// File name of the program that owns a window, without ".exe".
fn exe_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(p);
        if ok.is_err() {
            return String::new();
        }
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]).to_lowercase();
    let file = path.rsplit('\\').next().unwrap_or("");
    file.trim_end_matches(".exe").to_string()
}

/// Whether this window is the one that gets keys and clicks now.
pub fn is_in_front(handle: isize) -> bool {
    unsafe { GetForegroundWindow().0 as isize == handle }
}

/// Without a frame and over the whole screen, the taskbar included. The desktop itself does not count.
pub fn fills_screen(handle: isize) -> bool {
    unsafe {
        let hwnd = HWND(handle as *mut _);
        let mut buf = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut buf).max(0) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        let mut r = RECT::default();
        let m = crate::screen::monitor_of_window(hwnd).unwrap_or_else(crate::screen::active_monitor_rect);
        !matches!(class.as_str(), "Progman" | "WorkerW")
            && !windows::Win32::UI::WindowsAndMessaging::IsZoomed(hwnd).as_bool()
            && GetWindowRect(hwnd, &mut r).is_ok()
            && r.left <= m[0]
            && r.top <= m[1]
            && r.right >= m[2]
            && r.bottom >= m[3]
    }
}

pub fn window_exists(handle: isize) -> bool {
    unsafe { IsWindow(HWND(handle as *mut _)).as_bool() }
}

/// Title and inside of a game's own window, without its frame and the taskbar.
fn game_window() -> Option<(String, Option<[i32; 4]>, String)> {
    let (_, title) = front_window()?;
    let mut r = RECT::default();
    let mut at = POINT::default();
    unsafe {
        let hwnd = GetForegroundWindow();
        windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut r).ok()?;
        if !windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut at).as_bool() {
            return None;
        }
    }
    let m = crate::screen::active_monitor_rect();
    let area = [at.x.max(m[0]), at.y.max(m[1]), (at.x + r.right).min(m[2]), (at.y + r.bottom).min(m[3])];
    let fits = area[2] - area[0] >= 400 && area[3] - area[1] >= 280;
    Some((title, fits.then_some(area), String::new()))
}

/// The web page in front: its title, where a game embedded in it is, and (when asked) its text.
/// Another program is a game of its own. Blocking.
pub fn game_page(with_text: bool) -> Option<(String, Option<[i32; 4]>, String)> {
    if !front_is_browser() {
        return game_window();
    }
    let (_, title) = front_window()?;
    unsafe {
        let hwnd = GetForegroundWindow();
        let uia = connect()?;
        let docs = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_DocumentControlTypeId.0)).ok()?;
        let cache = uia.CreateCacheRequest().ok()?;
        for p in [UIA_NamePropertyId, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId, UIA_IsOffscreenPropertyId] {
            cache.AddProperty(p).ok()?;
        }
        let found = uia.ElementFromHandle(hwnd).ok()?.FindAllBuildCache(TreeScope_Descendants, &docs, &cache).ok()?;
        let mut page: Option<(IUIAutomationElement, [i32; 4])> = None;
        let mut frames = Vec::new();
        let mut elements = Vec::new();
        for i in 0..found.Length().ok()? {
            let Ok(e) = found.GetElement(i) else { continue };
            let Ok(q) = e.CachedBoundingRectangle() else { continue };
            if e.CachedIsOffscreen().map(|v| v.as_bool()).unwrap_or(true) || q.right <= q.left || q.left < -5000 {
                continue;
            }
            let rect = [q.left, q.top, q.right, q.bottom];
            if page.is_none() {
                page = Some((e, rect));
                continue;
            }
            let label = format!("{} {}", e.CachedAutomationId().unwrap_or_default(), e.CachedName().unwrap_or_default());
            frames.push(crate::games::Frame { rect, label });
            elements.push(e);
        }
        let (root, page) = page?;
        let area = crate::games::game_frame(page, &frames);
        // Without the focus, space and the arrow keys scroll the page away from the game
        if let Some(a) = area {
            let inner = frames.iter().rposition(|f| (0..4).all(|k| (f.rect[k] - a[k]).abs() <= 2));
            if let Some(e) = inner.map(|i| &elements[i]).filter(|e| !e.CurrentHasKeyboardFocus().map(|f| f.as_bool()).unwrap_or(false)) {
                let _ = e.SetFocus();
            }
            // Partly scrolled away: bring all of it back, the next look finds it there
            let cut = frames.iter().position(|f| crate::games::is_cut(f.rect, a, page));
            if let Some(e) = cut.map(|i| &elements[i]) {
                if let Ok(p) = e.GetCurrentPatternAs::<windows::Win32::UI::Accessibility::IUIAutomationScrollItemPattern>(
                    windows::Win32::UI::Accessibility::UIA_ScrollItemPatternId,
                ) {
                    let _ = p.ScrollIntoView();
                }
            }
        }
        let text = if with_text {
            root.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                .and_then(|p| p.DocumentRange())
                .and_then(|r| r.GetText(40000))
                .map(|t| t.to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        Some((title, area, text))
    }
}

pub fn front_is_browser() -> bool {
    let exe = exe_name(unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() });
    matches!(exe.as_str(), "chrome" | "msedge" | "firefox" | "brave" | "opera" | "vivaldi")
}

/// Whether a click at this 0..1000 position would close a whole window, or press something in
/// SkyRust's own window. Models hit these by accident; "close X" never needs a click.
pub fn is_forbidden_click(x: i32, y: i32) -> bool {
    const HTCLOSE: usize = 20;
    let (px, py) = crate::screen::norm_to_px(x, y);
    let p = POINT { x: px, y: py };
    unsafe {
        let root = GetAncestor(WindowFromPoint(p), GA_ROOT);
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(root, &mut buf).max(0) as usize;
        if String::from_utf16_lossy(&buf[..n]).starts_with("SkyRust —") {
            return true;
        }
        let mut hit = 0usize;
        let at = LPARAM(((p.y as i16 as u16 as isize) << 16) | p.x as i16 as u16 as isize);
        SendMessageTimeoutW(root, WM_NCHITTEST, WPARAM(0), at, SMTO_ABORTIFHUNG, 200, Some(&mut hit));
        if hit == HTCLOSE {
            return true;
        }
        // The computer is reached over Wi-Fi: its switch in the Windows settings is never pressed
        if matches!(exe_name(root).as_str(), "systemsettings" | "applicationframehost" | "shellhost" | "shellexperiencehost") {
            let name = connect()
                .and_then(|uia| uia.ElementFromPoint(p).ok())
                .and_then(|e| e.CurrentName().ok())
                .map(|n| n.to_string().to_lowercase())
                .unwrap_or_default();
            if ["wi-fi", "wifi", "wlan", "airplane", "flight mode", "طائرة", "طيران", "واي فاي", "واي-فاي"].iter().any(|w| name.contains(w)) {
                return true;
            }
        }
        // Programs that draw their own title bar: a "Close" button right in a top corner
        let mut r = RECT::default();
        if GetWindowRect(root, &mut r).is_err() || p.y - r.top > 60 {
            return false;
        }
        let corner = p.x - r.left < 70 || r.right - p.x < 70;
        if !corner {
            return false;
        }
        let name = connect()
            .and_then(|uia| uia.ElementFromPoint(p).ok())
            .and_then(|e| e.CurrentName().ok())
            .map(|n| n.to_string().to_lowercase())
            .unwrap_or_default();
        name.starts_with("close") || name.starts_with("إغلاق") || name.starts_with("اغلاق")
    }
}

/// The window a "close ..." command means. `opened` is the window that appeared for the last file
/// SkyRust opened. When unsure this returns `None` rather than closing something else.
pub fn window_to_close(req: &crate::intent::CloseRequest, opened: isize) -> Option<(isize, String)> {
    let all = all_windows();
    let id = |w: &TopWindow| (w.hwnd.0 as isize, w.title.clone());
    if !req.names.is_empty() {
        let named = all
            .iter()
            .find(|w| crate::intent::names_window(&req.names, &w.title, &exe_name(w.hwnd)));
        return named.map(id);
    }
    if req.folder {
        return all.iter().find(|w| w.is_shell).map(id);
    }
    if req.file {
        return all
            .iter()
            .find(|w| w.hwnd.0 as isize == opened)
            .or_else(|| all.iter().find(|w| w.is_shell))
            .map(id);
    }
    front_window()
}

/// All windows a "close them" or "close the folders" means: folders, and what was opened for the user lately.
pub fn windows_to_close(req: &crate::intent::CloseRequest, opened: &[isize]) -> Vec<(isize, String)> {
    let ours = |w: &TopWindow| opened.contains(&(w.hwnd.0 as isize));
    let all = all_windows();
    if req.all && !req.names.is_empty() {
        return all
            .iter()
            .filter(|w| (!req.folder || w.is_shell) && crate::intent::names_window(&req.names, &w.title, &exe_name(w.hwnd)))
            .map(|w| (w.hwnd.0 as isize, w.title.clone()))
            .collect();
    }
    let mut list: Vec<&TopWindow> = all.iter().filter(|w| if req.folder { w.is_shell } else { ours(w) }).collect();
    if list.is_empty() && req.file {
        list = all.iter().filter(|w| w.is_shell).collect();
    }
    list.into_iter().map(|w| (w.hwnd.0 as isize, w.title.clone())).collect()
}

pub fn window_ids() -> Vec<isize> {
    all_windows().into_iter().map(|w| w.hwnd.0 as isize).collect()
}

/// The window of a process.
pub fn window_of(pid: u32) -> Option<isize> {
    top_windows().into_iter().map(|w| w.hwnd).find(|h| {
        let mut p = 0;
        unsafe { GetWindowThreadProcessId(*h, Some(&mut p)) };
        p == pid
    }).map(|h| h.0 as isize)
}

/// Whether a program runs as administrator; `None` when Windows does not tell, which it only does for those that do.
fn is_admin(pid: u32) -> bool {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::OpenProcessToken;
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return true };
        let mut token = HANDLE::default();
        let mut e = TOKEN_ELEVATION { TokenIsElevated: 1 };
        if OpenProcessToken(p, TOKEN_QUERY, &mut token).is_ok() {
            let mut n = 0;
            let _ = GetTokenInformation(token, TokenElevation, Some(&mut e as *mut _ as *mut _), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut n);
            let _ = CloseHandle(token);
        }
        let _ = CloseHandle(p);
        e.TokenIsElevated != 0
    }
}

/// Runs as administrator while SkyRust does not: Windows then throws away its clicks, keys and requests to close.
pub fn out_of_reach(handle: isize) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(HWND(handle as *mut _), Some(&mut pid)) };
    pid != 0 && is_admin(pid) && !is_admin(std::process::id())
}

/// The middle of the X of a window, on the screen.
pub fn close_button(handle: isize) -> Option<(i32, i32)> {
    use windows::Win32::Graphics::Dwm::DWMWA_CAPTION_BUTTON_BOUNDS;
    use windows::Win32::UI::WindowsAndMessaging::WS_EX_LAYOUTRTL;
    let hwnd = HWND(handle as *mut _);
    unsafe {
        if IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let (mut w, mut b) = (RECT::default(), RECT::default());
        GetWindowRect(hwnd, &mut w).ok()?;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CAPTION_BUTTON_BOUNDS, &mut b as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32);
        let rtl = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYOUTRTL.0 != 0;
        let (dx, dy) = if b.right - b.left > 60 { ((b.right - b.left) / 6, (b.top + b.bottom) / 2) } else { (24, 16) };
        let x = if rtl { w.left + dx + 8 } else { w.right - dx - 8 };
        Some((x, w.top + dy.max(8)))
    }
}

/// What lies on the taskbar: Start, the programs, network, sound and clock. It is no window of its own, so none of
/// its names were known, and "click the clock" went to something else.
pub fn taskbar() -> Vec<UiItem> {
    if crate::only::on() {
        return Vec::new();
    }
    use windows::core::{w, PCWSTR};
    let bar = unsafe { windows::Win32::UI::WindowsAndMessaging::FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) };
    let (Ok(hwnd), Some(uia)) = (bar, connect()) else { return Vec::new() };
    let w = TopWindow { hwnd, title: String::new(), is_shell: false, is_desktop: false };
    unsafe { read_items(&uia, &w) }.map(|p| p.0).unwrap_or_default()
}

/// The File Explorer window closest to the front.
pub fn front_folder() -> Option<(isize, String)> {
    top_windows()
        .into_iter()
        .find(|w| w.is_shell && !w.is_desktop)
        .map(|w| (w.hwnd.0 as isize, w.title))
}

/// What lies at this place of the screen (0 to 1000), if it has a name. Blocking.
pub fn name_at(x: i32, y: i32) -> Option<String> {
    let (px, py) = crate::screen::norm_to_px(x, y);
    let e = unsafe { connect()?.ElementFromPoint(POINT { x: px, y: py }).ok()? };
    unsafe { e.CurrentName().ok() }.map(|n| n.to_string()).filter(|n| !n.trim().is_empty())
}

/// The thing under a place of the screen, or that has the keyboard.
#[derive(Debug, Clone, Default)]
pub struct Under {
    pub name: String,
    /// A real button or menu entry, and no text that only lies there.
    pub button: bool,
    /// Something is written into it.
    pub field: bool,
    /// Only a surface: what lies on it, like in a game, has no name of its own.
    pub surface: bool,
}

unsafe fn about(e: &IUIAutomationElement) -> Under {
    let kind = e.CurrentControlType().unwrap_or_default();
    Under {
        name: e.CurrentName().map(|n| n.to_string()).unwrap_or_default().trim().to_string(),
        button: [UIA_ButtonControlTypeId, UIA_MenuItemControlTypeId, UIA_SplitButtonControlTypeId].contains(&kind),
        field: [UIA_EditControlTypeId, UIA_DocumentControlTypeId, UIA_ComboBoxControlTypeId].contains(&kind),
        surface: [UIA_DocumentControlTypeId, UIA_WindowControlTypeId, UIA_PaneControlTypeId, UIA_CustomControlTypeId, UIA_ImageControlTypeId, UIA_GroupControlTypeId].contains(&kind),
    }
}

/// What a click at this place (0 to 1000) presses: the words inside a button belong to it. Blocking.
pub fn under(x: i32, y: i32) -> Option<Under> {
    let (px, py) = crate::screen::norm_to_px(x, y);
    unsafe {
        let uia = connect()?;
        let mut e = uia.ElementFromPoint(POINT { x: px, y: py }).ok()?;
        let first = about(&e);
        if first.button || first.field {
            return Some(first);
        }
        let walker = uia.ControlViewWalker().ok()?;
        for _ in 0..3 {
            let Ok(up) = walker.GetParentElement(&e) else { break };
            let u = about(&up);
            if u.button && !u.name.is_empty() {
                return Some(u);
            }
            e = up;
        }
        Some(first)
    }
}

/// What gets the keys now. Blocking.
pub fn focused() -> Option<Under> {
    unsafe { Some(about(&connect()?.GetFocusedElement().ok()?)) }
}

/// A window that takes commands in lines.
pub fn is_console(window: isize) -> bool {
    matches!(exe_name(HWND(window as *mut _)).as_str(), "cmd" | "powershell" | "pwsh" | "windowsterminal" | "conhost" | "openconsole" | "wt" | "bash" | "mintty" | "wsl")
}

/// A folder or the desktop gets the keys.
pub fn front_is_shell() -> bool {
    front_window().is_none() || front_folder().is_some_and(|f| is_in_front(f.0)) || front_program("explorer").is_some()
}

/// The YouTube window closest to the front, when no other browser window is before it.
pub fn front_youtube() -> Option<isize> {
    let w = top_windows().into_iter().find(|w| crate::intent::is_browser_title(&w.title))?;
    crate::intent::is_youtube_browser_title(&w.title).then_some(w.hwnd.0 as isize)
}

/// The browser window closest to the front.
pub fn front_browser() -> Option<isize> {
    top_windows().into_iter().find(|w| crate::intent::is_browser_title(&w.title)).map(|w| w.hwnd.0 as isize)
}

/// Moves the volume slider of the player on a page with its own keys, reading the slider after each
/// one. Returns the volume before and after; `None` when no page shows such a slider. Blocking.
pub fn player_volume(want: impl Fn(i32) -> i32, mut press: impl FnMut(&str)) -> Option<(i32, i32)> {
    for w in top_windows().into_iter().filter(|w| crate::intent::is_browser_title(&w.title)) {
        unsafe {
            let uia = connect()?;
            let cond = uia
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_SliderControlTypeId.0))
                .ok()?;
            let Ok(all) = uia.ElementFromHandle(w.hwnd).and_then(|r| r.FindAll(TreeScope_Descendants, &cond)) else { continue };
            for i in 0..all.Length().unwrap_or(0) {
                let Ok(e) = all.GetElement(i) else { continue };
                let class = e.CurrentClassName().unwrap_or_default().to_string();
                let name = e.CurrentName().unwrap_or_default().to_string().to_lowercase();
                if !class.contains("ytp-volume") && !name.contains("volume") && !name.contains("الصوت") {
                    continue;
                }
                let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationRangeValuePattern>(UIA_RangeValuePatternId) else { continue };
                let (lo, hi) = (p.CurrentMinimum().unwrap_or(0.0), p.CurrentMaximum().unwrap_or(100.0));
                let read = || p.CurrentValue().ok().map(|v| ((v - lo) * 100.0 / (hi - lo).max(0.01)).round() as i32);
                let before = read()?;
                let goal = want(before).clamp(0, 100);
                if !focus_window(w.hwnd.0 as isize) || e.SetFocus().is_err() {
                    return Some((before, before));
                }
                std::thread::sleep(Duration::from_millis(60));
                let (mut now, mut stuck) = (before, 0);
                for _ in 0..40 {
                    if (goal - now).abs() < 3 || stuck >= 2 {
                        break;
                    }
                    press(if goal > now { "up" } else { "down" });
                    let was = now;
                    for _ in 0..10 {
                        std::thread::sleep(Duration::from_millis(25));
                        now = read().unwrap_or(now);
                        if now != was {
                            break;
                        }
                    }
                    stuck = if now == was { stuck + 1 } else { 0 };
                    if (now - goal).signum() == (goal - was).signum() {
                        break; // went past it: this is as close as its steps allow
                    }
                }
                return Some((before, now));
            }
        }
    }
    None
}

/// Gives a window the keyboard. True when it really has it. Blocking.
pub fn focus_window(handle: isize) -> bool {
    // Not out of the middle of a word that the user is writing in the bar
    static GO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !crate::only::allows(handle) || !crate::ask_bar::wait_for_user(&GO) {
        return false;
    }
    let hwnd = HWND(handle as *mut _);
    unsafe {
        for i in 0..8 {
            if GetForegroundWindow() == hwnd {
                return true;
            }
            // Windows lets only the program with the last input bring a window forward: a key that means nothing is one
            if i > 0 {
                use windows::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP};
                keybd_event(0xE8, 0, KEYBD_EVENT_FLAGS(0), 0);
                keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
            }
            let _ = SetForegroundWindow(hwnd);
            std::thread::sleep(Duration::from_millis(60));
        }
        GetForegroundWindow() == hwnd
    }
}

/// Notepad and File Explorer keep several files or folders as tabs of one window: closing the
/// window would close the others too. Blocking.
pub fn has_other_tabs(handle: isize) -> bool {
    let hwnd = HWND(handle as *mut _);
    if !matches!(exe_name(hwnd).as_str(), "notepad" | "explorer") {
        return false;
    }
    let count = || unsafe {
        let uia = connect()?;
        let cond = uia
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_TabItemControlTypeId.0))
            .ok()?;
        uia.ElementFromHandle(hwnd).ok()?.FindAll(TreeScope_Descendants, &cond).ok()?.Length().ok()
    };
    count().unwrap_or(0) > 1
}

/// Asks the window to close, exactly like its X button: unsaved work still gets its prompt.
/// True once it is gone. Blocking.
pub fn close_window(handle: isize) -> bool {
    if !crate::only::allows(handle) {
        return false;
    }
    if cfg!(debug_assertions) && std::env::var_os("SKYRUST_DRY_RUN").is_some() {
        return false;
    }
    let hwnd = HWND(handle as *mut _);
    unsafe {
        if PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)).is_err() {
            return false;
        }
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(100));
            if !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
                return true;
            }
        }
    }
    false
}

/// True when nothing covers the point, so a click there really reaches `hwnd`.
fn reaches(hwnd: HWND, x: i32, y: i32) -> bool {
    unsafe {
        let hit = WindowFromPoint(POINT { x, y });
        GetAncestor(hit, GA_ROOT) == hwnd
    }
}

/// Whether this place belongs to the window and nothing lies over it.
pub fn is_front_at(window: isize, (x, y): (i32, i32)) -> bool {
    reaches(HWND(window as *mut _), x, y)
}

unsafe fn read_items(
    uia: &IUIAutomation,
    w: &TopWindow,
) -> windows::core::Result<(Vec<UiItem>, Vec<UiItem>)> {
    let types = [
        UIA_ListItemControlTypeId,
        UIA_HyperlinkControlTypeId,
        UIA_ButtonControlTypeId,
        UIA_TabItemControlTypeId,
        UIA_MenuItemControlTypeId,
        UIA_EditControlTypeId,
        UIA_ComboBoxControlTypeId,
        UIA_TreeItemControlTypeId,
        UIA_CheckBoxControlTypeId,
        UIA_RadioButtonControlTypeId,
        UIA_SliderControlTypeId,
    ];
    let mut conds = Vec::new();
    for t in types {
        conds.push(Some(uia.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(t.0),
        )?));
    }
    let cond = uia.CreateOrConditionFromNativeArray(&conds)?;
    let cache = uia.CreateCacheRequest()?;
    for p in [
        UIA_NamePropertyId,
        UIA_HelpTextPropertyId,
        UIA_BoundingRectanglePropertyId,
        UIA_ControlTypePropertyId,
        UIA_IsOffscreenPropertyId,
        UIA_ValueValuePropertyId,
    ] {
        cache.AddProperty(p)?;
    }
    let root = uia.ElementFromHandle(w.hwnd)?;
    let found = root.FindAllBuildCache(TreeScope_Descendants, &cond, &cache)?;

    let mut wr = RECT::default();
    GetWindowRect(w.hwnd, &mut wr)?;
    let m = crate::screen::monitor_of_window(w.hwnd).unwrap_or_else(crate::screen::active_monitor_rect);
    let (l, t, r, b) = (wr.left.max(m[0]), wr.top.max(m[1]), wr.right.min(m[2]), wr.bottom.min(m[3]));

    let mut out = Vec::new();
    let mut raw_unnamed = Vec::new();
    for i in 0..found.Length()? {
        let e = found.GetElement(i)?;
        if e.CachedIsOffscreen().map(|v| v.as_bool()).unwrap_or(false) {
            continue;
        }
        // Some pages hide invisible characters inside words: "St\u{200B}\u{200B}aff"
        let raw_name = e.CachedName().unwrap_or_default().to_string();
        let mut name = raw_name
            .replace(['\u{200B}', '\u{2060}', '\u{FEFF}', '\u{00AD}'], "")
            .replace('\u{A0}', " ");
        // Icon-only buttons in Chrome/Edge/Explorer often put their real label in HelpText.
        if name.trim().is_empty() {
            let help = e
                .GetCachedPropertyValue(UIA_HelpTextPropertyId)
                .ok()
                .and_then(|v| BSTR::try_from(&v).ok())
                .map(|s| s.to_string())
                .unwrap_or_default();
            let help = help.trim();
            if !help.is_empty() && help.chars().count() <= 60 {
                name = help.to_string();
            }
        }
        let ct = e.CachedControlType()?;
        let kind = if ct == UIA_HyperlinkControlTypeId {
            ItemKind::Link
        } else if ct == UIA_ListItemControlTypeId && w.is_shell {
            ItemKind::File
        } else if ct == UIA_EditControlTypeId || ct == UIA_ComboBoxControlTypeId {
            ItemKind::Field
        } else if ct == UIA_SliderControlTypeId {
            ItemKind::Slider
        } else {
            ItemKind::Control
        };
        let url = if kind == ItemKind::Link {
            e.GetCachedPropertyValue(UIA_ValueValuePropertyId)
                .ok()
                .and_then(|v| BSTR::try_from(&v).ok())
                .map(|s| s.to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let q = e.CachedBoundingRectangle()?;
        let rect = [q.left.max(l), q.top.max(t), q.right.min(r), q.bottom.min(b)];
        let (rw, rh) = (rect[2] - rect[0], rect[3] - rect[1]);
        if rw < 6 || rh < 6 {
            continue;
        }
        if name.trim().is_empty() && url.is_empty() {
            let actionable = ct == UIA_ButtonControlTypeId
                || ct == UIA_EditControlTypeId
                || ct == UIA_ComboBoxControlTypeId
                || ct == UIA_TabItemControlTypeId
                || ct == UIA_CheckBoxControlTypeId
                || ct == UIA_RadioButtonControlTypeId;
            if actionable && (12..=320).contains(&rw) && (12..=140).contains(&rh) {
                raw_unnamed.push(UiItem {
                    name: String::new(),
                    url: String::new(),
                    kind,
                    rect,
                });
            }
            continue;
        }
        out.push(UiItem {
            name: name.trim().to_string(),
            url,
            kind,
            rect,
        });
    }
    let unnamed = dedup_unnamed_controls(raw_unnamed, &out, 24);
    Ok((out, unnamed))
}

fn dedup_unnamed_controls(raw: Vec<UiItem>, named: &[UiItem], cap: usize) -> Vec<UiItem> {
    let close = |a: &UiItem, b: &UiItem| {
        let (ax, ay) = a.center_px();
        let (bx, by) = b.center_px();
        (ax - bx).abs() <= 12 && (ay - by).abs() <= 12
    };
    let mut kept: Vec<UiItem> = Vec::new();
    let mut sorted = raw;
    sorted.sort_by_key(|i| (i.rect[1] / 12, i.rect[0]));
    for item in sorted {
        if named.iter().any(|n| close(n, &item)) || kept.iter().any(|k| close(k, &item)) {
            continue;
        }
        kept.push(item);
        if kept.len() >= cap {
            break;
        }
    }
    kept
}

/// The bar of a video in the window in front: where it is, the second it stands at and its length. With `focus` the
/// keys go to it, away from a text field or the volume. Blocking.
pub fn video_bar(focus: bool) -> Option<([i32; 4], f64, f64)> {
    unsafe {
        let uia = connect()?;
        let cond = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_SliderControlTypeId.0)).ok()?;
        let found = uia.ElementFromHandle(GetForegroundWindow()).ok()?.FindAll(TreeScope_Descendants, &cond).ok()?;
        let mut best: Option<(i32, IUIAutomationElement, [i32; 4], f64, f64)> = None;
        for i in 0..found.Length().ok()? {
            let Ok(e) = found.GetElement(i) else { continue };
            let Ok(r) = e.CurrentBoundingRectangle() else { continue };
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            // Wide and flat; the volume is short
            if w < 200 || h * 8 > w || best.as_ref().is_some_and(|b| b.0 >= w) {
                continue;
            }
            let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationRangeValuePattern>(UIA_RangeValuePatternId) else { continue };
            let (Ok(v), Ok(lo), Ok(hi)) = (p.CurrentValue(), p.CurrentMinimum(), p.CurrentMaximum()) else { continue };
            if hi > lo && lo.abs() < 0.5 {
                best = Some((w, e, [r.left, r.top, r.right, r.bottom], v, hi));
            }
        }
        let (_, e, rect, now, all) = best?;
        if focus {
            let _ = e.SetFocus();
        }
        Some((rect, now, all))
    }
}

/// How far along the slider at this place is, 0 to 1. Blocking.
pub fn slider_at(rect: [i32; 4]) -> Option<f32> {
    unsafe {
        let uia = connect()?;
        let cond = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_SliderControlTypeId.0)).ok()?;
        let found = uia.ElementFromHandle(GetForegroundWindow()).ok()?.FindAll(TreeScope_Descendants, &cond).ok()?;
        for i in 0..found.Length().ok()? {
            let Ok(e) = found.GetElement(i) else { continue };
            let Ok(r) = e.CurrentBoundingRectangle() else { continue };
            if (r.left - rect[0]).abs() > 4 || (r.top - rect[1]).abs() > 4 {
                continue;
            }
            let p: IUIAutomationRangeValuePattern = e.GetCurrentPatternAs(UIA_RangeValuePatternId).ok()?;
            let (v, lo, hi) = (p.CurrentValue().ok()?, p.CurrentMinimum().ok()?, p.CurrentMaximum().ok()?);
            return (hi > lo).then(|| ((v - lo) / (hi - lo)) as f32);
        }
        None
    }
}

/// Title of the window in front and the part of the active monitor it covers, in thousandths.
pub fn front_box() -> Option<(String, [i32; 4])> {
    let (hwnd, title) = front_window()?;
    let mut r = RECT::default();
    unsafe { GetWindowRect(HWND(hwnd as *mut _), &mut r) }.ok()?;
    let m = crate::screen::active_monitor_rect();
    let (x0, y0) = crate::screen::px_to_norm_in(r.left, r.top, m);
    let (x1, y1) = crate::screen::px_to_norm_in(r.right, r.bottom, m);
    Some((title, [x0, y0, x1, y1]))
}

pub fn connect() -> Option<IUIAutomation> {
    unsafe {
        // Repeated initialisation on a pooled thread is harmless
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| tracing::warn!("UI Automation unavailable: {e}"))
            .ok()?;
        if let Ok(u2) = uia.cast::<IUIAutomation2>() {
            let _ = u2.SetConnectionTimeout(1000);
            let _ = u2.SetTransactionTimeout(1500);
        }
        Some(uia)
    }
}

/// Where the picture of a video is, from its title link and one of the boxes around it: above the
/// title in grids, beside it in lists.
fn picture_in_card(title: [i32; 4], card: [i32; 4]) -> Option<[i32; 4]> {
    let (w, h) = (card[2] - card[0], card[3] - card[1]);
    if w < 100 || w > 1600 || h > 900 {
        return None;
    }
    if title[1] - card[1] >= 90 && w < 800 {
        return Some([card[0], card[1], card[2], title[1] - 8]);
    }
    let wide = h * 16 / 9;
    let fits = |room: i32| h >= 80 && (room - wide).abs() * 7 <= wide;
    if fits(title[0] - card[0]) {
        Some([card[0], card[1], card[0] + wide, card[3]])
    } else if fits(card[2] - title[2]) {
        Some([card[2] - wide, card[1], card[2], card[3]])
    } else {
        None
    }
}

/// Address and picture of each video on the YouTube page in front. The page only names the title
/// links; the pictures themselves are not reported. Blocking.
pub fn video_pictures() -> Vec<UiItem> {
    let Some(w) = top_windows().into_iter().find(|w| crate::intent::is_youtube_browser_title(&w.title)) else {
        return Vec::new();
    };
    unsafe { read_pictures(&w) }.unwrap_or_default()
}

unsafe fn read_pictures(w: &TopWindow) -> Option<Vec<UiItem>> {
    let uia = connect()?;
    let link = uia
        .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_HyperlinkControlTypeId.0))
        .ok()?;
    let cache = uia.CreateCacheRequest().ok()?;
    for p in [UIA_NamePropertyId, UIA_BoundingRectanglePropertyId, UIA_IsOffscreenPropertyId, UIA_ValueValuePropertyId] {
        cache.AddProperty(p).ok()?;
    }
    let walker = uia.RawViewWalker().ok()?;
    let found = uia.ElementFromHandle(w.hwnd).ok()?.FindAllBuildCache(TreeScope_Descendants, &link, &cache).ok()?;
    let mut wr = RECT::default();
    GetWindowRect(w.hwnd, &mut wr).ok()?;
    let sides = |r: RECT| [r.left, r.top, r.right, r.bottom];
    let mut out = Vec::new();
    for i in 0..found.Length().ok()? {
        let Ok(e) = found.GetElement(i) else { continue };
        if e.CachedIsOffscreen().map(|v| v.as_bool()).unwrap_or(true) {
            continue;
        }
        let url = e
            .GetCachedPropertyValue(UIA_ValueValuePropertyId)
            .ok()
            .and_then(|v| BSTR::try_from(&v).ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        if !url.contains("/watch?") && !url.contains("/shorts/") {
            continue;
        }
        // The first link of a card is the title, later ones are times and descriptions
        let id = crate::target::any_video_id(&url);
        if id.is_none() || out.iter().any(|o: &UiItem| crate::target::any_video_id(&o.url) == id) {
            continue;
        }
        let name = e.CachedName().unwrap_or_default().to_string();
        let Ok(title) = e.CachedBoundingRectangle().map(sides) else { continue };
        let mut at = e;
        for _ in 0..8 {
            let Ok(up) = walker.GetParentElementBuildCache(&at, &cache) else { break };
            let Ok(card) = up.CachedBoundingRectangle().map(sides) else { break };
            if let Some(r) = picture_in_card(title, card) {
                let r = [r[0].max(wr.left), r[1].max(wr.top), r[2].min(wr.right), r[3].min(wr.bottom)];
                if r[2] - r[0] >= 100 && r[3] - r[1] >= 56 && reaches(w.hwnd, (r[0] + r[2]) / 2, (r[1] + r[3]) / 2) {
                    out.push(UiItem { name: name.trim().to_string(), url, kind: ItemKind::Link, rect: r });
                }
                break;
            }
            at = up;
        }
    }
    Some(out)
}

/// The words `want` as they are really written in `text` (letter variants and case may differ).
fn as_written<'a>(text: &'a str, want: &str) -> Option<&'a str> {
    let want: Vec<String> = crate::intent::words(want).into_iter().map(|w| w.norm).collect();
    let have: Vec<(usize, usize, String)> = text
        .split_whitespace()
        .filter_map(|w| {
            let word = crate::intent::words(w).into_iter().next()?;
            let start = w.as_ptr() as usize - text.as_ptr() as usize + w.find(&word.orig)?;
            Some((start, start + word.orig.len(), word.norm))
        })
        .collect();
    if want.is_empty() {
        return None;
    }
    let at = have.windows(want.len()).position(|w| w.iter().zip(&want).all(|(h, n)| h.2 == *n))?;
    Some(&text[have[at].0..have[at + want.len() - 1].1])
}

/// Outline of a piece of text on screen; `None` while it is scrolled out of view.
unsafe fn text_rect(range: &IUIAutomationTextRange) -> Option<[i32; 4]> {
    use windows::Win32::System::Ole::{
        SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayUnaccessData,
    };
    let array = range.GetBoundingRectangles().ok()?;
    if array.is_null() {
        return None;
    }
    let n = match (SafeArrayGetLBound(array, 1), SafeArrayGetUBound(array, 1)) {
        (Ok(a), Ok(b)) => (b - a + 1).max(0) as usize,
        _ => 0,
    };
    let mut out: Option<[i32; 4]> = None;
    let mut data = std::ptr::null_mut();
    if n >= 4 && SafeArrayAccessData(array, &mut data).is_ok() {
        // Left, top, width, height of each part
        for r in std::slice::from_raw_parts(data as *const f64, n).chunks_exact(4).filter(|r| r[2] >= 1.0) {
            let q = [r[0] as i32, r[1] as i32, (r[0] + r[2]) as i32, (r[1] + r[3]) as i32];
            out = Some(match out {
                Some(o) => [o[0].min(q[0]), o[1].min(q[1]), o[2].max(q[2]), o[3].max(q[3])],
                None => q,
            });
        }
        let _ = SafeArrayUnaccessData(array);
    }
    let _ = SafeArrayDestroy(array);
    out
}

/// Outline of a whole line. Notepad reports nonsense while the line break is included, and nothing
/// at all for the topmost line, whose place then follows from the line below it.
unsafe fn line_rect(pattern: &IUIAutomationTextPattern, line: &IUIAutomationTextRange) -> Option<[i32; 4]> {
    let trimmed = |l: &IUIAutomationTextRange| -> Option<([i32; 4], i32)> {
        let l = l.Clone().ok()?;
        let text = l.GetText(2000).ok()?.to_string();
        let breaks = text.chars().rev().take_while(|c| matches!(c, '\r' | '\n')).count();
        if breaks > 0 {
            l.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, -1).ok()?;
        }
        let r = text_rect(&l).filter(|r| r[2] - r[0] > 2)?;
        Some((r, text.trim_end().chars().count().max(1) as i32))
    };
    if let Some((r, _)) = trimmed(line) {
        return Some(r);
    }
    let below = line.Clone().ok()?;
    if below.Move(TextUnit_Line, 1).ok()? != 1 {
        return None;
    }
    let (b, chars) = trimmed(&below)?;
    let (h, own) = (b[3] - b[1], line.GetText(2000).ok()?.to_string().trim_end().chars().count() as i32);
    let y = b[1] - h / 2;
    // Only when this line really is there and not scrolled away
    let there = pattern.RangeFromPoint(POINT { x: (b[0] + b[2]) / 2, y }).ok()?;
    there.ExpandToEnclosingUnit(TextUnit_Line).ok()?;
    if own == 0
        || there.CompareEndpoints(TextPatternRangeEndpoint_Start, line, TextPatternRangeEndpoint_Start).ok()? != 0
    {
        return None;
    }
    let w = (b[2] - b[0]) * own / chars;
    let area = pattern.DocumentRange().ok();
    let holder = area.and_then(|d| d.GetEnclosingElement().ok()).and_then(|e| e.CurrentBoundingRectangle().ok());
    let right_to_left = holder.is_some_and(|a| a.right - b[2] < b[0] - a.left);
    let (left, right) = if right_to_left { (b[2] - w, b[2]) } else { (b[0], b[0] + w) };
    Some([left, b[1] - h, right, b[1]])
}

/// Lines of the text in the window in front that fit, each with its words and place on screen.
/// `select` also selects the line that stands at this position in the list. `None`: this program
/// does not offer its text. Blocking.
pub fn find_lines(query: &crate::intent::LineQuery, select: Option<usize>) -> Option<Vec<UiItem>> {
    use crate::intent::LineQuery;
    let (handle, _) = front_window()?;
    let mut readable = false;
    unsafe {
        let uia = connect()?;
        let cond = uia
            .CreatePropertyCondition(UIA_IsTextPatternAvailablePropertyId, &VARIANT::from(true))
            .ok()?;
        let found = uia.ElementFromHandle(HWND(handle as *mut _)).ok()?.FindAll(TreeScope_Subtree, &cond).ok()?;
        for i in 0..found.Length().ok()?.min(40) {
            let Ok(e) = found.GetElement(i) else { continue };
            let ct = e.CurrentControlType().unwrap_or_default();
            if ct != UIA_DocumentControlTypeId && ct != UIA_EditControlTypeId {
                continue;
            }
            let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) else { continue };
            let Ok(doc) = p.DocumentRange() else { continue };
            let text = doc.GetText(400_000).unwrap_or_default().to_string();
            if text.trim().is_empty() {
                continue;
            }
            readable = true;
            let mut lines: Vec<IUIAutomationTextRange> = Vec::new();
            match query {
                LineQuery::Number(n) => {
                    let Ok(line) = doc.Clone() else { continue };
                    let _ = line.MoveEndpointByRange(TextPatternRangeEndpoint_End, &doc, TextPatternRangeEndpoint_Start);
                    let _ = line.ExpandToEnclosingUnit(TextUnit_Line);
                    let steps = *n as i32 - 1;
                    if steps == 0 || line.Move(TextUnit_Line, steps).unwrap_or(0) == steps {
                        lines.push(line);
                    }
                }
                LineQuery::Containing(what) => {
                    let Some(written) = as_written(&text, what) else { continue };
                    let Ok(rest) = doc.Clone() else { continue };
                    while lines.len() < 8 {
                        let Ok(hit) = rest.FindText(&BSTR::from(written), false, true) else { break };
                        let Ok(line) = hit.Clone() else { break };
                        let _ = line.ExpandToEnclosingUnit(TextUnit_Line);
                        // The next search starts below this line, so no line is listed twice
                        if rest
                            .MoveEndpointByRange(TextPatternRangeEndpoint_Start, &line, TextPatternRangeEndpoint_End)
                            .is_err()
                        {
                            break;
                        }
                        lines.push(line);
                    }
                }
            }
            if lines.is_empty() {
                continue;
            }
            if let Some(line) = select.and_then(|n| lines.get(n)) {
                let _ = line.ScrollIntoView(true);
                let _ = e.SetFocus();
                let _ = line.Select();
            } else if lines.iter().all(|l| line_rect(&p, l).is_none()) {
                let _ = lines[0].ScrollIntoView(true);
                std::thread::sleep(Duration::from_millis(250));
            }
            return Some(
                lines
                    .iter()
                    .map(|l| UiItem {
                        name: l.GetText(200).unwrap_or_default().to_string().trim().to_string(),
                        url: String::new(),
                        kind: ItemKind::Control,
                        rect: line_rect(&p, l).unwrap_or_default(),
                    })
                    .collect(),
            );
        }
    }
    readable.then(Vec::new)
}

/// The text of the page or document in the window in front, its beginning. Blocking.
pub fn front_text(most: i32) -> Option<String> {
    let (handle, _) = front_window()?;
    unsafe {
        let uia = connect()?;
        let cond = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_DocumentControlTypeId.0)).ok()?;
        let found = uia.ElementFromHandle(HWND(handle as *mut _)).ok()?.FindAll(TreeScope_Subtree, &cond).ok()?;
        (0..found.Length().ok()?.min(20))
            .filter_map(|i| {
                let p = found.GetElement(i).ok()?.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok()?;
                Some(p.DocumentRange().ok()?.GetText(most).ok()?.to_string())
            })
            .max_by_key(|t| t.len())
            .filter(|t| !t.trim().is_empty())
    }
}

/// Selects the text from `from` up to and including `to` in the window in front. `None`: this
/// program does not offer its text. `Err`: the words that are not there. Blocking.
pub fn select_text(from: &str, to: Option<&str>) -> Option<Result<String, String>> {
    let (handle, _) = front_window()?;
    let mut missing = None;
    unsafe {
        let uia = connect()?;
        let cond = uia
            .CreatePropertyCondition(UIA_IsTextPatternAvailablePropertyId, &VARIANT::from(true))
            .ok()?;
        let found = uia
            .ElementFromHandle(HWND(handle as *mut _))
            .ok()?
            .FindAll(TreeScope_Subtree, &cond)
            .ok()?;
        for i in 0..found.Length().ok()?.min(40) {
            let Ok(e) = found.GetElement(i) else { continue };
            // The page or document itself, not each label on it
            let ct = e.CurrentControlType().unwrap_or_default();
            if ct != UIA_DocumentControlTypeId && ct != UIA_EditControlTypeId {
                continue;
            }
            let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) else { continue };
            let Ok(doc) = p.DocumentRange() else { continue };
            let text = doc.GetText(400_000).unwrap_or_default().to_string();
            if text.trim().is_empty() {
                continue;
            }
            let Some(first) = as_written(&text, from) else {
                missing.get_or_insert(from.to_string());
                continue;
            };
            let Ok(range) = doc.FindText(&BSTR::from(first), false, false) else { continue };
            if let Some(to) = to {
                let after = &text[first.as_ptr() as usize - text.as_ptr() as usize + first.len()..];
                let Some(last) = as_written(after, to) else {
                    missing = Some(to.to_string());
                    continue;
                };
                let Ok(rest) = doc.Clone() else { continue };
                let _ = rest.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &range, TextPatternRangeEndpoint_End);
                let Ok(end) = rest.FindText(&BSTR::from(last), false, false) else { continue };
                let _ = range.MoveEndpointByRange(TextPatternRangeEndpoint_End, &end, TextPatternRangeEndpoint_End);
            }
            let _ = range.ScrollIntoView(true);
            let _ = e.SetFocus();
            if range.Select().is_ok() {
                return Some(Ok(range.GetText(400).unwrap_or_default().to_string()));
            }
        }
    }
    missing.map(Err)
}
/// How far (in pixels) a click may miss a file and still mean that file.
const FILE_SNAP_PX: i32 = 30;

/// The item under the point, or else the closest file within `FILE_SNAP_PX`.
fn pick_file(items: &[UiItem], x: i32, y: i32) -> Option<(UiItem, bool)> {
    let gap = |i: &UiItem| {
        let dx = (i.rect[0] - x).max(x - i.rect[2]).max(0);
        let dy = (i.rect[1] - y).max(y - i.rect[3]).max(0);
        dx.max(dy)
    };
    let files = || items.iter().filter(|i| i.kind == ItemKind::File);
    if let Some(hit) = files().find(|i| gap(i) == 0) {
        return Some((hit.clone(), true));
    }
    // A button, address bar or tab was really the target
    if items.iter().any(|i| i.kind != ItemKind::File && gap(i) == 0) {
        return None;
    }
    let near = files().min_by_key(|i| gap(i))?;
    (gap(near) <= FILE_SNAP_PX).then(|| (near.clone(), false))
}

/// File, folder or desktop icon a click at this 0..1000 position refers to. The flag is true when
/// the point is really on it. Blocking: call from a worker thread.
pub fn file_at(x: i32, y: i32) -> Option<(UiItem, bool)> {
    let (x, y) = crate::screen::norm_to_px(x, y);
    let root = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
    let w = top_windows()
        .into_iter()
        .find(|w| w.hwnd == root && w.is_shell)?;
    let (items, _) = unsafe { read_items(&connect()?, &w).ok()? };
    pick_file(&items, x, y)
}

/// Reads up to `max_windows` visible windows, front to back. Blocking: call from a worker thread.
/// `browser_wait` is how long a browser may take to publish its page content the first time.
pub fn read_windows(max_windows: usize, browser_wait: Duration) -> Vec<UiWindow> {
    read_marked(max_windows, browser_wait).into_iter().map(|w| w.1).collect()
}

/// The same, each with whether it is the desktop.
fn read_marked(max_windows: usize, browser_wait: Duration) -> Vec<(bool, UiWindow)> {
    let started = Instant::now();
    let mut out = Vec::new();
    unsafe {
        let Some(uia) = connect() else { return out };
        // The desktop is always last in the order but its icons are often what the user means
        let all = top_windows();
        let chosen = all
            .iter()
            .enumerate()
            .filter(|(i, w)| *i < max_windows || w.is_desktop)
            .map(|(_, w)| w);
        for w in chosen {
            let (mut items, mut unnamed) = read_items(&uia, w).unwrap_or_default();
            // Browsers build this information only after the first request: give them a moment
            let is_browser = crate::intent::is_browser_title(&w.title);
            while is_browser
                && !items.iter().any(|i| i.kind == ItemKind::Link)
                && started.elapsed() < browser_wait
            {
                std::thread::sleep(Duration::from_millis(150));
                (items, unnamed) = read_items(&uia, w).unwrap_or_default();
            }
            let (items, mut covered): (Vec<_>, Vec<_>) = items.into_iter().partition(|i| {
                let (x, y) = i.center_px();
                reaches(w.hwnd, x, y)
            });
            unnamed.retain(|i| {
                let (x, y) = i.center_px();
                reaches(w.hwnd, x, y)
            });
            covered.retain(|_| w.is_desktop);
            out.push((w.is_desktop, UiWindow {
                title: w.title.clone(),
                items,
                covered,
                unnamed,
            }));
        }
    }
    out
}

/// A reading begun when the user stopped speaking. It takes 0.2 to 0.8 s, about as long as understanding the
/// words, so it is there when needed and costs nothing while nobody speaks.
struct Ahead {
    /// When the screen was last known to look like this.
    good: Instant,
    front: Option<(isize, String)>,
    read: std::sync::Arc<tokio::sync::OnceCell<Vec<(bool, UiWindow)>>>,
}

static AHEAD: std::sync::Mutex<Option<Ahead>> = std::sync::Mutex::new(None);
const AHEAD_WINDOWS: usize = 4;

type Reading = std::sync::Arc<tokio::sync::OnceCell<Vec<(bool, UiWindow)>>>;

fn ahead() -> Option<Reading> {
    let ahead = AHEAD.lock().unwrap();
    let a = ahead.as_ref().filter(|a| a.good.elapsed() < Duration::from_secs(2))?;
    (a.front == front_window()).then(|| a.read.clone())
}

async fn finish(read: &Reading) -> Vec<(bool, UiWindow)> {
    let job = || async {
        tokio::task::spawn_blocking(|| read_marked(AHEAD_WINDOWS, Duration::from_millis(1500))).await.unwrap_or_default()
    };
    read.get_or_init(job).await.clone()
}

pub fn read_ahead() {
    if ahead().is_none() {
        read_now();
    }
}

/// Reads the screen anew because it changed.
pub fn read_now() {
    let read = Reading::default();
    *AHEAD.lock().unwrap() = Some(Ahead { good: Instant::now(), front: front_window(), read: read.clone() });
    tokio::spawn(async move { finish(&read).await });
}

/// Nothing on the screen has moved: the last reading still holds. False when there is none.
pub fn still_good() -> bool {
    let front = front_window();
    let mut ahead = AHEAD.lock().unwrap();
    match ahead.as_mut().filter(|a| a.front == front) {
        Some(a) => {
            a.good = Instant::now();
            true
        }
        None => false,
    }
}

/// What the open windows are called: the program, and the last part of the title.
pub fn open_names() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for w in all_windows() {
        let title: String = w.title.chars().filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}')).collect();
        let last = title.rsplit(" - ").next().unwrap_or("").trim().to_string();
        for n in [last, exe_name(w.hwnd)] {
            if !n.is_empty() && !names.contains(&n) {
                names.push(n);
            }
        }
    }
    names
}

/// Something was pressed: the screen is not what it was.
pub fn forget_ahead() {
    AHEAD.lock().unwrap().take();
}

static ROBOT_CHECK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The page read last wants proof that a person is there. That is for the user, never for this program.
pub fn robot_check() -> bool {
    ROBOT_CHECK.load(std::sync::atomic::Ordering::Relaxed)
}

fn proves_human(name: &str) -> bool {
    let n = name.to_lowercase();
    ["not a robot", "verify you are human", "recaptcha", "captcha", "لست روبوت", "لستُ روبوت", "أنا لست برنامج روبوت"].iter().any(|p| n.contains(p))
}

/// `read_windows` on a worker thread, giving up after `limit`. The check for robots is left out, so that
/// nothing clicks on it.
pub async fn read_windows_within(max_windows: usize, browser_wait: Duration, limit: Duration) -> Vec<UiWindow> {
    let mut windows = read_all_within(max_windows, browser_wait, limit).await;
    // A field for searching or a link to an article about captchas is no check
    let check = |i: &UiItem| proves_human(&i.name) && !matches!(i.kind, ItemKind::Link);
    ROBOT_CHECK.store(windows.first().is_some_and(|w| w.items.iter().any(check)), std::sync::atomic::Ordering::Relaxed);
    for w in &mut windows {
        w.items.retain(|i| !check(i));
    }
    windows
}

async fn read_all_within(
    max_windows: usize,
    browser_wait: Duration,
    limit: Duration,
) -> Vec<UiWindow> {
    if let Some(read) = ahead().filter(|_| max_windows <= AHEAD_WINDOWS) {
        if let Ok(w) = tokio::time::timeout(limit, finish(&read)).await {
            return w.into_iter().enumerate().filter(|(i, w)| *i < max_windows || w.0).map(|(_, w)| w.1).collect();
        }
    }
    let job = tokio::task::spawn_blocking(move || read_windows(max_windows, browser_wait));
    match tokio::time::timeout(limit, job).await {
        Ok(Ok(w)) => w,
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_of_real_youtube_cards() {
        // Measured on youtube.com: a mirrored search result and a Short
        let title = [851, 199, 1262, 225];
        assert_eq!(picture_in_card(title, [527, 199, 1262, 320]), None);
        assert_eq!(picture_in_card(title, [527, 199, 1778, 480]), Some([1279, 199, 1778, 480]));
        assert_eq!(picture_in_card([1576, 915, 1778, 960], [1540, 907, 1778, 984]), None);
        assert_eq!(picture_in_card([1576, 915, 1778, 960], [1540, 551, 1778, 984]), Some([1540, 551, 1778, 907]));
    }

    /// Reads the windows that are open, presses nothing: how long it takes, and when a browser first shows its links.
    #[test]
    #[ignore]
    fn how_long_reading_takes() {
        let title = std::env::var("SKYRUST_UIA_TITLE").unwrap_or_default();
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(4) {
            let from = started.elapsed().as_millis();
            let seen = read_windows(if title.is_empty() { 3 } else { 12 }, Duration::ZERO);
            let of: Vec<String> = seen
                .iter()
                .filter(|w| crate::intent::is_browser_title(&w.title) && w.title.contains(&title))
                .map(|w| format!("links {} of {}", w.items.iter().filter(|i| i.kind == ItemKind::Link).count(), w.items.len()))
                .collect();
            println!("## at {from} ms, took {} ms: {} windows, browsers: {of:?}", started.elapsed().as_millis() - from, seen.len());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn checks_for_robots_are_known() {
        assert!(proves_human("I'm not a robot") && proves_human("أنا لست برنامج روبوت"));
        assert!(!proves_human("Robot vacuum cleaners"));
    }

    #[test]
    fn spoken_words_are_found_as_written() {
        let text = "Once upon a time, the Big fox ran.\nقال أحمد: هذه المدرسة كبيرة.";
        assert_eq!(as_written(text, "the big fox"), Some("the Big fox"));
        assert_eq!(as_written(text, "احمد هذه المدرسه"), Some("أحمد: هذه المدرسة"));
        assert_eq!(as_written(text, "a cat"), None);
    }

    #[test]
    fn near_misses_snap_to_the_file() {
        let item = |name: &str, kind, rect| UiItem {
            name: name.into(),
            url: String::new(),
            kind,
            rect,
        };
        let items = [
            item("V", ItemKind::File, [1580, 660, 1656, 760]),
            item("W", ItemKind::File, [1580, 800, 1656, 900]),
            item("Back", ItemKind::Control, [1500, 600, 1575, 650]),
        ];
        let pick = |x, y| pick_file(&items, x, y).map(|(i, hit)| (i.name, hit));
        assert_eq!(pick(1613, 706), Some(("V".into(), true)));
        assert_eq!(pick(1675, 710), Some(("V".into(), false)));
        assert_eq!(pick(1570, 645), None); // on a button
        assert_eq!(pick(1900, 710), None); // empty space
    }
}
