//! A pinned picture (docs/design.md 31.1, "钉图"): a borderless window that stays on top of
//! everything, showing the selection where it was. Drag to move, wheel to zoom, Ctrl+C to copy,
//! Esc / right click / double click to close.
//!
//! All pins live in one process: the first `--pin` becomes the host (a hidden window that receives
//! the file names of further pins with `WM_COPYDATA`) and ends when its last pin is closed. Later
//! `--pin` runs only hand their file over and exit, so ten pins cost one process, not ten.
//!
//! The picture arrives in a temporary file: `OXPIN1`, width and height as little-endian u32, then
//! the BGRA pixels. The pin reads it and deletes it.

use super::clip::copy_image;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, FrameRect, CreateSolidBrush, DeleteObject, SetStretchBltMode, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HALFTONE, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, VK_CONTROL, VK_ESCAPE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, HWND_MESSAGE, WM_COPYDATA, DispatchMessageW, GetCursorPos, GetMessageW, GetWindowRect, LoadCursorW, PostQuitMessage,
    RegisterClassW, SendMessageW, SetWindowPos, ShowWindow, TranslateMessage, HTCAPTION, IDC_SIZEALL, MSG, SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOWNOACTIVATE,
    WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_NCLBUTTONDOWN, WM_PAINT, WM_RBUTTONUP, WNDCLASSW, CS_DBLCLKS,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Pin {
    w: i32,
    h: i32,
    bgra: Vec<u8>,
    /// Zoom, 1.0 = the size it was captured at.
    scale: f32,
}

thread_local! {
    /// The pins of this process, by window.
    static PINS: RefCell<HashMap<isize, Pin>> = RefCell::new(HashMap::new());
}

const PIN_CLASS: &str = "OxelisPin";
const HOST_CLASS: &str = "OxelisPinHost";
/// `dwData` of the `WM_COPYDATA` that carries a pin: "file\nx\ny".
const COPY_PIN: usize = 0x5049_4E31;


/// Reads the hand-over file written by the overlay.
pub fn read(path: &Path) -> Result<(i32, i32, Vec<u8>), String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if data.len() < 14 || &data[..6] != b"OXPIN1" {
        return Err("not a pin file".into());
    }
    let w = u32::from_le_bytes([data[6], data[7], data[8], data[9]]) as i32;
    let h = u32::from_le_bytes([data[10], data[11], data[12], data[13]]) as i32;
    if w <= 0 || h <= 0 || data.len() != 14 + w as usize * h as usize * 4 {
        return Err("the pin file is damaged".into());
    }
    Ok((w, h, data[14..].to_vec()))
}

