//! Full-screen region-selection overlay.
//!
//! Shows the frozen frame dimmed over the whole virtual desktop; dragging reveals the selected
//! part at full brightness. The frame was captured by the daemon *before* this window existed,
//! so transient UI (menus, tooltips) is already in the picture and cannot be lost here.
use crate::select::{self, Rect};
use oxelis_ipc::FrameHeader;
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{copy_nonoverlapping, null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, FrameRect, GetDC,
    InvalidateRect, ReleaseDC, SelectObject, SetBkMode, SetTextColor, SetViewportOrgEx, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT,
    DT_CENTER, HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ, PAINTSTRUCT,
    SRCCOPY, TRANSPARENT, UpdateWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, LoadCursorW,
    PostQuitMessage, RegisterClassW, SetCursor, SetForegroundWindow, ShowWindow, TranslateMessage,
    IDC_CROSS, MSG, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_DESTROY, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR,
    WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub enum Outcome {
    /// `bgra` is the selected region, tightly packed (`rect.w * 4` bytes per row).
    Selected { rect: Rect, bgra: Vec<u8> },
    Cancelled,
    Failed(String),
}

const ACCENT: u32 = rgb(0x4C, 0x8D, 0xFF);
const LABEL_BG: u32 = rgb(0x14, 0x1B, 0x34);
const WHITE: u32 = rgb(0xFF, 0xFF, 0xFF);
const MIN_SELECTION: i32 = 4;

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16 // COLORREF is 0x00BBGGRR
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Dib {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
}

struct State {
    width: i32,
    height: i32,
    /// Top-left of the frame on the virtual desktop (physical pixels, may be negative).
    origin: (i32, i32),
    orig: Dib,
    dim: Dib,
    font: HFONT,
    accent: HBRUSH,
    label_bg: HBRUSH,
    /// Anchor and current point while the button is held.
    drag: Option<((i32, i32), (i32, i32))>,
    /// Selection as last invalidated, so the next move repaints both old and new areas.
    shown: Option<Rect>,
    activated: bool,
    outcome: Option<Outcome>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// What a message handler decided; acted on *after* the state borrow is released, because
/// `DestroyWindow` re-enters the window procedure.
enum Action {
    None,
    Close,
}

unsafe fn make_dib(screen: HDC, w: i32, h: i32) -> Option<Dib> {
    let mut bi: BITMAPINFO = zeroed();
    bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w;
    bi.bmiHeader.biHeight = -h; // top-down
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut c_void = null_mut();
    let bmp = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if bmp.is_null() || bits.is_null() {
        return None;
    }
    let dc = CreateCompatibleDC(screen);
    if dc.is_null() {
        DeleteObject(bmp);
        return None;
    }
    let old = SelectObject(dc, bmp);
    Some(Dib { dc, bmp, old, bits: bits as *mut u8 })
}

unsafe fn free_dib(d: &Dib) {
    SelectObject(d.dc, d.old);
    DeleteObject(d.bmp);
    DeleteDC(d.dc);
}

/// Runs the overlay until the user selects, cancels or something fails.
pub fn run(header: &FrameHeader, pixels: &[u8], spawned_ms: u64) -> Outcome {
    unsafe {
        let (w, h) = (header.width as i32, header.height as i32);
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return Outcome::Failed("GetDC(NULL) failed".into());
        }
        let orig = make_dib(screen, w, h);
        let dim = make_dib(screen, w, h);
        ReleaseDC(null_mut(), screen);
        let (Some(orig), Some(dim)) = (orig, dim) else {
            return Outcome::Failed("could not create the frame bitmaps".into());
        };

        // frame -> original bitmap (row by row: the frame may have padding), original -> dimmed
        let row = w as usize * 4;
        for y in 0..h as usize {
            copy_nonoverlapping(pixels.as_ptr().add(y * header.stride as usize), orig.bits.add(y * row), row);
        }
        copy_nonoverlapping(orig.bits, dim.bits, row * h as usize);
        select::dim_pixels(std::slice::from_raw_parts_mut(dim.bits, row * h as usize));

        let face = wide("Microsoft YaHei UI");
        let font = CreateFontW(
            -18, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0,
            face.as_ptr(),
        );
        let state = State {
            width: w,
            height: h,
            origin: (header.origin_x, header.origin_y),
            orig,
            dim,
            font,
            accent: CreateSolidBrush(ACCENT),
            label_bg: CreateSolidBrush(LABEL_BG),
            drag: None,
            shown: None,
            activated: false,
            outcome: None,
        };
        STATE.with(|s| *s.borrow_mut() = Some(state));

        let outcome = show(header, spawned_ms);

        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().take() {
                free_dib(&st.orig);
                free_dib(&st.dim);
                DeleteObject(st.font);
                DeleteObject(st.accent);
                DeleteObject(st.label_bg);
            }
        });
        outcome
    }
}

