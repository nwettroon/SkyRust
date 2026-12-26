use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::thread;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, Ellipse,
    EndPaint, FillRect, InvalidateRect, Polygon, RoundRect, SelectObject, SetBkMode, SetTextColor,
    DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FW_BOLD, HGDIOBJ, NULL_BRUSH, PAINTSTRUCT,
    PS_SOLID, TRANSPARENT,
};
use windows::Win32::Graphics::Gdi::GetStockObject;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetSystemMetrics, KillTimer,
    PostMessageW, RegisterClassW, SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity,
    SetWindowPos, ShowWindow, TranslateMessage, HWND_TOPMOST, LWA_COLORKEY, MSG, SM_CXSCREEN,
    SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE,
    WDA_EXCLUDEFROMCAPTURE, WM_APP, WM_DESTROY, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const WM_CURSOR_MOVE: u32 = WM_APP + 20;
const WM_CURSOR_CLICK: u32 = WM_APP + 21;
const WM_CURSOR_HIDE: u32 = WM_APP + 22;

const TIMER_CLICK_FLASH: usize = 1;
const TIMER_AUTOHIDE: usize = 2;

const CURSOR_W: i32 = 76;
const CURSOR_H: i32 = 56;
// Arrow tip pixel offset inside the window (keeps tip aligned accurately on target px/py)
const TIP_X: i32 = 10;
const TIP_Y: i32 = 10;
// Pure magenta chroma key (transparent background)
const KEY_COLOR: COLORREF = COLORREF(0x00FF00FF);

static CLICK_FLASH_ACTIVE: AtomicBool = AtomicBool::new(false);

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Independent glowing second AI mouse cursor floating on top of any app/game.
/// Click-through (`WS_EX_TRANSPARENT`), non-activating (`WS_EX_NOACTIVATE`), and
/// invisible to `BitBlt(SRCCOPY)` screen captures.
#[derive(Clone)]
pub struct AiCursorHud {
    enabled: Arc<AtomicBool>,
    hwnd_raw: Arc<std::sync::Mutex<isize>>,
    pos_x_norm: Arc<AtomicI32>,
    pos_y_norm: Arc<AtomicI32>,
}

impl AiCursorHud {
    pub fn new(enabled: bool) -> Self {
        let hwnd_raw = Arc::new(std::sync::Mutex::new(0isize));
        let hwnd_clone = hwnd_raw.clone();

        thread::Builder::new()
            .name("skyrust-cursor".to_string())
            .spawn(move || unsafe {
                run_cursor_loop(hwnd_clone);
            })
            .ok();

        Self {
            enabled: Arc::new(AtomicBool::new(enabled)),
            hwnd_raw,
            pos_x_norm: Arc::new(AtomicI32::new(500)),
            pos_y_norm: Arc::new(AtomicI32::new(500)),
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

    pub fn position_norm(&self) -> (i32, i32) {
        (
            self.pos_x_norm.load(Ordering::Relaxed),
            self.pos_y_norm.load(Ordering::Relaxed),
        )
    }

    pub fn move_to_norm(&self, x_norm: i32, y_norm: i32) {
        let cx = x_norm.clamp(0, 1000);
        let cy = y_norm.clamp(0, 1000);
        self.pos_x_norm.store(cx, Ordering::Relaxed);
        self.pos_y_norm.store(cy, Ordering::Relaxed);
        if !self.is_enabled() {
            return;
        }
        let raw = *self.hwnd_raw.lock().unwrap();
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(raw as *mut _),
                    WM_CURSOR_MOVE,
                    WPARAM(cx as usize),
                    LPARAM(cy as isize),
                );
            }
        }
    }

    pub fn flash_click(&self) {
        if !self.is_enabled() {
            return;
        }
        let raw = *self.hwnd_raw.lock().unwrap();
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut _), WM_CURSOR_CLICK, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn hide(&self) {
        let raw = *self.hwnd_raw.lock().unwrap();
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut _), WM_CURSOR_HIDE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

