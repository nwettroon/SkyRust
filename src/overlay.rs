use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateRoundRectRgn, CreateSolidBrush, DeleteObject,
    DrawTextW, EndPaint, FillRect, InvalidateRect, RoundRect, SelectObject, SetBkMode,
    SetTextColor, SetWindowRgn, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_RTLREADING, DT_SINGLELINE,
    DT_WORDBREAK, FW_BOLD, FW_SEMIBOLD, HGDIOBJ, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetSystemMetrics, KillTimer,
    PostMessageW, RegisterClassW, SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity,
    SetWindowPos, ShowWindow, TranslateMessage, HWND_TOPMOST, LWA_ALPHA, MSG, SM_CXSCREEN,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE,
    WDA_EXCLUDEFROMCAPTURE, WM_APP, WM_DESTROY, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const WM_OVERLAY_UPDATE: u32 = WM_APP + 10;
const WM_OVERLAY_HIDE: u32 = WM_APP + 11;
const TIMER_AUTOHIDE: usize = 1;
const OVERLAY_W: i32 = 820;
/// Height for up to three lines; longer replies make it grow.
const OVERLAY_H: i32 = 128;
const LINE_H: i32 = 24;

/// Height that shows the whole text, up to eleven lines.
fn height_for(text: &str) -> i32 {
    // About 68 letters of this size fit in one line
    let lines: usize = text.lines().map(|l| l.chars().count().div_ceil(68).max(1)).sum();
    OVERLAY_H + (lines as i32 - 3).clamp(0, 8) * LINE_H
}

#[derive(Clone, Default)]
struct OverlayData {
    title: String,
    text: String,
    is_rtl: bool,
    duration_ms: u64,
}

static OVERLAY_STATE: OnceLock<Mutex<OverlayData>> = OnceLock::new();

fn shared_data() -> &'static Mutex<OverlayData> {
    OVERLAY_STATE.get_or_init(|| Mutex::new(OverlayData::default()))
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Click-through, non-activating, always-on-top native Win32 floating text HUD.
/// Uses `WS_EX_LAYERED` so it stays visible above any app/borderless game while
/// remaining invisible to SkyRust's own `BitBlt(SRCCOPY)` screen captures.
#[derive(Clone)]
pub struct OverlayHud {
    enabled: Arc<AtomicBool>,
    hwnd_raw: Arc<Mutex<isize>>,
}