unsafe fn show(header: &FrameHeader, spawned_ms: u64) -> Outcome {
    let hinst = GetModuleHandleW(null());
    let class = wide("OxelisSelectionOverlay");
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(wndproc);
    wc.hInstance = hinst;
    wc.lpszClassName = class.as_ptr();
    wc.hCursor = LoadCursorW(null_mut(), IDC_CROSS);
    if RegisterClassW(&wc) == 0 {
        return Outcome::Failed("RegisterClassW failed".into());
    }
    // Covers the whole virtual desktop; top-most, no taskbar button.
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        class.as_ptr(),
        wide("Oxelis").as_ptr(),
        WS_POPUP,
        header.origin_x,
        header.origin_y,
        header.width as i32,
        header.height as i32,
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
    if hwnd.is_null() {
        return Outcome::Failed("CreateWindowExW failed".into());
    }
    ShowWindow(hwnd, SW_SHOW);
    UpdateWindow(hwnd); // paints synchronously, so the timing below is "on screen"
    SetForegroundWindow(hwnd);
    SetFocus(hwnd);
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    println!(
        "overlay on screen {} ms after capture ({} ms after worker start)",
        since.saturating_sub(header.captured_at_unix_ms),
        since.saturating_sub(spawned_ms)
    );

    let mut msg: MSG = zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    STATE
        .with(|s| s.borrow_mut().as_mut().and_then(|st| st.outcome.take()))
        .unwrap_or(Outcome::Cancelled)
}

fn lparam_xy(lparam: LPARAM) -> (i32, i32) {
    ((lparam & 0xFFFF) as u16 as i16 as i32, ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32)
}

