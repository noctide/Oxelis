//! Whole-virtual-desktop capture with GDI.
//!
//! This is the simplest path that has the property we need: it copies what is on screen *right
//! now*, including layered windows (popup menus, tooltips) thanks to `CAPTUREBLT`. Windows
//! Graphics Capture is the planned replacement; the frame handed to workers stays the same.
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS,
    SRCCOPY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN,
};

pub struct Frame {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// BGRA, top-down, `width * 4` bytes per row, alpha forced to 255.
    pub bgra: Vec<u8>,
}

pub fn capture_virtual_screen() -> Result<Frame, String> {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if w <= 0 || h <= 0 {
            return Err(format!("virtual screen has no size ({w}x{h})"));
        }

        let screen = GetDC(null_mut());
        if screen.is_null() {
            return Err("GetDC(NULL) failed".into());
        }
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        if mem.is_null() || bmp.is_null() {
            if !bmp.is_null() {
                DeleteObject(bmp);
            }
            if !mem.is_null() {
                DeleteDC(mem);
            }
            ReleaseDC(null_mut(), screen);
            return Err("could not create a compatible DC/bitmap".into());
        }
        let old = SelectObject(mem, bmp);

        let blt_ok = BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY | CAPTUREBLT) != 0;

        let mut bgra = vec![0u8; w as usize * h as usize * 4];
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h; // negative = top-down
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let lines = if blt_ok {
            GetDIBits(mem, bmp, 0, h as u32, bgra.as_mut_ptr() as *mut c_void, &mut info, DIB_RGB_COLORS)
        } else {
            0
        };

        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(null_mut(), screen);

        if !blt_ok {
            return Err("BitBlt failed".into());
        }
        if lines != h {
            return Err(format!("GetDIBits copied {lines} of {h} rows"));
        }
        for px in bgra.chunks_exact_mut(4) {
            px[3] = 255; // BI_RGB leaves alpha undefined
        }
        Ok(Frame { x, y, width: w as u32, height: h as u32, bgra })
    }
}
