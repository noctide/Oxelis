//! A pinned picture (docs/design.md 31.1, "钉图"): a borderless window that stays on top of
//! everything, showing the selection where it was. Drag to move, wheel to zoom, Ctrl+wheel to rotate, R / Shift+R to rotate, Ctrl+C to copy, Ctrl+S to save,
//! Esc / right click / double click to close.
//!
//! All pins live in one process: the first `--pin` becomes the host (a hidden window that receives
//! the file names of further pins with `WM_COPYDATA`) and ends when its last pin is closed. Later
//! `--pin` runs only hand their file over and exit, so ten pins cost one process, not ten.
//!
//! The picture arrives in a temporary file: `OXPIN1` (or `OXPINR` for a 90° start), width and height as little-endian u32, then
//! the BGRA pixels. The pin reads it and deletes it.

use super::clip::copy_image;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    TextOutW, InvalidateRect, BeginPaint, EndPaint, FrameRect, CreateSolidBrush, DeleteObject, SetStretchBltMode, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HALFTONE, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, VK_CONTROL, VK_ESCAPE, VK_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, HWND_MESSAGE, WM_COPYDATA, DispatchMessageW, GetCursorPos, GetMessageW, GetWindowRect, LoadCursorW, PostQuitMessage,
    RegisterClassW, SendMessageW, SetWindowPos, ShowWindow, TranslateMessage, HTCAPTION, IDC_SIZEALL, MSG, SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOWNOACTIVATE,
    SetTimer, KillTimer, WM_TIMER, WM_CHAR, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_NCLBUTTONDOWN, WM_PAINT, WM_RBUTTONUP, WNDCLASSW, CS_DBLCLKS,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Image {
    w: i32,
    h: i32,
    bgra: Vec<u8>,
}

struct Pin {
    source: Image,
    rotated: Option<Image>,
    angle: f64,
    input: String,
    show_angle: bool,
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
fn read(path: &Path) -> Result<(i32, i32, Vec<u8>, bool), String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if data.len() < 14 || !matches!(&data[..6], b"OXPIN1" | b"OXPINR") {
        return Err("not a pin file".into());
    }
    let w = u32::from_le_bytes([data[6], data[7], data[8], data[9]]) as i32;
    let h = u32::from_le_bytes([data[10], data[11], data[12], data[13]]) as i32;
    if w <= 0 || h <= 0 || data.len() != 14 + w as usize * h as usize * 4 {
        return Err("the pin file is damaged".into());
    }
    Ok((w, h, data[14..].to_vec(), data[5] == b'R'))
}

/// The bytes of a hand-over file.
pub fn encode(w: i32, h: i32, bgra: &[u8], rotate: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(14 + bgra.len());
    out.extend_from_slice(if rotate { b"OXPINR" } else { b"OXPIN1" });
    out.extend_from_slice(&(w as u32).to_le_bytes());
    out.extend_from_slice(&(h as u32).to_le_bytes());
    out.extend_from_slice(bgra);
    out
}

impl Image {
    // Map destination pixel centres back to the original, never to an earlier preview.
    fn rotate(&self, degrees: f64) -> Image {
        let (w, h) = (self.w as usize, self.h as usize);
        if degrees % 90.0 == 0.0 {
            let mut bgra = vec![0; self.bgra.len()];
            for (y, row) in self.bgra.chunks_exact(w * 4).enumerate() {
                for (x, pixel) in row.chunks_exact(4).enumerate() {
                    let i = match degrees as i32 {
                        90 => x * h + h - 1 - y,
                        180 => w * h - 1 - (y * w + x),
                        270 => (w - 1 - x) * h + y,
                        _ => y * w + x,
                    };
                    bgra[4 * i..4 * i + 4].copy_from_slice(pixel);
                }
            }
            let (w, h) = if degrees % 180.0 == 0.0 { (self.w, self.h) } else { (self.h, self.w) };
            return Image { w, h, bgra };
        }
        let (sin, cos) = degrees.to_radians().sin_cos();
        let nw = (w as f64 * cos.abs() + h as f64 * sin.abs()).ceil() as usize;
        let nh = (h as f64 * cos.abs() + w as f64 * sin.abs()).ceil() as usize;
        let mut bgra = vec![255; nw * nh * 4];
        for (y, row) in bgra.chunks_exact_mut(nw * 4).enumerate() {
            let dy = y as f64 - (nh - 1) as f64 * 0.5;
            for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                let dx = x as f64 - (nw - 1) as f64 * 0.5;
                let sx = dx * cos + dy * sin + (w - 1) as f64 * 0.5;
                let sy = dy * cos - dx * sin + (h - 1) as f64 * 0.5;
                // Blend the outer half-pixel into the white canvas, including one-pixel lines.
                let coverage = ((sx + 1.0).min(w as f64 - sx).min(1.0)).max(0.0)
                    * ((sy + 1.0).min(h as f64 - sy).min(1.0)).max(0.0);
                if coverage == 0.0 { continue; }
                let (x0, y0) = (sx as usize, sy as usize);
                let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
                let (fx, fy) = ((sx - x0 as f64).max(0.0), (sy - y0 as f64).max(0.0));
                for c in 0..3 {
                    let sample = |x, y| self.bgra[4 * (y * w + x) + c] as f64;
                    let a = sample(x0, y0) * (1.0 - fx) + sample(x1, y0) * fx;
                    let b = sample(x0, y1) * (1.0 - fx) + sample(x1, y1) * fx;
                    let value = a * (1.0 - fy) + b * fy;
                    pixel[c] = (255.0 + (value - 255.0) * coverage).round() as u8;
                }
            }
        }
        Image { w: nw as i32, h: nh as i32, bgra }
    }
}

