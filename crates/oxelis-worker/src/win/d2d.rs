//! Direct2D and DirectWrite drawing on a GDI device context (spike): the same windows and paint
//! code, but text and shapes come out anti-aliased, sub-pixel positioned and DPI-correct. A
//! `DcTarget` is bound to the DC of a paint, draws, and ends; nothing stays resident between
//! paints except the two factories.

use windows::core::{w, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
};
use windows::Win32::Graphics::Direct2D::Common::D2D1_PIXEL_FORMAT;
use windows::Win32::Graphics::DirectWrite::{DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_MEASURING_MODE_NATURAL};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC;

pub struct Factories {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
}

impl Factories {
    pub fn new() -> Result<Factories> {
        // SAFETY: plain factory creation
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            Ok(Factories { d2d, dwrite })
        }
    }

    /// Draws one line of text into `rect` of the DC (an "is it alive" check of the whole path).
    pub fn text(&self, dc: HDC, rect: RECT, text: &str, rgb: u32) -> Result<()> {
        // SAFETY: the target is bound to a DC that is valid for this call, and ended before it returns
        unsafe {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 0.0,
                dpiY: 0.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let target: ID2D1DCRenderTarget = self.d2d.CreateDCRenderTarget(&props)?;
            target.BindDC(dc, &rect)?;
            let format = self.dwrite.CreateTextFormat(w!("Segoe UI Variable Text"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 15.0, w!("en-us"))?;
            let brush = target.CreateSolidColorBrush(&D2D1_COLOR_F { r: ((rgb >> 16) & 0xFF) as f32 / 255.0, g: ((rgb >> 8) & 0xFF) as f32 / 255.0, b: (rgb & 0xFF) as f32 / 255.0, a: 1.0 }, None)?;
            target.BeginDraw();
            let wide: Vec<u16> = text.encode_utf16().collect();
            target.DrawText(&wide, &format, &D2D_RECT_F { left: 0.0, top: 0.0, right: (rect.right - rect.left) as f32, bottom: (rect.bottom - rect.top) as f32 }, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
            target.EndDraw(None, None)
        }
    }
}