fn to_rect(r: Rect) -> RECT {
    RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1, // we paint every pixel ourselves
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_SETCURSOR => {
            SetCursor(LoadCursorW(null_mut(), IDC_CROSS));
            1
        }
        WM_ACTIVATE => {
            let inactive = (wparam & 0xFFFF) as u32 == WA_INACTIVE;
            let action = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let Some(st) = b.as_mut() else { return Action::None };
                if !inactive {
                    st.activated = true;
                    Action::None
                } else if st.activated && st.outcome.is_none() {
                    st.outcome = Some(Outcome::Cancelled); // user switched away
                    Action::Close
                } else {
                    Action::None
                }
            });
            if matches!(action, Action::Close) {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let p = lparam_xy(lparam);
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.drag = Some((p, p));
                }
            });
            SetCapture(hwnd);
            InvalidateRect(hwnd, null(), 0); // the hint text goes away
            0
        }
        WM_MOUSEMOVE => {
            let p = lparam_xy(lparam);
            let dirty = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let st = b.as_mut()?;
                let (anchor, _) = st.drag?;
                st.drag = Some((anchor, p));
                let now = select::clamp(select::normalize(anchor, p), st.width, st.height);
                // repaint everything the old and the new selection can have drawn (border + label)
                let w = st.width;
                let area = match (st.shown, now) {
                    (Some(a), Some(b)) => Some(select::dirty_rect(a, w).union(&select::dirty_rect(b, w))),
                    (Some(a), None) => Some(select::dirty_rect(a, w)),
                    (None, Some(b)) => Some(select::dirty_rect(b, w)),
                    (None, None) => None,
                };
                st.shown = now;
                area
            });
            if let Some(a) = dirty {
                let r = to_rect(a);
                InvalidateRect(hwnd, &r, 0);
            }
            0
        }
        WM_LBUTTONUP => {
            let action = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let Some(st) = b.as_mut() else { return Action::None };
                let Some((anchor, cur)) = st.drag.take() else { return Action::None };
                match select::clamp(select::normalize(anchor, cur), st.width, st.height) {
                    Some(r) if r.w >= MIN_SELECTION && r.h >= MIN_SELECTION => {
                        let total = st.width as usize * 4 * st.height as usize;
                        let all = std::slice::from_raw_parts(st.orig.bits, total);
                        st.outcome = Some(Outcome::Selected { rect: r, bgra: select::crop(all, st.width as usize * 4, r) });
                        Action::Close
                    }
                    _ => {
                        st.shown = None; // a plain click: keep the overlay open
                        Action::None
                    }
                }
            });
            ReleaseCapture();
            match action {
                Action::Close => {
                    DestroyWindow(hwnd);
                }
                Action::None => {
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        WM_RBUTTONUP => {
            cancel(hwnd);
            0
        }
        WM_KEYDOWN if wparam as u16 == VK_ESCAPE => {
            cancel(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn cancel(hwnd: HWND) {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.outcome.get_or_insert(Outcome::Cancelled);
        }
    });
    DestroyWindow(hwnd);
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let hdc = BeginPaint(hwnd, &mut ps); // may send WM_ERASEBKGND, so no state borrow is held yet
    let pr = ps.rcPaint;
    let (pw, ph) = (pr.right - pr.left, pr.bottom - pr.top);
    if pw > 0 && ph > 0 {
        STATE.with(|s| {
            let b = s.borrow();
            let Some(st) = b.as_ref() else { return };
            // Draw into an off-screen bitmap of the dirty area, then copy it over in one go.
            let mem = CreateCompatibleDC(hdc);
            let bmp = CreateCompatibleBitmap(hdc, pw, ph);
            let old = SelectObject(mem, bmp);
            SetViewportOrgEx(mem, -pr.left, -pr.top, null_mut());

            BitBlt(mem, pr.left, pr.top, pw, ph, st.dim.dc, pr.left, pr.top, SRCCOPY);
            let selection = st.drag.and_then(|(a, c)| select::clamp(select::normalize(a, c), st.width, st.height));
            match selection {
                Some(sel) => {
                    BitBlt(mem, sel.x, sel.y, sel.w, sel.h, st.orig.dc, sel.x, sel.y, SRCCOPY);
                    // border drawn just outside the selection so its pixels stay untouched
                    FrameRect(mem, &to_rect(sel.inflate(1)), st.accent);
                    FrameRect(mem, &to_rect(sel.inflate(2)), st.accent);
                    draw_label(mem, st, &select::label_text(sel, st.origin), Some(sel));
                }
                None if st.drag.is_none() => {
                    draw_label(mem, st, "拖动鼠标选择区域   ·   Esc 或右键取消", None);
                }
                None => {}
            }

            BitBlt(hdc, pr.left, pr.top, pw, ph, mem, pr.left, pr.top, SRCCOPY);
            SelectObject(mem, old);
            DeleteObject(bmp);
            DeleteDC(mem);
        });
    }
    EndPaint(hwnd, &ps);
}

/// A small dark box with white text: next to the selection, or centered near the top when
/// there is no selection yet. The text may have several lines.
unsafe fn draw_label(dc: HDC, st: &State, text: &str, sel: Option<Rect>) {
    let old_font = SelectObject(dc, st.font);
    let wtext = wide(text);
    let mut measure = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    DrawTextW(dc, wtext.as_ptr(), -1, &mut measure, DT_CALCRECT);
    // Never exceed the sizes `select::dirty_rect` repaints, whatever the font measured: an oversize
    // label would leave a ghost behind when the selection moves (the text is clipped instead).
    let lw = (measure.right - measure.left + 20).min(select::LABEL_MAX_W);
    let lh = (measure.bottom - measure.top + 10).min(select::LABEL_MAX_H);
    let (x, y) = match sel {
        Some(sel) => select::label_position(sel, lw, lh, st.width, st.height),
        None => ((st.width - lw) / 2, 48),
    };
    FillRect(dc, &RECT { left: x, top: y, right: x + lw, bottom: y + lh }, st.label_bg);
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, WHITE);
    let mut r = RECT { left: x + 10, top: y + 5, right: x + lw - 10, bottom: y + lh - 5 };
    DrawTextW(dc, wtext.as_ptr(), -1, &mut r, DT_CENTER);
    SelectObject(dc, old_font);
}