unsafe fn run_cursor_loop(hwnd_slot: Arc<std::sync::Mutex<isize>>) {
    let class_name = to_wide_null("SkyRustAiCursorHud");
    let hinstance = GetModuleHandleW(None).unwrap_or_default();

    let wc = WNDCLASSW {
        lpfnWndProc: Some(cursor_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    let _ = RegisterClassW(&wc);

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
        0,
        0,
        CURSOR_W,
        CURSOR_H,
        None,
        None,
        hinstance,
        None,
    ) {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!("AiCursor CreateWindowExW failed: {e}");
            return;
        }
    };

    let _ = SetLayeredWindowAttributes(hwnd, KEY_COLOR, 0, LWA_COLORKEY);
    let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    let _ = ShowWindow(hwnd, SW_HIDE);

    *hwnd_slot.lock().unwrap() = hwnd.0 as isize;

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

unsafe extern "system" fn cursor_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CURSOR_MOVE => {
            let sw = GetSystemMetrics(SM_CXSCREEN).max(1);
            let sh = GetSystemMetrics(SM_CYSCREEN).max(1);
            let xn = (wparam.0 as i32).clamp(0, 1000);
            let yn = (lparam.0 as i32).clamp(0, 1000);
            let px = (xn * sw) / 1000;
            let py = (yn * sh) / 1000;
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                px - TIP_X,
                py - TIP_Y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = KillTimer(hwnd, TIMER_AUTOHIDE);
            let _ = SetTimer(hwnd, TIMER_AUTOHIDE, 15_000, None);
            LRESULT(0)
        }
        WM_CURSOR_CLICK => {
            CLICK_FLASH_ACTIVE.store(true, Ordering::Relaxed);
            let _ = KillTimer(hwnd, TIMER_CLICK_FLASH);
            let _ = SetTimer(hwnd, TIMER_CLICK_FLASH, 200, None);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(hwnd, None, true);
            LRESULT(0)
        }
        WM_CURSOR_HIDE => {
            let _ = KillTimer(hwnd, TIMER_AUTOHIDE);
            let _ = KillTimer(hwnd, TIMER_CLICK_FLASH);
            CLICK_FLASH_ACTIVE.store(false, Ordering::Relaxed);
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_CLICK_FLASH {
                let _ = KillTimer(hwnd, TIMER_CLICK_FLASH);
                CLICK_FLASH_ACTIVE.store(false, Ordering::Relaxed);
                let _ = InvalidateRect(hwnd, None, true);
            } else if wparam.0 == TIMER_AUTOHIDE {
                let _ = KillTimer(hwnd, TIMER_AUTOHIDE);
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_invalid() {
                // Transparent chroma-key background
                let key_brush = CreateSolidBrush(KEY_COLOR);
                let full_rect = RECT {
                    left: 0,
                    top: 0,
                    right: CURSOR_W,
                    bottom: CURSOR_H,
                };
                FillRect(hdc, &full_rect, key_brush);
                let _ = DeleteObject(HGDIOBJ(key_brush.0));

                // Click ripple ring around tip
                if CLICK_FLASH_ACTIVE.load(Ordering::Relaxed) {
                    let ring_pen = CreatePen(PS_SOLID, 2, COLORREF(0x00F8BD38)); // #38bdf8 BGR
                    let old_pen = SelectObject(hdc, HGDIOBJ(ring_pen.0));
                    let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
                    let _ = Ellipse(hdc, TIP_X - 9, TIP_Y - 9, TIP_X + 9, TIP_Y + 9);
                    let _ = SelectObject(hdc, old_pen);
                    let _ = SelectObject(hdc, old_brush);
                    let _ = DeleteObject(HGDIOBJ(ring_pen.0));
                }

                // Glowing cyan arrow pointer with dark crisp outline
                let pts = [
                    POINT { x: TIP_X, y: TIP_Y },
                    POINT { x: TIP_X, y: TIP_Y + 24 },
                    POINT { x: TIP_X + 7, y: TIP_Y + 18 },
                    POINT { x: TIP_X + 12, y: TIP_Y + 28 },
                    POINT { x: TIP_X + 16, y: TIP_Y + 26 },
                    POINT { x: TIP_X + 11, y: TIP_Y + 16 },
                    POINT { x: TIP_X + 19, y: TIP_Y + 16 },
                ];
                let outline_pen = CreatePen(PS_SOLID, 2, COLORREF(0x001E120B)); // deep navy outline
                let fill_brush = CreateSolidBrush(COLORREF(0x00F8BD38)); // glowing cyan #38bdf8
                let old_pen = SelectObject(hdc, HGDIOBJ(outline_pen.0));
                let old_brush = SelectObject(hdc, HGDIOBJ(fill_brush.0));
                let _ = Polygon(hdc, &pts);
                let _ = SelectObject(hdc, old_pen);
                let _ = SelectObject(hdc, old_brush);
                let _ = DeleteObject(HGDIOBJ(outline_pen.0));
                let _ = DeleteObject(HGDIOBJ(fill_brush.0));

                // Compact "AI" badge pill next to pointer
                let pill_brush = CreateSolidBrush(COLORREF(0x002A170F)); // #0f172a
                let pill_pen = CreatePen(PS_SOLID, 1, COLORREF(0x00F8BD38));
                let old_pen2 = SelectObject(hdc, HGDIOBJ(pill_pen.0));
                let old_brush2 = SelectObject(hdc, HGDIOBJ(pill_brush.0));
                let _ = RoundRect(hdc, 30, 26, 62, 46, 10, 10);
                let _ = SelectObject(hdc, old_pen2);
                let _ = SelectObject(hdc, old_brush2);
                let _ = DeleteObject(HGDIOBJ(pill_pen.0));
                let _ = DeleteObject(HGDIOBJ(pill_brush.0));

                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(0x00FCFEF8));
                let font_name = to_wide_null("Segoe UI");
                let font = CreateFontW(
                    13,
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
                let old_font = SelectObject(hdc, HGDIOBJ(font.0));
                let mut badge_rect = RECT {
                    left: 30,
                    top: 26,
                    right: 62,
                    bottom: 46,
                };
                let mut label_w: Vec<u16> = "AI".encode_utf16().collect();
                if !label_w.is_empty() {
                    DrawTextW(
                        hdc,
                        &mut label_w,
                        &mut badge_rect,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                }
                let _ = SelectObject(hdc, old_font);
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