/// The bytes of a hand-over file.
pub fn encode(w: i32, h: i32, bgra: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(14 + bgra.len());
    out.extend_from_slice(b"OXPIN1");
    out.extend_from_slice(&(w as u32).to_le_bytes());
    out.extend_from_slice(&(h as u32).to_le_bytes());
    out.extend_from_slice(bgra);
    out
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            PINS.with(|p| {
                if let Some(pin) = p.borrow().get(&(hwnd as isize)) {
                    let mut rc: RECT = std::mem::zeroed();
                    windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
                    let mut bmi: BITMAPINFO = std::mem::zeroed();
                    bmi.bmiHeader = BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: pin.w,
                        biHeight: -pin.h,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB,
                        biSizeImage: 0,
                        biXPelsPerMeter: 0,
                        biYPelsPerMeter: 0,
                        biClrUsed: 0,
                        biClrImportant: 0,
                    };
                    SetStretchBltMode(dc, HALFTONE);
                    StretchDIBits(dc, 0, 0, rc.right, rc.bottom, 0, 0, pin.w, pin.h, pin.bgra.as_ptr() as *const _, &bmi, DIB_RGB_COLORS, SRCCOPY);
                    let edge = CreateSolidBrush(0x00FF_8D4C); // the accent colour of the overlay (BGR)
                    FrameRect(dc, &rc, edge);
                    DeleteObject(edge);
                }
            });
            EndPaint(hwnd, &ps);
            0
        }
        WM_LBUTTONDOWN => {
            // drag the whole window by its picture
            ReleaseCapture();
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
            0
        }
        WM_MOUSEWHEEL => {
            let notches = (((wparam >> 16) & 0xFFFF) as u16 as i16 as i32) as f32 / 120.0;
            PINS.with(|p| {
                if let Some(pin) = p.borrow_mut().get_mut(&(hwnd as isize)) {
                    let old = pin.scale;
                    pin.scale = (pin.scale * 1.1f32.powf(notches)).clamp(0.1, 6.0);
                    // zoom about the point under the mouse
                    let mut rect: RECT = std::mem::zeroed();
                    GetWindowRect(hwnd, &mut rect);
                    let mut cur = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut cur);
                    let k = pin.scale / old;
                    let (nw, nh) = ((pin.w as f32 * pin.scale).round() as i32, (pin.h as f32 * pin.scale).round() as i32);
                    let (nx, ny) = (cur.x - ((cur.x - rect.left) as f32 * k) as i32, cur.y - ((cur.y - rect.top) as f32 * k) as i32);
                    SetWindowPos(hwnd, null_mut(), nx, ny, nw, nh, SWP_NOZORDER | SWP_NOACTIVATE);
                }
            });
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_KEYDOWN => {
            if wparam as u16 == VK_ESCAPE {
                DestroyWindow(hwnd);
            } else if wparam as u8 == b'C' && GetKeyState(VK_CONTROL as i32) < 0 {
                PINS.with(|p| {
                    if let Some(pin) = p.borrow().get(&(hwnd as isize)) {
                        copy_image(hwnd, &pin.bgra, pin.w, pin.h);
                    }
                });
            }
            0
        }
        WM_RBUTTONUP | WM_LBUTTONDBLCLK => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            // the host ends with its last pin
            let left = PINS.with(|p| {
                let mut p = p.borrow_mut();
                p.remove(&(hwnd as isize));
                p.len()
            });
            if left == 0 {
                PostQuitMessage(0);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA && lparam != 0 {
        let cd = &*(lparam as *const COPYDATASTRUCT);
        if cd.dwData == COPY_PIN && !cd.lpData.is_null() && cd.cbData < 4096 {
            let text = String::from_utf8_lossy(std::slice::from_raw_parts(cd.lpData as *const u8, cd.cbData as usize)).to_string();
            match crate::pinreq::parse_request(&text, &std::env::temp_dir()) {
                Some((file, x, y)) => {
                    if let Err(e) = open_pin(&file, x, y) {
                        eprintln!("pin: {e}");
                    }
                }
                None => eprintln!("pin: refused a request that is not a pin file of ours"),
            }
        }
        return 1;
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Creates one pin window from a hand-over file (and deletes the file).
unsafe fn open_pin(file: &Path, x: i32, y: i32) -> Result<(), String> {
    let (w, h, bgra) = read(file)?;
    let _ = std::fs::remove_file(file);
    let hinst = GetModuleHandleW(null());
    let hwnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, wide(PIN_CLASS).as_ptr(), wide("Oxelis pin").as_ptr(), WS_POPUP, x, y, w, h, null_mut(), null_mut(), hinst, null());
    if hwnd.is_null() {
        return Err("cannot create the pin window".into());
    }
    PINS.with(|p| p.borrow_mut().insert(hwnd as isize, Pin { w, h, bgra, scale: 1.0 }));
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    Ok(())
}

/// Shows the picture of `file` at screen position (x, y): in the running pin host if there is one,
/// otherwise this process becomes the host and stays until the last pin is closed.
pub fn run(file: &Path, x: i32, y: i32) -> Result<(), String> {
    // SAFETY: plain Win32 calls on this thread; the COPYDATA buffer outlives the (synchronous) send
    unsafe {
        let host = FindWindowExW(HWND_MESSAGE, null_mut(), wide(HOST_CLASS).as_ptr(), null());
        if !host.is_null() {
            let text = format!("{}\n{x}\n{y}", file.display());
            let cd = COPYDATASTRUCT { dwData: COPY_PIN, cbData: text.len() as u32, lpData: text.as_ptr() as *mut _ };
            if SendMessageW(host, WM_COPYDATA, 0, &cd as *const _ as LPARAM) != 0 {
                return Ok(());
            }
            // the host did not take it (it was closing): fall through and become the host
        }
        let hinst = GetModuleHandleW(null());
        let pin_class = wide(PIN_CLASS);
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.style = CS_DBLCLKS;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.lpszClassName = pin_class.as_ptr();
        wc.hCursor = LoadCursorW(null_mut(), IDC_SIZEALL);
        RegisterClassW(&wc);
        let host_class = wide(HOST_CLASS);
        let mut hc: WNDCLASSW = std::mem::zeroed();
        hc.lpfnWndProc = Some(host_proc);
        hc.hInstance = hinst;
        hc.lpszClassName = host_class.as_ptr();
        RegisterClassW(&hc);
        // a message-only window: invisible, found by class name
        CreateWindowExW(0, host_class.as_ptr(), wide("Oxelis pin host").as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), hinst, null());
        open_pin(file, x, y)?;
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hand_over_file_round_trips_and_damage_is_noticed() {
        let px = vec![1u8, 2, 3, 255, 4, 5, 6, 255];
        let bytes = encode(2, 1, &px);
        let dir = std::env::temp_dir().join(format!("oxelis-pin-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.raw");
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(read(&path).unwrap(), (2, 1, px));
        std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        assert!(read(&path).unwrap_err().contains("damaged"));
        std::fs::write(&path, b"nonsense nonsense").unwrap();
        assert!(read(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
