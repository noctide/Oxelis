//! Text for annotations: GDI draws the glyphs (so every installed font and every language works),
//! white on black in a memory bitmap; the brightness becomes the coverage mask that the
//! annotation keeps. The annotation then draws without GDI, on screen and in the exported image.

use crate::raster::Mask;
use std::ptr::null_mut;
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, GetTextExtentPoint32W, GetTextMetricsW, SelectObject,
    SetBkMode, SetTextColor, TextOutW, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DEFAULT_CHARSET, DIB_RGB_COLORS,
    TEXTMETRICW, TRANSPARENT,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Where a caret goes after `text`: how far from the text's left edge the last line ends (the pen
/// position, trailing spaces included), the height of a line, and the number of lines.
pub fn caret_metrics(text: &str, px: i32) -> (i32, i32, usize) {
    let px = px.clamp(6, 400);
    let lines: Vec<&str> = if text.is_empty() { vec![""] } else { text.split('\n').collect() };
    // SAFETY: plain GDI on a private memory DC; every object created here is deleted before returning
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        let face: Vec<u16> = "Microsoft YaHei UI\0".encode_utf16().collect();
        let font = CreateFontW(-px, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, ANTIALIASED_QUALITY as u32, 0, face.as_ptr());
        let old_font = SelectObject(dc, font);
        let mut tm: TEXTMETRICW = std::mem::zeroed();
        GetTextMetricsW(dc, &mut tm);
        let line_h = tm.tmHeight.max(px);
        let last = wide(lines.last().copied().unwrap_or(""));
        let mut size = std::mem::zeroed();
        GetTextExtentPoint32W(dc, last.as_ptr(), last.len() as i32, &mut size);
        SelectObject(dc, old_font);
        DeleteObject(font);
        DeleteDC(dc);
        (size.cx, line_h, lines.len())
    }
}

/// Renders `text` (several lines allowed) `px` pixels high into a coverage mask, with a 2 px margin.
pub fn render(text: &str, px: i32, bold: bool) -> Mask {
    let px = px.clamp(6, 400);
    let lines: Vec<&str> = if text.is_empty() { vec![" "] } else { text.split('\n').collect() };
    // SAFETY: plain GDI on a private memory DC; every object created here is deleted before returning
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        let face: Vec<u16> = "Microsoft YaHei UI\0".encode_utf16().collect();
        let font = CreateFontW(-px, 0, 0, 0, if bold { 700 } else { 400 }, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, ANTIALIASED_QUALITY as u32, 0, face.as_ptr());
        let old_font = SelectObject(dc, font);
        let mut tm: TEXTMETRICW = std::mem::zeroed();
        GetTextMetricsW(dc, &mut tm);
        let line_h = tm.tmHeight.max(px);
        let mut width = 1;
        for l in &lines {
            let w = wide(l);
            let mut size = std::mem::zeroed();
            GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32, &mut size);
            width = width.max(size.cx);
        }
        let (w, h) = (width + 4, line_h * lines.len() as i32 + 4);
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut bits: *mut core::ffi::c_void = null_mut();
        let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let mask = if bmp.is_null() || bits.is_null() {
            Mask { w: 1, h: 1, cov: vec![0] }
        } else {
            let old_bmp = SelectObject(dc, bmp);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0x00FF_FFFF);
            for (i, l) in lines.iter().enumerate() {
                let t = wide(l);
                TextOutW(dc, 2, 2 + i as i32 * line_h, t.as_ptr(), t.len() as i32);
            }
            let pixels = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
            // grey text on black: any channel is the coverage
            let cov: Vec<u8> = pixels.chunks_exact(4).map(|p| p[1]).collect();
            SelectObject(dc, old_bmp);
            DeleteObject(bmp);
            Mask { w, h, cov }
        };
        SelectObject(dc, old_font);
        DeleteObject(font);
        DeleteDC(dc);
        mask
    }
}
