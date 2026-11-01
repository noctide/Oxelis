//! Putting a picture on the clipboard.

use std::ptr::copy_nonoverlapping;
use windows_sys::Win32::Foundation::{GlobalFree, HWND};
use windows_sys::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

/// Puts the pixels (BGRA, top-down, `w x h`) on the clipboard as a bitmap (CF_DIB: bottom-up, alpha forced opaque).
pub unsafe fn copy_image(hwnd: HWND, bgra: &[u8], w: i32, h: i32) -> bool {
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: (w * h * 4) as u32,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };
    let head = size_of::<BITMAPINFOHEADER>();
    let mem = GlobalAlloc(GMEM_MOVEABLE, head + bgra.len());
    if mem.is_null() {
        return false;
    }
    let dst = GlobalLock(mem) as *mut u8;
    if dst.is_null() {
        GlobalFree(mem);
        return false;
    }
    copy_nonoverlapping(&header as *const BITMAPINFOHEADER as *const u8, dst, head);
    let row = w as usize * 4;
    for y in 0..h as usize {
        let from = &bgra[(h as usize - 1 - y) * row..(h as usize - y) * row];
        let to = std::slice::from_raw_parts_mut(dst.add(head + y * row), row);
        for (t, f) in to.chunks_exact_mut(4).zip(from.chunks_exact(4)) {
            t.copy_from_slice(&[f[0], f[1], f[2], 255]);
        }
    }
    GlobalUnlock(mem);
    if OpenClipboard(hwnd) == 0 {
        GlobalFree(mem);
        return false;
    }
    EmptyClipboard();
    let ok = !SetClipboardData(8 /* CF_DIB */, mem).is_null();
    if !ok {
        GlobalFree(mem);
    }
    CloseClipboard();
    ok
}

/// Puts text on the clipboard.
pub unsafe fn copy_text(hwnd: HWND, text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    if OpenClipboard(hwnd) == 0 {
        return false;
    }
    EmptyClipboard();
    let mem = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
    let mut ok = false;
    if !mem.is_null() {
        let dst = GlobalLock(mem) as *mut u16;
        if !dst.is_null() {
            copy_nonoverlapping(units.as_ptr(), dst, units.len());
            GlobalUnlock(mem);
            ok = !SetClipboardData(13 /* CF_UNICODETEXT */, mem).is_null();
        }
        if !ok {
            GlobalFree(mem);
        }
    }
    CloseClipboard();
    ok
}
