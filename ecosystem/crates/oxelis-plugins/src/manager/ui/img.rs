//! Decoding of README pictures (PNG, JPEG, GIF...) with GDI+, which is part of Windows, so the manager
//! needs no image library. The pixels come back premultiplied, as tiny-skia wants them.

use std::ffi::c_void;
use tiny_skia::Pixmap;
use windows_sys::Win32::Graphics::GdiPlus::*;
use windows_sys::Win32::UI::Shell::SHCreateMemStream;

/// Larger pictures are refused (decoding them would need too much memory).
const MAX_SIDE: u32 = 6000;
/// Pictures wider than this are shrunk once, so that drawing them smaller later still looks smooth.
const KEEP_WIDTH: u32 = 1400;

pub fn decode(bytes: &[u8]) -> Option<Pixmap> {
    if bytes.is_empty() || bytes.len() > u32::MAX as usize {
        return None;
    }
    unsafe {
        let input = GdiplusStartupInput { GdiplusVersion: 1, DebugEventCallback: 0, SuppressBackgroundThread: 0, SuppressExternalCodecs: 0 };
        let mut token = 0usize;
        if GdiplusStartup(&mut token, &input, std::ptr::null_mut()) != 0 {
            return None;
        }
        let stream = SHCreateMemStream(bytes.as_ptr(), bytes.len() as u32);
        let out = if stream.is_null() { None } else { from_stream(stream) };
        if !stream.is_null() {
            // IUnknown::Release, slot 2 of the vtable (GDI+ held its own reference while the bitmap lived)
            let vt = *(stream as *const *const usize);
            let release: extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vt.add(2));
            release(stream as *mut c_void);
        }
        GdiplusShutdown(token);
        out
    }
}

unsafe fn from_stream(stream: *mut c_void) -> Option<Pixmap> {
    let mut bmp: *mut GpBitmap = std::ptr::null_mut();
    if GdipCreateBitmapFromStream(stream as _, &mut bmp) != 0 || bmp.is_null() {
        return None;
    }
    let (mut w, mut h) = (0u32, 0u32);
    GdipGetImageWidth(bmp as *mut GpImage, &mut w);
    GdipGetImageHeight(bmp as *mut GpImage, &mut h);
    let mut result = None;
    if w > 0 && h > 0 && w <= MAX_SIDE && h <= MAX_SIDE {
        let rect = Rect { X: 0, Y: 0, Width: w as i32, Height: h as i32 };
        let mut data: BitmapData = std::mem::zeroed();
        // 0x000E200B = PixelFormat32bppPARGB
        if GdipBitmapLockBits(bmp, &rect, ImageLockModeRead as u32, 0x000E_200B, &mut data) == 0 {
            let stride = data.Stride;
            if stride > 0 && !data.Scan0.is_null() {
                if let Some(mut pm) = Pixmap::new(w, h) {
                    let dst = pm.data_mut();
                    for y in 0..h as usize {
                        let row = std::slice::from_raw_parts((data.Scan0 as *const u8).add(y * stride as usize), w as usize * 4);
                        let out = &mut dst[y * w as usize * 4..(y + 1) * w as usize * 4];
                        for (s, d) in row.chunks_exact(4).zip(out.chunks_exact_mut(4)) {
                            d.copy_from_slice(&[s[2], s[1], s[0], s[3]]); // BGRA -> RGBA
                        }
                    }
                    result = Some(pm);
                }
            }
            GdipBitmapUnlockBits(bmp, &mut data);
        }
    }
    GdipDisposeImage(bmp as *mut GpImage);
    result.map(shrink)
}

/// Halves the picture (2x2 averages) until it is at most `KEEP_WIDTH` wide.
fn shrink(mut pm: Pixmap) -> Pixmap {
    while pm.width() > KEEP_WIDTH && pm.height() >= 2 {
        let (w, h) = (pm.width() as usize / 2, pm.height() as usize / 2);
        let Some(mut out) = Pixmap::new(w as u32, h as u32) else { return pm };
        let sw = pm.width() as usize;
        let (src, dst) = (pm.data(), out.data_mut());
        for y in 0..h {
            for x in 0..w {
                for c in 0..4 {
                    let at = |dx: usize, dy: usize| src[((y * 2 + dy) * sw + x * 2 + dx) * 4 + c] as u32;
                    dst[(y * w + x) * 4 + c] = ((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8;
                }
            }
        }
        pm = out;
    }
    pm
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_a_png_and_refuses_garbage() {
        const PNG: &[u8] = &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0xfc, 0xcf, 0xc0, 0x50, 0x0f, 0x00, 0x04, 0x85, 0x01, 0x80, 0x84, 0xa9, 0x8c, 0x21, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82];
        let pm = super::decode(PNG).expect("png");
        assert_eq!((pm.width(), pm.height()), (1, 1));
        assert!(super::decode(b"not a picture").is_none());
        assert!(super::decode(&[]).is_none());
    }
}