impl Pin {
    fn image(&self) -> &Image { self.rotated.as_ref().unwrap_or(&self.source) }

    fn size(&self) -> (i32, i32) {
        let scaled = |n| ((n as f32 * self.scale).round() as i32).max(1);
        (scaled(self.image().w), scaled(self.image().h))
    }

    fn set_angle(&mut self, angle: f64) {
        self.angle = angle.rem_euclid(360.0);
        self.input.clear();
        self.rotated = (self.angle != 0.0).then(|| self.source.rotate(self.angle));
    }
}

enum Turn { Absolute(f64), Relative(f64) }

unsafe fn turn(hwnd: HWND, turn: Turn) {
    let size = PINS.with(|p| {
        let mut pins = p.borrow_mut();
        let pin = pins.get_mut(&(hwnd as isize))?;
        pin.set_angle(match turn {
            Turn::Absolute(angle) => angle,
            Turn::Relative(delta) => pin.angle + delta,
        });
        pin.show_angle = true;
        Some(pin.size())
    });
    if let Some((w, h)) = size {
        SetTimer(hwnd, 1, 1200, None);
        let mut rect: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut rect);
        let x = rect.left + (rect.right - rect.left) / 2 - w / 2;
        let y = rect.top + (rect.bottom - rect.top) / 2 - h / 2;
        SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            PINS.with(|p| {
                if let Some(pin) = p.borrow().get(&(hwnd as isize)) {
                    let image = pin.image();
                    let mut rc: RECT = std::mem::zeroed();
                    windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
                    let mut bmi: BITMAPINFO = std::mem::zeroed();
                    bmi.bmiHeader = BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: image.w,
                        biHeight: -image.h,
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
                    StretchDIBits(dc, 0, 0, rc.right, rc.bottom, 0, 0, image.w, image.h, image.bgra.as_ptr() as *const _, &bmi, DIB_RGB_COLORS, SRCCOPY);
                    let edge = CreateSolidBrush(0x00FF_8D4C); // the accent colour of the overlay (BGR)
                    FrameRect(dc, &rc, edge);
                    DeleteObject(edge);
                    if !pin.input.is_empty() || pin.show_angle {
                        let label = if pin.input.is_empty() {
                            wide(&format!(" {:.2}° ", pin.angle))
                        } else {
                            wide(&format!(" {}° ", pin.input))
                        };
                        TextOutW(dc, 2, 2, label.as_ptr(), label.len() as i32 - 1);
                    }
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
            if wparam & 0x0008 != 0 { // MK_CONTROL
                let delta = (wparam >> 16) as i16 as f64 / 120.0;
                turn(hwnd, Turn::Relative(delta));
                return 0;
            }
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
                    let (nw, nh) = pin.size();
                    let (nx, ny) = (cur.x - ((cur.x - rect.left) as f32 * k) as i32, cur.y - ((cur.y - rect.top) as f32 * k) as i32);
                    SetWindowPos(hwnd, null_mut(), nx, ny, nw, nh, SWP_NOZORDER | SWP_NOACTIVATE);
                }
            });
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_TIMER if wparam == 1 => {
            KillTimer(hwnd, 1);
            PINS.with(|p| {
                if let Some(pin) = p.borrow_mut().get_mut(&(hwnd as isize)) {
                    pin.show_angle = false;
                }
            });
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_CHAR => {
            let angle = PINS.with(|p| {
                let mut pins = p.borrow_mut();
                let input = &mut pins.get_mut(&(hwnd as isize))?.input;
                match char::from_u32(wparam as u32)? {
                    '\r' => return input.parse::<f64>().ok(),
                    '\x08' => { input.pop(); }
                    '-' if input.is_empty() => input.push('-'),
                    '.' | ',' if !input.contains('.') => input.push('.'),
                    c if c.is_ascii_digit() && input.len() < 12 => input.push(c),
                    _ => return None,
                }
                None
            });
            if let Some(angle) = angle { turn(hwnd, Turn::Absolute(angle)); }
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_KEYDOWN => {
            if wparam as u16 == VK_ESCAPE {
                let cancelled = PINS.with(|p| p.borrow_mut().get_mut(&(hwnd as isize))
                    .is_some_and(|pin| !std::mem::take(&mut pin.input).is_empty()));
                if cancelled { InvalidateRect(hwnd, null(), 0); } else { DestroyWindow(hwnd); }
            } else if wparam == b'R' as usize && lparam & (1 << 30) == 0 {
                turn(hwnd, Turn::Relative(if GetKeyState(VK_SHIFT as i32) < 0 { -90.0 } else { 90.0 }));
            } else if wparam == b'S' as usize && GetKeyState(VK_CONTROL as i32) < 0 && lparam & (1 << 30) == 0 {
                PINS.with(|p| {
                    if let Some(pin) = p.borrow().get(&(hwnd as isize)) {
                        let image = pin.image();
                        if let Err(e) = super::overlay::save_png(&image.bgra, image.w, image.h) {
                            eprintln!("saving failed: {e}");
                        }
                    }
                });
            } else if wparam as u8 == b'C' && GetKeyState(VK_CONTROL as i32) < 0 {
                PINS.with(|p| {
                    if let Some(pin) = p.borrow().get(&(hwnd as isize)) {
                        let image = pin.image();
                        copy_image(hwnd, &image.bgra, image.w, image.h);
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
    let (w, h, bgra, rotate) = read(file)?;
    let _ = std::fs::remove_file(file);
    let hinst = GetModuleHandleW(null());
    let hwnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, wide(PIN_CLASS).as_ptr(), wide("Oxelis pin").as_ptr(), WS_POPUP, x, y, w, h, null_mut(), null_mut(), hinst, null());
    if hwnd.is_null() {
        return Err("cannot create the pin window".into());
    }
    PINS.with(|p| p.borrow_mut().insert(hwnd as isize, Pin { source: Image { w, h, bgra }, rotated: None, angle: 0.0, input: String::new(), show_angle: false, scale: 1.0 }));
    if rotate { turn(hwnd, Turn::Absolute(90.0)); }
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
    fn quarter_turns_preserve_every_channel_and_reverse_each_other() {
        let pixels = |ids: &[u8]| ids.iter().flat_map(|&i| [i, i + 10, i + 20, i + 30]).collect::<Vec<_>>();
        let src = pixels(&[1, 2, 3, 4, 5, 6]);
        let image = Image { w: 3, h: 2, bgra: src };
        let right = image.rotate(90.0);
        assert_eq!((right.w, right.h), (2, 3));
        assert_eq!(right.bgra, pixels(&[4, 1, 5, 2, 6, 3]));
        assert_eq!(right.rotate(270.0).bgra, image.bgra);
        assert_eq!(image.rotate(270.0).bgra, pixels(&[3, 6, 2, 5, 1, 4]));
        assert_eq!(image.rotate(180.0).bgra, pixels(&[6, 5, 4, 3, 2, 1]));
    }

    #[test]
    fn fractional_turns_use_the_original_and_expand_the_canvas() {
        let dot = Image { w: 1, h: 1, bgra: vec![0; 4] };
        assert!(dot.rotate(45.0).bgra.iter().any(|&v| v < 255));
        let source = Image { w: 3, h: 3, bgra: (0..9).flat_map(|i| [i * 20, 0, 10, 255]).collect() };
        let mut pin = Pin { source, rotated: None, angle: 0.0, input: String::new(), show_angle: false, scale: 2.0 };
        pin.set_angle(-12.5);
        assert_eq!(pin.angle, 347.5);
        assert_eq!(pin.size(), (8, 8));
        pin.set_angle(45.0);
        assert_eq!(pin.size(), (10, 10));
        let px = &pin.image().bgra;
        assert_eq!(&px[..4], &[255; 4]);
        assert_eq!(&px[48..52], &[80, 0, 10, 255]);
        assert_eq!(px[52], 52);
        pin.set_angle(360.0);
        assert!(pin.rotated.is_none());
        assert_eq!(pin.size(), (6, 6));
    }

    #[test]
    fn the_hand_over_file_round_trips_and_damage_is_noticed() {
        let px = vec![1u8, 2, 3, 255, 4, 5, 6, 255];
        let bytes = encode(2, 1, &px, false);
        let dir = std::env::temp_dir().join(format!("oxelis-pin-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.raw");
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(read(&path).unwrap(), (2, 1, px, false));
        std::fs::write(&path, encode(2, 1, &[0; 8], true)).unwrap();
        assert!(read(&path).unwrap().3);
        std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        assert!(read(&path).unwrap_err().contains("damaged"));
        std::fs::write(&path, b"nonsense nonsense").unwrap();
        assert!(read(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