impl OverlayHud {
    pub fn new(enabled: bool) -> Self {
        let hwnd_raw = Arc::new(Mutex::new(0isize));
        let hwnd_clone = hwnd_raw.clone();

        thread::Builder::new()
            .name("skyrust-overlay".to_string())
            .spawn(move || unsafe {
                run_overlay_loop(hwnd_clone);
            })
            .ok();

        Self {
            enabled: Arc::new(AtomicBool::new(enabled)),
            hwnd_raw,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
        if !enabled {
            self.hide();
        }
    }

    pub fn show_message(&self, title: &str, text: &str, is_rtl: bool, duration_ms: u64) {
        // While the window is minimized, messages belong to the floating bar
        if text.trim().is_empty() || crate::orb::show_reply(text, duration_ms) || !self.is_enabled() {
            return;
        }
        {
            let mut guard = shared_data().lock().unwrap();
            guard.title = title.to_string();
            guard.text = text.trim().to_string();
            guard.is_rtl = is_rtl;
            guard.duration_ms = duration_ms.clamp(1200, 60_000);
        }
        let raw = *self.hwnd_raw.lock().unwrap();
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(raw as *mut _),
                    WM_OVERLAY_UPDATE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn hide(&self) {
        let raw = *self.hwnd_raw.lock().unwrap();
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut _), WM_OVERLAY_HIDE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

unsafe fn run_overlay_loop(hwnd_slot: Arc<Mutex<isize>>) {
    let class_name = to_wide_null("SkyRustOverlayHud");
    let hinstance = GetModuleHandleW(None).unwrap_or_default();

    let wc = WNDCLASSW {
        lpfnWndProc: Some(overlay_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    let _ = RegisterClassW(&wc);

    let screen_w = GetSystemMetrics(SM_CXSCREEN).max(OVERLAY_W);
    let x = ((screen_w - OVERLAY_W) / 2).max(16);
    let y = 26;

    let ex_style = WS_EX_TOPMOST
        | WS_EX_TOOLWINDOW
        | WS_EX_NOACTIVATE
        | WS_EX_TRANSPARENT
        | WS_EX_LAYERED;

    let hwnd = match CreateWindowExW(
        ex_style,
        PCWSTR(class_name.as_ptr()),
        PCWSTR(class_name.as_ptr()),
        WS_POPUP,
        x,
        y,
        OVERLAY_W,
        OVERLAY_H,
        None,
        None,
        hinstance,
        None,
    ) {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!("Overlay CreateWindowExW failed: {e}");
            return;
        }
    };

    // Rounded pill region + slight translucency
    let rgn = CreateRoundRectRgn(0, 0, OVERLAY_W, OVERLAY_H, 24, 24);
    let _ = SetWindowRgn(hwnd, rgn, true);
    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 232, LWA_ALPHA);
    let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    let _ = ShowWindow(hwnd, SW_HIDE);

    *hwnd_slot.lock().unwrap() = hwnd.0 as isize;

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_OVERLAY_UPDATE => {
            let (duration_ms, height) = {
                let d = shared_data().lock().unwrap();
                (d.duration_ms, height_for(&d.text))
            };
            let _ = SetWindowRgn(hwnd, CreateRoundRectRgn(0, 0, OVERLAY_W, height, 24, 24), true);
            let _ = KillTimer(hwnd, TIMER_AUTOHIDE);
            let _ = SetTimer(hwnd, TIMER_AUTOHIDE, duration_ms as u32, None);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                OVERLAY_W,
                height,
                SWP_NOMOVE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(hwnd, None, true);
            LRESULT(0)
        }
        WM_OVERLAY_HIDE => {
            let _ = KillTimer(hwnd, TIMER_AUTOHIDE);
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_AUTOHIDE {
                let _ = KillTimer(hwnd, TIMER_AUTOHIDE);
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_invalid() {
                let data = shared_data().lock().unwrap().clone();
                let height = height_for(&data.text);

                // Background fill
                let bg_brush = CreateSolidBrush(COLORREF(0x002A170F)); // #0f172a in BGR
                let full_rect = RECT {
                    left: 0,
                    top: 0,
                    right: OVERLAY_W,
                    bottom: height,
                };
                FillRect(hdc, &full_rect, bg_brush);

                // Subtle glowing cyan border
                let pen = CreatePen(PS_SOLID, 2, COLORREF(0x00F8BD38)); // #38bdf8 in BGR
                let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
                let old_brush = SelectObject(hdc, HGDIOBJ(bg_brush.0));
                let _ = RoundRect(hdc, 1, 1, OVERLAY_W - 1, height - 1, 24, 24);
                let _ = SelectObject(hdc, old_pen);
                let _ = SelectObject(hdc, old_brush);
                let _ = DeleteObject(HGDIOBJ(pen.0));
                let _ = DeleteObject(HGDIOBJ(bg_brush.0));

                SetBkMode(hdc, TRANSPARENT);

                let font_name = to_wide_null("Segoe UI");
                let title_font = CreateFontW(
                    18,
                    0,
                    0,
                    0,
                    FW_BOLD.0 as i32,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    0,
                    0,
                    PCWSTR(font_name.as_ptr()),
                );
                let body_font = CreateFontW(
                    24,
                    0,
                    0,
                    0,
                    FW_SEMIBOLD.0 as i32,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    0,
                    0,
                    PCWSTR(font_name.as_ptr()),
                );

                // Header
                let old_font = SelectObject(hdc, HGDIOBJ(title_font.0));
                SetTextColor(hdc, COLORREF(0x00F8BD38)); // #38bdf8
                let mut header_rect = RECT {
                    left: 22,
                    top: 12,
                    right: OVERLAY_W - 22,
                    bottom: 36,
                };
                let mut title_w: Vec<u16> = data.title.encode_utf16().collect();
                if !title_w.is_empty() {
                    let header_flags = if data.is_rtl {
                        DT_RIGHT | DT_SINGLELINE | DT_NOPREFIX | DT_RTLREADING
                    } else {
                        DT_LEFT | DT_SINGLELINE | DT_NOPREFIX
                    };
                    DrawTextW(hdc, &mut title_w, &mut header_rect, header_flags);
                }

                // Body text
                SelectObject(hdc, HGDIOBJ(body_font.0));
                SetTextColor(hdc, COLORREF(0x00FCFEF8)); // crisp near-white
                let mut body_rect = RECT {
                    left: 22,
                    top: 40,
                    right: OVERLAY_W - 22,
                    bottom: height - 12,
                };
                let mut body_w: Vec<u16> = data.text.encode_utf16().collect();
                if !body_w.is_empty() {
                    let body_flags = if data.is_rtl {
                        DT_RIGHT | DT_WORDBREAK | DT_NOPREFIX | DT_RTLREADING
                    } else {
                        DT_LEFT | DT_WORDBREAK | DT_NOPREFIX
                    };
                    DrawTextW(hdc, &mut body_w, &mut body_rect, body_flags);
                }

                let _ = SelectObject(hdc, old_font);
                let _ = DeleteObject(HGDIOBJ(title_font.0));
                let _ = DeleteObject(HGDIOBJ(body_font.0));
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
