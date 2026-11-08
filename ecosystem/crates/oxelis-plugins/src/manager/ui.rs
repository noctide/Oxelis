//! The manager window, drawn like the core settings window: tiny-skia shapes, DirectWrite text, the
//! light or dark palette of the system. Immediate mode: every paint lays the screen out again and
//! records the clickable rectangles in `Canvas::hits`. Slow work (downloads) runs on a thread and
//! reports through `QUEUE` + a posted message; everything else stays on the UI thread.

use crate::net;
use oxelis_plugins::browse::{self, Format, Installed, Update};
use oxelis_plugins::catalog::{self, Entry, Tier};
use oxelis_plugins::manifest::Trust;
use oxelis_plugins::state::{Activation, State};
use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Mutex;
use oxelis_plugins::readme::{self, Block};
use tiny_skia::{BlendMode, Color, FillRule, FilterQuality, LineCap, Mask, Paint, PathBuilder, Pixmap, PixmapPaint, Rect as SRect, Stroke, Transform};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::DirectWrite::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, ShellExecuteW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

mod add;
mod img;
mod settings;

/// The detail tab of an installed plugin's settings (the others are 0 overview, 1 features, 2 about, 3 changes).

const CLASS: &str = "OxelisPluginManager";

/// Texts of the Add plugin dialog live here, not in the core catalogs (they only matter to this program).
fn own(key: &str) -> Option<String> {
    use std::sync::OnceLock;
    static CATS: OnceLock<(oxelis_i18n::Catalog, oxelis_i18n::Catalog)> = OnceLock::new();
    let (en, zh) = CATS.get_or_init(|| (oxelis_i18n::Catalog::parse(include_str!("../../locales/en.lang")), oxelis_i18n::Catalog::parse(include_str!("../../locales/zh-CN.lang"))));
    let cat = if oxelis_i18n::current().starts_with("zh") { zh } else { en };
    cat.get(key).or_else(|| en.get(key)).map(str::to_string)
}

fn tr(key: &str) -> String {
    own(key).unwrap_or_else(|| oxelis_i18n::t(key))
}

fn trf(key: &str, args: &[&dyn std::fmt::Display]) -> String {
    match own(key) {
        Some(t) => oxelis_i18n::fill(&t, args),
        None => oxelis_i18n::tf(key, args),
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

// ---------------------------------------------------------------- palette and text

#[derive(Clone, Copy)]
struct Pal {
    bg: Color,
    side: Color,
    card: Color,
    border: Color,
    text: Color,
    sec: Color,
    accent: Color,
    on_accent: Color,
    hover: Color,
    off: Color,
    warn: Color,
    sel: Color,
    soft: Color,
}

fn c(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgba8(r, g, b, 255)
}

fn palette(dark: bool) -> Pal {
    if dark {
        Pal { bg: c(0x20, 0x20, 0x20), side: c(0x1A, 0x1A, 0x1A), card: c(0x2B, 0x2B, 0x2B), border: c(0x3A, 0x3A, 0x3A), text: c(0xF5, 0xF5, 0xF5), sec: c(0xA6, 0xA6, 0xA6), accent: c(0x4C, 0xC2, 0xFF), on_accent: c(0, 0, 0), hover: c(0x33, 0x33, 0x33), off: c(0x8A, 0x8A, 0x8A), warn: c(0xFF, 0x99, 0xA4), sel: c(0x1F, 0x3A, 0x5F), soft: c(0x26, 0x26, 0x26) }
    } else {
        Pal { bg: c(0xF7, 0xF7, 0xF6), side: c(0xFF, 0xFF, 0xFF), card: c(0xFF, 0xFF, 0xFF), border: c(0xDC, 0xDC, 0xDC), text: c(0x1B, 0x1B, 0x1B), sec: c(0x66, 0x66, 0x66), accent: c(0x1F, 0x4E, 0x96), on_accent: c(0xFF, 0xFF, 0xFF), hover: c(0xEC, 0xEC, 0xEC), off: c(0x8A, 0x8A, 0x8A), warn: c(0xC4, 0x2B, 0x1C), sel: c(0xCF, 0xE3, 0xFA), soft: c(0xF3, 0xF3, 0xF2) }
    }
}

fn system_dark() -> bool {
    unsafe {
        let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let val = wide("AppsUseLightTheme");
        let mut data: u32 = 1;
        let mut len = 4u32;
        let r = RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), val.as_ptr(), RRF_RT_REG_DWORD, null_mut(), &mut data as *mut _ as *mut _, &mut len);
        r == 0 && data == 0
    }
}

/// Text through DirectWrite (same method as the core settings window): glyphs are placed one by one
/// and drawn by an `IDWriteBitmapRenderTarget` onto a copy of the pixmap, so the system fonts are
/// shared with every other process.
struct Fonts {
    faces: [IDWriteFontFace; 4],
    em: [f32; 4],
    params: IDWriteRenderingParams,
    interop: IDWriteGdiInterop,
    target: Option<(IDWriteBitmapRenderTarget, u32, u32)>,
    adv: HashMap<(u8, char), (u16, f32)>,
    queue: Vec<(String, f32, f32, f32, bool, Color)>,
}

impl Fonts {
    fn load() -> Fonts {
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("dwrite");
            let mut coll: Option<IDWriteFontCollection> = None;
            factory.GetSystemFontCollection(&mut coll, false).expect("fonts");
            let coll = coll.expect("collection");
            let face = |name: PCWSTR, w: DWRITE_FONT_WEIGHT| -> IDWriteFontFace {
                let (mut i, mut ok) = (0u32, BOOL(0));
                coll.FindFamilyName(name, &mut i, &mut ok).expect("find");
                let fam = coll.GetFontFamily(i).expect("family");
                fam.GetFirstMatchingFont(w, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL).expect("font").CreateFontFace().expect("face")
            };
            let faces = [face(w!("Segoe UI"), DWRITE_FONT_WEIGHT_REGULAR), face(w!("Segoe UI"), DWRITE_FONT_WEIGHT_SEMI_BOLD), face(w!("Microsoft YaHei UI"), DWRITE_FONT_WEIGHT_REGULAR), face(w!("Microsoft YaHei UI"), DWRITE_FONT_WEIGHT_BOLD)];
            let em = faces.clone().map(|f| {
                let mut m: DWRITE_FONT_METRICS = zeroed();
                f.GetMetrics(&mut m);
                m.designUnitsPerEm as f32
            });
            Fonts { faces, em, params: factory.CreateRenderingParams().expect("params"), interop: factory.GetGdiInterop().expect("interop"), target: None, adv: HashMap::new(), queue: vec![] }
        }
    }

    fn slot(ch: char, bold: bool) -> u8 {
        let wide = (ch as u32) > 0x2E7F || ch == '\u{201C}' || ch == '\u{201D}' || ch == '·' || ch == '…';
        (wide as u8) * 2 + bold as u8
    }

    /// (slot, glyph index, advance in design units) of one character.
    fn glyph(&mut self, ch: char, bold: bool) -> (u8, u16, f32) {
        let slot = Self::slot(ch, bold);
        if let Some(&(g, a)) = self.adv.get(&(slot, ch)) {
            return (slot, g, a);
        }
        let face = &self.faces[slot as usize];
        let (mut g, mut m) = (0u16, DWRITE_GLYPH_METRICS::default());
        unsafe {
            let cp = ch as u32;
            let _ = face.GetGlyphIndices(&cp, 1, &mut g);
            let _ = face.GetDesignGlyphMetrics(&g, 1, &mut m, false);
        }
        let a = m.advanceWidth as f32;
        self.adv.insert((slot, ch), (g, a));
        (slot, g, a)
    }

    fn width(&mut self, s: &str, px: f32, bold: bool) -> f32 {
        s.chars().map(|ch| { let (slot, _, a) = self.glyph(ch, bold); a * px / self.em[slot as usize] }).sum()
    }

    fn draw(&mut self, s: &str, x: f32, top: f32, px: f32, bold: bool, col: Color) {
        self.queue.push((s.to_string(), x, top, px, bold, col));
    }

    /// Draws all queued text: copy the pixmap into the render target, draw, copy back.
    fn flush(&mut self, pm: &mut Pixmap) {
        let (w, h) = (pm.width(), pm.height());
        if self.target.as_ref().map_or(true, |t| t.1 != w || t.2 != h) {
            self.target = unsafe { self.interop.CreateBitmapRenderTarget(None, w, h).ok().map(|t| (t, w, h)) };
        }
        let Some((rt, _, _)) = self.target.clone() else { return };
        let queue = std::mem::take(&mut self.queue);
        unsafe {
            let hdc = rt.GetMemoryDC();
            let bmp = GetCurrentObject(hdc.0 as _, OBJ_BITMAP as u32);
            let mut ds: DIBSECTION = zeroed();
            GetObjectW(bmp, size_of::<DIBSECTION>() as i32, &mut ds as *mut _ as *mut _);
            if ds.dsBm.bmBits.is_null() {
                return;
            }
            let bits = std::slice::from_raw_parts_mut(ds.dsBm.bmBits as *mut u8, (w * h * 4) as usize);
            let row = (w * 4) as usize;
            for y in 0..h as usize {
                for (db, sb) in bits[y * row..(y + 1) * row].chunks_exact_mut(4).zip(pm.data()[y * row..(y + 1) * row].chunks_exact(4)) {
                    db[0] = sb[2];
                    db[1] = sb[1];
                    db[2] = sb[0];
                    db[3] = 255;
                }
            }
            for (s, x, top, px, bold, col) in queue {
                let base = top + px * 1.02;
                let mut pen = x;
                let colorref = COLORREF((col.red() * 255.0) as u32 | (((col.green() * 255.0) as u32) << 8) | (((col.blue() * 255.0) as u32) << 16));
                for ch in s.chars() {
                    let (slot, g, a) = self.glyph(ch, bold);
                    let adv = a * px / self.em[slot as usize];
                    if g != 0 && ch != ' ' {
                        let run = DWRITE_GLYPH_RUN { fontFace: std::mem::ManuallyDrop::new(Some(self.faces[slot as usize].clone())), fontEmSize: px, glyphCount: 1, glyphIndices: &g, glyphAdvances: &adv, glyphOffsets: null(), isSideways: BOOL(0), bidiLevel: 0 };
                        let _ = rt.DrawGlyphRun(pen, base, DWRITE_MEASURING_MODE_NATURAL, &run, &self.params, colorref, None);
                        std::mem::ManuallyDrop::into_inner(run.fontFace);
                    }
                    pen += adv;
                }
            }
            let dst = pm.data_mut();
            for y in 0..h as usize {
                for (db, sb) in dst[y * row..(y + 1) * row].chunks_exact_mut(4).zip(bits[y * row..(y + 1) * row].chunks_exact(4)) {
                    db[0] = sb[2];
                    db[1] = sb[1];
                    db[2] = sb[0];
                    db[3] = 255;
                }
            }
        }
    }
}

fn rrect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, col: Color) {
    let mut pb = PathBuilder::new();
    let r = r.min(w / 2.0).min(h / 2.0);
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    if let Some(p) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(col);
        paint.anti_alias = true;
        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn flat(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, col: Color) {
    if let Some(r) = SRect::from_xywh(x, y, w, h) {
        let mut paint = Paint::default();
        paint.set_color(col);
        pm.fill_rect(r, &paint, Transform::identity(), None);
    }
}

// ---------------------------------------------------------------- canvas

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Tab(usize),
    Check,
    UpdateAll,
    Search,
    Sort,
    /// A row of the list (index into `entries` or `inst`).
    Row(usize),
    Install,
    DTab(usize),
    /// the button of a detail page that opens the plugin's own settings page, and the one that leaves it
    SettingsOpen,
    SettingsBack,
    Toggle(usize),
    Gear(usize),
    Trash(usize),
    Confirm(usize),
    UpdateRow(usize),
    Retry,
    GoBrowse,
    /// A link of the README (index into `App::links`).
    Link(usize),
    /// An installed plugin's row: open its detail page.
    InstOpen(usize),
    // the Settings tab
    SetToggle(usize),
    SetEdit(usize),
    SetDrop(usize),
    SetOpt(usize, usize),
    SetSlide(usize),
    SetBtn(usize),
    // the Add plugin dialog
    AddOpen,
    AddClose,
    AddField,
    AddHelp,
    AddReg,
    RegOfficial,
    RegCustom,
    RegField,
    RegUse,
    AddGo,
    AddBack,
    AddForce,
    Modal,
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Plain,
    Primary,
    Danger,
}

/// Everything needed to draw one frame. Coordinates given to the methods are logical pixels; they
/// are multiplied by the DPI scale on the way to the pixmap.
/// One drawn line of text (device pixels), kept so that it can be selected and copied.
struct Run {
    x: f32,
    y: f32,
    w: f32,
    size: f32,
    bold: bool,
    text: String,
    vis: bool,
}

struct Canvas {
    runs: Vec<Run>,
    pm: Pixmap,
    fonts: Fonts,
    p: Pal,
    s: f32,
    hits: Vec<(f32, f32, f32, f32, Hit)>,
    hover: Option<Hit>,
    /// text lines that are not fully inside this band of device rows are not drawn (the text
    /// renderer cannot clip)
    clip: (f32, f32),
}

impl Canvas {
    fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, col: Color) {
        let s = self.s;
        rrect(&mut self.pm, x * s, y * s, w * s, h * s, r * s, col);
    }

    fn band(&mut self, x: f32, y: f32, w: f32, h: f32, col: Color) {
        let s = self.s;
        flat(&mut self.pm, x * s, y * s, w * s, h * s, col);
    }

    /// A rounded box with a 1 px border.
    fn boxed(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, fill: Color, border: Color) {
        self.fill(x, y, w, h, r, border);
        let t = 1.0 / self.s;
        self.fill(x + t, y + t, w - 2.0 * t, h - 2.0 * t, (r - t).max(0.0), fill);
    }

    fn text(&mut self, s: &str, x: f32, y: f32, size: f32, bold: bool, col: Color) {
        let sc = self.s;
        let top = y * sc;
        if s.is_empty() {
            return;
        }
        let vis = top >= self.clip.0 && top + size * sc * 1.45 <= self.clip.1;
        let w = self.fonts.width(s, size * sc, bold);
        self.runs.push(Run { x: x * sc, y: top, w, size: size * sc, bold, text: s.to_string(), vis });
        if !vis {
            return;
        }
        self.fonts.draw(s, x * sc, top, size * sc, bold, col);
    }

    fn tw(&mut self, s: &str, size: f32, bold: bool) -> f32 {
        self.fonts.width(s, size * self.s, bold) / self.s
    }

    /// `s` shortened with an ellipsis so that it is at most `maxw` wide.
    fn fit(&mut self, s: &str, size: f32, bold: bool, maxw: f32) -> String {
        if self.tw(s, size, bold) <= maxw {
            return s.to_string();
        }
        let mut out: String = s.to_string();
        while !out.is_empty() && self.tw(&format!("{out}…"), size, bold) > maxw {
            out.pop();
        }
        format!("{out}…")
    }

    /// `s` broken into lines of at most `maxw` (at spaces when there are any, else anywhere: CJK).
    fn wrap(&mut self, s: &str, size: f32, bold: bool, maxw: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for para in s.split('\n') {
            let mut line = String::new();
            for ch in para.chars() {
                line.push(ch);
                if self.tw(&line, size, bold) > maxw && line.chars().count() > 1 {
                    line.pop();
                    let cut = if ch.is_ascii_alphanumeric() { line.rfind(' ').map(|i| i + 1) } else { None };
                    match cut {
                        Some(i) if i > 0 => {
                            let rest = line.split_off(i);
                            lines.push(line.trim_end().to_string());
                            line = rest;
                        }
                        _ => {
                            lines.push(std::mem::take(&mut line));
                        }
                    }
                    line.push(ch);
                }
            }
            lines.push(line);
        }
        lines
    }

    /// Registers a clickable rectangle; true when the pointer is on it.
    fn hit(&mut self, x: f32, y: f32, w: f32, h: f32, hit: Hit) -> bool {
        let s = self.s;
        self.hits.push((x * s, y * s, w * s, h * s, hit));
        self.hover == Some(hit)
    }

    fn button(&mut self, x: f32, y: f32, w: f32, h: f32, label: &str, hit: Hit, look: Look, enabled: bool) {
        let hot = enabled && self.hit(x, y, w, h, hit);
        let p = self.p;
        let (bg, fg, border) = match (look, enabled) {
            (_, false) => (p.bg, p.off, p.border),
            (Look::Primary, _) => (if hot { mix(p.accent, p.text, 0.12) } else { p.accent }, p.on_accent, p.accent),
            (Look::Danger, _) => (if hot { mix(p.warn, p.text, 0.12) } else { p.warn }, p.on_accent, p.warn),
            (Look::Plain, _) => (if hot { p.hover } else { p.card }, p.text, p.border),
        };
        self.boxed(x, y, w, h, 6.0, bg, border);
        let lw = self.tw(label, 13.0, false);
        self.text(label, x + (w - lw) / 2.0, y + (h - 13.0 * 1.4) / 2.0, 13.0, false, fg);
    }

    fn chip(&mut self, x: f32, y: f32, label: &str, fg: Color, bg: Color) -> f32 {
        let w = self.tw(label, 11.0, false) + 16.0;
        let b = self.p.border;
        self.boxed(x, y, w, 22.0, 6.0, bg, b);
        self.text(label, x + 8.0, y + 3.0, 11.0, false, fg);
        w
    }

    fn switch(&mut self, x: f32, y: f32, on: bool, hit: Hit) {
        let hot = self.hit(x, y, 40.0, 22.0, hit);
        let p = self.p;
        let track = if on { p.accent } else if hot { mix(p.off, p.text, 0.15) } else { p.off };
        self.fill(x, y, 40.0, 22.0, 11.0, track);
        let kx = if on { x + 20.0 } else { x + 2.0 };
        self.fill(kx, y + 2.0, 18.0, 18.0, 9.0, if on { p.on_accent } else { p.card });
    }

    fn stroke(&mut self, path: Option<tiny_skia::Path>, width: f32, col: Color) {
        let Some(path) = path else { return };
        let mut paint = Paint::default();
        paint.set_color(col);
        paint.anti_alias = true;
        let st = Stroke { width: width * self.s, line_cap: LineCap::Round, ..Stroke::default() };
        self.pm.stroke_path(&path, &paint, &st, Transform::identity(), None);
    }

    /// Icon buttons live in a 32 px square around a 20 px drawing.
    fn icon_slot(&mut self, x: f32, y: f32, hit: Hit) -> bool {
        let hot = self.hit(x - 6.0, y - 6.0, 32.0, 32.0, hit);
        if hot {
            let h = self.p.hover;
            self.fill(x - 6.0, y - 6.0, 32.0, 32.0, 6.0, h);
        }
        hot
    }

    fn gear(&mut self, x: f32, y: f32, hit: Hit) {
        self.icon_slot(x, y, hit);
        let (s, col) = (self.s, self.p.sec);
        let (cx, cy) = ((x + 10.0) * s, (y + 10.0) * s);
        self.stroke(PathBuilder::from_circle(cx, cy, 5.2 * s), 1.6, col);
        let mut pb = PathBuilder::new();
        for k in 0..8 {
            let a = k as f32 * std::f32::consts::FRAC_PI_4;
            pb.move_to(cx + a.cos() * 6.8 * s, cy + a.sin() * 6.8 * s);
            pb.line_to(cx + a.cos() * 9.0 * s, cy + a.sin() * 9.0 * s);
        }
        self.stroke(pb.finish(), 2.0, col);
    }

    fn trash(&mut self, x: f32, y: f32, hit: Hit) {
        self.icon_slot(x, y, hit);
        let (s, col) = (self.s, self.p.sec);
        let mut pb = PathBuilder::new();
        pb.move_to((x + 3.0) * s, (y + 5.0) * s);
        pb.line_to((x + 17.0) * s, (y + 5.0) * s);
        pb.move_to((x + 8.0) * s, (y + 5.0) * s);
        pb.line_to((x + 8.0) * s, (y + 2.5) * s);
        pb.line_to((x + 12.0) * s, (y + 2.5) * s);
        pb.line_to((x + 12.0) * s, (y + 5.0) * s);
        pb.move_to((x + 5.0) * s, (y + 7.5) * s);
        pb.line_to((x + 6.0) * s, (y + 17.0) * s);
        pb.line_to((x + 14.0) * s, (y + 17.0) * s);
        pb.line_to((x + 15.0) * s, (y + 7.5) * s);
        self.stroke(pb.finish(), 1.5, col);
    }

    /// Underlined tabs; returns nothing, registers `mk(i)` for each.
    fn tabs(&mut self, x: f32, y: f32, labels: &[String], active: usize, size: f32, mk: fn(usize) -> Hit) {
        let mut x = x;
        for (i, l) in labels.iter().enumerate() {
            let w = self.tw(l, size, true);
            let hot = self.hit(x - 8.0, y, w + 16.0, size * 1.4 + 14.0, mk(i));
            let p = self.p;
            self.text(l, x, y + 4.0, size, i == active, if i == active { p.accent } else if hot { p.text } else { p.sec });
            if i == active {
                self.fill(x, y + size * 1.4 + 8.0, w, 2.5, 1.25, p.accent);
            }
            x += w + 28.0;
        }
    }

    fn scrollbar(&mut self, x: f32, y: f32, h: f32, scroll: f32, content: f32) {
        if content <= h {
            return;
        }
        let th = (h * h / content).max(24.0);
        let ty = y + (h - th) * (scroll / (content - h));
        let col = self.p.border;
        self.fill(x, ty, 4.0, th, 2.0, mix(col, self.p.sec, 0.5));
    }
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgba(a.red() + (b.red() - a.red()) * t, a.green() + (b.green() - a.green()) * t, a.blue() + (b.blue() - a.blue()) * t, 1.0).unwrap_or(a)
}

// ---------------------------------------------------------------- application state

/// Results of background work, picked up on the UI thread.
enum Msg {
    Index(Result<Vec<Entry>, String>),
    Installed { name: String, result: Result<String, String> },
    Fetched(Result<add::Pending, oxelis_plugins::source::Problem>),
    /// The README text of a plugin (None: there is none or it could not be fetched).
    Readme { id: String, text: Option<String> },
    /// A decoded README picture (None: it could not be fetched or decoded).
    Pic { url: String, pm: Option<Pixmap> },
    Done,
}

/// The README of one plugin, as the detail page keeps it.
enum Doc {
    Loading,
    Ready { base: String, blocks: Vec<Block>, auto: Vec<String> },
}

enum Pic {
    Loading,
    Ready(Pixmap),
    Failed,
}

static QUEUE: Mutex<Vec<Msg>> = Mutex::new(Vec::new());
static MAIN: AtomicIsize = AtomicIsize::new(0);
const WM_DONE: u32 = WM_APP + 1;

fn post(m: Msg) {
    if let Ok(mut q) = QUEUE.lock() {
        q.push(m);
    }
    unsafe { PostMessageW(MAIN.load(Ordering::SeqCst) as HWND, WM_DONE, 0, 0) };
}

struct App {
    root: PathBuf,
    cv: Option<Canvas>,
    dark: bool,
    tab: usize,
    query: String,
    focus: bool,
    high: u16,
    sort: usize,
    /// the entry shown on the right of the Browse tab
    sel: Option<String>,
    dtab: usize,
    /// scroll offset (logical px) of the list and of the detail pane
    scroll: [f32; 2],
    content: [f32; 2],
    entries: Vec<Entry>,
    index_error: Option<String>,
    updates: Vec<Update>,
    inst: Vec<Installed>,
    busy: bool,
    loaded: bool,
    /// the latest message (text, is an error)
    status: Option<(String, bool)>,
    /// the installed plugin whose removal waits for a second click
    confirm: Option<usize>,
    hover: Option<Hit>,
    mouse: (f32, f32),
    /// text selection: anchor and extent as (run index, character index)
    tsel: Option<((usize, usize), (usize, usize))>,
    dragging: bool,
    add: Option<add::Add>,
    cfg: oxelis_plugins::source::ManagerSettings,
    /// the catalog in use is the official, signed one
    verified: bool,
    /// installed plugin id -> where it came from (kind, value), for plugins not from the signed catalog
    origins: HashMap<String, (String, String)>,
    docs: HashMap<String, Doc>,
    pics: HashMap<String, Pic>,
    /// the links drawn on the detail page this frame
    links: Vec<String>,
    /// `--show <id>` asked for this plugin; kept until the lists have it
    want: Option<String>,
    form: Option<settings::Form>,
    /// the plugin whose settings page is open (it replaces the browse and installed pages)
    spage: Option<String>,
    /// a click waiting for the button to go up: if the pointer moves first it was a text selection
    press: Option<(Hit, f32, f32)>,
}

thread_local! { static APP: RefCell<Option<App>> = const { RefCell::new(None) }; }

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn ask(owner: HWND, title: &str, text: &str) -> bool {
    unsafe { MessageBoxW(owner, wide(text).as_ptr(), wide(title).as_ptr(), MB_YESNO | MB_ICONQUESTION) == IDYES }
}

fn kind_key(k: &str) -> &str {
    match k {
        "pages" | "settings" | "page" => "page",
        other => other,
    }
}

fn kind_label(k: &str) -> String {
    let key = format!("mgr.kind.{}", kind_key(k));
    let v = tr(&key);
    if v == key { k.to_string() } else { v }
}

fn kind_does(k: &str) -> String {
    let key = format!("mgr.kind.{}.d", kind_key(k));
    let v = tr(&key);
    if v == key { kind_label(k) } else { v }
}

/// What a plugin may do, as short labels: the permission tags of the detail pane.
fn permission_tags(net: &[String], clipboard: bool, ml: bool) -> Vec<String> {
    let mut tags: Vec<String> = net.iter().map(|h| trf("mgr.perm.net", &[h])).collect();
    if clipboard {
        tags.push(tr("mgr.perm.clipboard"));
    }
    if ml {
        tags.push(tr("mgr.perm.ml"));
    }
    if tags.is_empty() {
        tags.push(tr("mgr.perm.none"));
    }
    tags
}

const LIST_ROW: f32 = 88.0;
const HEADER: f32 = 56.0;
const TOOLBAR: f32 = 64.0;
const FOOTER: f32 = 32.0;

impl App {
    fn new(scale: f32, w: u32, h: u32) -> App {
        let p = palette(false);
        let root = oxelis_ipc::config::dir().join("plugins");
        let cfg = oxelis_plugins::source::ManagerSettings::load(&root);
        App {
            verified: !cfg.use_custom,
            cfg,
            add: None,
            origins: HashMap::new(),
            docs: HashMap::new(),
            pics: HashMap::new(),
            links: Vec::new(),
            want: None,
            form: None,
            spage: None,
            press: None,
            root,
            cv: Some(Canvas { runs: vec![], pm: Pixmap::new(w.max(1), h.max(1)).unwrap(), fonts: Fonts::load(), p, s: scale, hits: vec![], hover: None, clip: (0.0, h as f32) }),
            dark: system_dark(),
            tab: 0,
            query: String::new(),
            focus: false,
            high: 0,
            sort: 0,
            sel: None,
            dtab: 0,
            scroll: [0.0; 2],
            content: [0.0; 2],
            entries: Vec::new(),
            index_error: None,
            updates: Vec::new(),
            inst: Vec::new(),
            busy: false,
            loaded: false,
            status: None,
            confirm: None,
            hover: None,
            mouse: (0.0, 0.0),
            tsel: None,
            dragging: false,
        }
    }

    /// The selection in reading order.
    fn range(&self) -> Option<((usize, usize), (usize, usize))> {
        let (a, b) = self.tsel?;
        if a == b { None } else if a < b { Some((a, b)) } else { Some((b, a)) }
    }

    /// The run and character under a device-pixel point (the nearest line when between lines).
    fn pos_at(&mut self, x: f32, y: f32) -> Option<(usize, usize)> {
        let cv = self.cv.as_mut()?;
        let mut best: Option<(usize, f32)> = None;
        for (i, r) in cv.runs.iter().enumerate() {
            if !r.vis {
                continue;
            }
            let mid = r.y + r.size * 0.7;
            let mut d = (y - mid).abs();
            if y >= r.y && y <= r.y + r.size * 1.4 {
                d = 0.0;
            }
            // on one line prefer the run whose horizontal span is closest
            let dx = if x < r.x { r.x - x } else if x > r.x + r.w { x - r.x - r.w } else { 0.0 };
            let d = d * 1000.0 + dx;
            if best.map_or(true, |(_, bd)| d < bd) {
                best = Some((i, d));
            }
        }
        let (i, _) = best?;
        let (text, size, bold, rx) = { let r = &cv.runs[i]; (r.text.clone(), r.size, r.bold, r.x) };
        let mut acc = 0.0;
        let mut n = 0;
        for ch in text.chars() {
            let wd = cv.fonts.width(&ch.to_string(), size, bold);
            if rx + acc + wd / 2.0 > x {
                break;
            }
            acc += wd;
            n += 1;
        }
        Some((i, n))
    }

    fn joined<'a>(runs: impl Iterator<Item = (&'a Run, usize, usize)>) -> String {
        let mut out = String::new();
        let mut last: Option<&Run> = None;
        for (r, c0, c1) in runs {
            let piece: String = r.text.chars().skip(c0).take(c1.saturating_sub(c0)).collect();
            if let Some(l) = last {
                out.push_str(if r.y - l.y > l.size * 0.6 { "\r\n" } else { "  " });
            }
            out.push_str(&piece);
            last = Some(r);
        }
        out
    }

    fn selected_text(&self) -> String {
        let (Some((a, b)), Some(cv)) = (self.range(), self.cv.as_ref()) else { return String::new() };
        Self::joined((a.0..=b.0).filter_map(|i| cv.runs.get(i).filter(|r| r.vis).map(|r| (r, if i == a.0 { a.1 } else { 0 }, if i == b.0 { b.1 } else { usize::MAX }))))
    }

    fn all_text(&self) -> String {
        let Some(cv) = self.cv.as_ref() else { return String::new() };
        Self::joined(cv.runs.iter().map(|r| (r, 0, usize::MAX)))
    }

    /// Ctrl+C: the selection, else (search box focused) its text, else everything on the page.
    fn copy(&mut self, hwnd: HWND, all: bool) {
        let text = if !all && self.range().is_some() {
            self.selected_text()
        } else if let (false, Some(t)) = (all, self.add_field()) {
            t
        } else if let (false, Some(t)) = (all, self.form_text()) {
            t
        } else if !all && self.focus && !self.query.is_empty() {
            self.query.clone()
        } else {
            self.all_text()
        };
        if text.is_empty() {
            return;
        }
        if set_clipboard(hwnd, &text) {
            self.say(tr("mgr.status.copied"), false);
        }
    }

    fn say(&mut self, s: impl Into<String>, error: bool) {
        self.status = Some((s.into(), error));
    }

    fn browse_list(&self) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.entries.len()).filter(|&i| browse::matches(&self.entries[i], &self.query)).collect();
        let e = &self.entries;
        match self.sort {
            0 => v.sort_by_key(|&i| e[i].name.to_lowercase()),
            1 => v.sort_by_key(|&i| (e[i].tier != Tier::Official, e[i].name.to_lowercase())),
            _ => v.sort_by_key(|&i| e[i].size),
        }
        v
    }

    fn reload_installed(&mut self) {
        let root = self.root.clone();
        std::thread::spawn(move || browse::sync(&root));
        self.inst = browse::installed(&self.root);
        let have: Vec<(String, String)> = self.inst.iter().filter(|i| i.manifest.is_ok()).map(|i| (i.id.clone(), i.version.clone())).collect();
        self.updates = if self.verified { browse::updates(&have, &self.entries) } else { Vec::new() };
        self.origins = self.inst.iter().filter_map(|i| oxelis_plugins::source::read_origin(&i.dir).map(|o| (i.id.clone(), o))).collect();
    }

    fn installed_of(&self, id: &str) -> Option<&Installed> {
        self.inst.iter().find(|x| x.id == id)
    }

    // ------------------------------------------------------------ drawing

    fn render(&mut self) {
        let mut cv = self.cv.take().expect("canvas");
        cv.p = palette(self.dark);
        cv.hits.clear();
        cv.runs.clear();
        cv.hover = self.hover;
        if self.spage.as_deref().is_some_and(|id| !self.has_settings(id)) {
            self.spage = None;
        }
        let s = cv.s;
        let (w, h) = (cv.pm.width() as f32 / s, cv.pm.height() as f32 / s);
        cv.clip = (0.0, h * s);
        let bg = cv.p.bg;
        cv.pm.fill(bg);
        let (top, bot) = (HEADER, h - FOOTER);
        if self.spage.is_some() {
            self.draw_settings_page(&mut cv, w, top, bot);
        } else if self.tab == 0 {
            self.draw_browse(&mut cv, w, top, bot);
        } else {
            self.draw_installed(&mut cv, w, top, bot);
        }
        cv.clip = (0.0, h * s);
        self.draw_header(&mut cv, w);
        self.draw_footer(&mut cv, w, bot);
        if self.add.is_some() {
            self.draw_add(&mut cv, w, h);
        }
        // reading order: line by line, left to right
        let modal = self.add.is_some();
        let split = if self.tab == 0 && self.spage.is_none() { (w * 0.38).clamp(300.0, 400.0) * s } else { f32::MAX };
        let (head, foot) = (HEADER * s, (h - FOOTER) * s);
        let key = |r: &Run| (if modal { 1 } else if r.y < head { 0 } else if r.y >= foot { 3 } else if r.x > split { 2 } else { 1 }, (r.y / (10.0 * s)).floor(), r.x);
        cv.runs.sort_by(|a, b| key(a).partial_cmp(&key(b)).unwrap_or(std::cmp::Ordering::Equal));
        if let Some((a, b)) = self.range() {
            let col = Color::from_rgba(cv.p.accent.red(), cv.p.accent.green(), cv.p.accent.blue(), 0.35).unwrap_or(cv.p.accent);
            for i in a.0..=b.0.min(cv.runs.len().saturating_sub(1)) {
                let Some(r) = cv.runs.get(i) else { break };
                if !r.vis {
                    continue;
                }
                let (c0, c1) = (if i == a.0 { a.1 } else { 0 }, if i == b.0 { b.1 } else { usize::MAX });
                let (text, size, bold, x, y) = (r.text.clone(), r.size, r.bold, r.x, r.y);
                let n = text.chars().count();
                let (c0, c1) = (c0.min(n), c1.min(n));
                if c1 <= c0 {
                    continue;
                }
                let pre: String = text.chars().take(c0).collect();
                let mid: String = text.chars().skip(c0).take(c1 - c0).collect();
                let x0 = x + cv.fonts.width(&pre, size, bold);
                let wd = cv.fonts.width(&mid, size, bold);
                flat(&mut cv.pm, x0, y, wd, size * 1.4, col);
            }
        }
        self.cv = Some(cv);
    }

    fn draw_header(&mut self, cv: &mut Canvas, w: f32) {
        let p = cv.p;
        cv.band(0.0, 0.0, w, HEADER, p.bg);
        cv.band(0.0, HEADER - 1.0, w, 1.0, p.border);
        let labels = [tr("mgr.tab.browse"), tr("mgr.tab.installed")];
        cv.tabs(24.0, 12.0, &labels, self.tab, 15.0, Hit::Tab);
        // top right: check for updates, update all
        let n = self.updates.len();
        let all = if n > 0 { trf("mgr.updateall.n", &[&n]) } else { tr("mgr.updateall") };
        let (check, t_all) = (tr("mgr.check"), all);
        let (w_check, w_all) = (cv.tw(&check, 13.0, false) + 28.0, cv.tw(&t_all, 13.0, false) + 28.0);
        let x_all = w - 24.0 - w_all;
        let x_check = x_all - 10.0 - w_check;
        let add_l = tr("add.title");
        let w_add = cv.tw(&add_l, 13.0, false) + 28.0;
        cv.button(x_check - 10.0 - w_add, 13.0, w_add, 30.0, &add_l, Hit::AddOpen, Look::Primary, true);
        cv.button(x_all, 13.0, w_all, 30.0, &t_all, Hit::UpdateAll, if n > 0 { Look::Primary } else { Look::Plain }, n > 0 && !self.busy);
        cv.button(x_check, 13.0, w_check, 30.0, &check, Hit::Check, Look::Plain, !self.busy);
    }

    fn draw_footer(&mut self, cv: &mut Canvas, w: f32, y: f32) {
        let p = cv.p;
        cv.band(0.0, y, w, FOOTER, p.side);
        cv.band(0.0, y, w, 1.0, p.border);
        let notice = tr("mgr.notice");
        let nw = cv.tw(&notice, 12.0, false);
        let nx = (w - 24.0 - nw).max(w * 0.5);
        let notice = cv.fit(&notice, 12.0, false, w - 24.0 - nx);
        cv.text(&notice, nx, y + 8.0, 12.0, false, p.sec);
        let (msg, err) = match &self.status {
            Some((m, e)) => (m.clone(), *e),
            None if self.busy => (tr("mgr.status.checking"), false),
            None => (String::new(), false),
        };
        let msg = cv.fit(&msg, 12.0, false, (nx - 40.0).max(60.0));
        cv.text(&msg, 24.0, y + 8.0, 12.0, false, if err { p.warn } else { p.text });
    }

    /// The centre message of an empty or failed pane.
    fn draw_message(&self, cv: &mut Canvas, x: f32, w: f32, y: f32, title: &str, body: &str, button: Option<(&str, Hit)>) {
        let p = cv.p;
        let tw = cv.tw(title, 16.0, true);
        cv.text(title, x + (w - tw) / 2.0, y, 16.0, true, p.text);
        let mut yy = y + 32.0;
        for l in cv.wrap(body, 13.0, false, (w - 80.0).min(520.0)) {
            let lw = cv.tw(&l, 13.0, false);
            cv.text(&l, x + (w - lw) / 2.0, yy, 13.0, false, p.sec);
            yy += 20.0;
        }
        if let Some((label, hit)) = button {
            let bw = cv.tw(label, 13.0, false) + 40.0;
            cv.button(x + (w - bw) / 2.0, yy + 14.0, bw, 34.0, label, hit, Look::Primary, !self.busy);
        }
    }

    fn draw_browse(&mut self, cv: &mut Canvas, w: f32, top: f32, bot: f32) {
        let p = cv.p;
        let s = cv.s;
        if self.entries.is_empty() {
            let y = top + (bot - top) / 2.0 - 70.0;
            match (&self.index_error, self.loaded) {
                (Some(e), _) => {
                    let e = e.clone();
                    self.draw_message(cv, 0.0, w, y, &tr("mgr.err.title"), &e, Some((&tr("mgr.retry"), Hit::Retry)));
                }
                (None, false) => self.draw_message(cv, 0.0, w, y, &tr("mgr.loading"), "", None),
                _ => self.draw_message(cv, 0.0, w, y, &tr("mgr.empty.browse"), "", Some((&tr("mgr.retry"), Hit::Retry))),
            }
            return;
        }
        let lw = (w * 0.38).clamp(300.0, 400.0);
        cv.band(0.0, top, w, bot - top, p.side);
        cv.band(lw, top + TOOLBAR, 1.0, bot - top - TOOLBAR, p.border);
        // list
        let shown = self.browse_list();
        // an installed plugin the catalog does not list (opened by `--show`) stays selected
        let local = self.sel.as_deref().is_some_and(|id| !self.entries.iter().any(|e| e.id == id) && self.installed_of(id).is_some());
        if !local && !shown.iter().any(|&i| Some(&self.entries[i].id) == self.sel.as_ref()) {
            self.sel = shown.first().map(|&i| self.entries[i].id.clone());
            self.dtab = self.sel.as_deref().map_or(0, |id| self.default_dtab(id));
            self.scroll[1] = 0.0;
        }
        let y0 = top + TOOLBAR;
        let view = bot - y0;
        self.content[0] = shown.len() as f32 * LIST_ROW;
        self.scroll[0] = self.scroll[0].clamp(0.0, (self.content[0] - view).max(0.0));
        cv.clip = (y0 * s, bot * s);
        if shown.is_empty() {
            let m = tr("mgr.empty.browse");
            cv.text(&m, 24.0, y0 + 16.0, 13.0, false, p.sec);
        }
        for (n, &i) in shown.iter().enumerate() {
            let y = y0 + n as f32 * LIST_ROW - self.scroll[0];
            if y + LIST_ROW < y0 || y > bot {
                continue;
            }
            self.draw_entry_row(cv, i, 0.0, y, lw);
        }
        cv.scrollbar(lw - 6.0, y0, view, self.scroll[0], self.content[0]);
        cv.clip = (0.0, bot * s);
        // toolbar: search box, sort button, refresh icon
        cv.band(0.0, top, w, TOOLBAR, p.side);
        cv.band(0.0, top + TOOLBAR - 1.0, w, 1.0, p.border);
        let sort_label = [tr("mgr.sort.name"), tr("mgr.sort.official"), tr("mgr.sort.size")][self.sort].clone();
        let sw = cv.tw(&sort_label, 13.0, false) + 40.0;
        let bw = w - 24.0 - 44.0 - 12.0 - sw - 12.0 - 24.0;
        let ty = top + 14.0;
        let hot = cv.hit(24.0, ty, bw, 36.0, Hit::Search);
        cv.boxed(24.0, ty, bw, 36.0, 10.0, p.card, if self.focus { p.accent } else if hot { p.off } else { p.border });
        if self.query.is_empty() {
            let ph = tr("mgr.search");
            cv.text(&ph, 54.0, ty + 9.0, 14.0, false, p.off);
        } else {
            let q = cv.fit(&self.query, 14.0, false, bw - 40.0);
            cv.text(&q, 54.0, ty + 9.0, 14.0, false, p.text);
        }
        if self.focus {
            let cw = if self.query.is_empty() { 0.0 } else { let q = cv.fit(&self.query, 14.0, false, bw - 40.0); cv.tw(&q, 14.0, false) };
            cv.band(54.0 + cw + 1.0, ty + 9.0, 1.0, 18.0, p.text);
        }
        // magnifier
        let (sx, sy) = (31.0 * s, (ty + 18.0) * s);
        cv.stroke(PathBuilder::from_circle(sx + 4.0 * s, sy - 1.0 * s, 4.5 * s), 1.4, p.off);
        let mut pb = PathBuilder::new();
        pb.move_to(sx + 7.5 * s, sy + 2.5 * s);
        pb.line_to(sx + 11.0 * s, sy + 6.0 * s);
        cv.stroke(pb.finish(), 1.4, p.off);
        cv.button(24.0 + bw + 12.0, ty, sw, 36.0, &sort_label, Hit::Sort, Look::Plain, true);
        // refresh icon
        let rx = w - 24.0 - 44.0;
        let hot = cv.hit(rx, ty, 44.0, 36.0, Hit::Check);
        cv.boxed(rx, ty, 44.0, 36.0, 10.0, if hot { p.hover } else { p.card }, p.border);
        let (cx, cy) = ((rx + 22.0) * s, (ty + 18.0) * s);
        let mut pb = PathBuilder::new();
        let r = 6.0 * s;
        for k in 0..=14 {
            let a = (k as f32 * 22.0 + 30.0).to_radians();
            let (px, py) = (cx + r * a.cos(), cy + r * a.sin());
            if k == 0 { pb.move_to(px, py) } else { pb.line_to(px, py) }
        }
        cv.stroke(pb.finish(), 1.6, p.sec);
        let mut pb = PathBuilder::new();
        pb.move_to(cx + 6.5 * s, cy - 6.0 * s);
        pb.line_to(cx + 6.5 * s, cy - 1.0 * s);
        pb.line_to(cx + 1.5 * s, cy - 1.5 * s);
        cv.stroke(pb.finish(), 1.6, p.sec);
        // detail
        if let Some(e) = self.detail_entry() {
            self.draw_detail(cv, lw + 1.0, w, top + TOOLBAR, bot, e);
        }
    }

    fn draw_entry_row(&mut self, cv: &mut Canvas, i: usize, x: f32, y: f32, w: f32) {
        let p = cv.p;
        let e = self.entries[i].clone();
        let selected = self.sel.as_deref() == Some(e.id.as_str());
        let hot = cv.hit(x, y, w, LIST_ROW, Hit::Row(i));
        if selected {
            cv.band(x, y, w, LIST_ROW, p.sel);
        } else if hot {
            cv.band(x, y, w, LIST_ROW, p.hover);
        }
        cv.band(x, y + LIST_ROW - 1.0, w, 1.0, p.border);
        let inst = self.installed_of(&e.id).map(|x| x.version.clone());
        let badge = match &inst {
            Some(v) if catalog::is_newer(v, &e.version) => Some((tr("mgr.updatable"), p.accent)),
            Some(_) => Some((tr("mgr.installed"), p.sec)),
            None => None,
        };
        let mut name_w = w - 48.0;
        if let Some((label, col)) = badge {
            let bw = cv.tw(&label, 11.0, false) + 16.0;
            cv.chip(x + w - 16.0 - bw, y + 12.0, &label, col, p.card);
            name_w -= bw + 8.0;
        }
        let name = cv.fit(&e.name, 15.0, false, name_w);
        cv.text(&name, x + 24.0, y + 10.0, 15.0, false, p.text);
        let summary = cv.fit(e.description.lines().next().unwrap_or(""), 12.0, false, w - 48.0);
        cv.text(&summary, x + 24.0, y + 33.0, 12.0, false, p.sec);
        let mut cx = x + 24.0;
        for k in &e.kinds {
            let label = kind_label(k);
            let cw = cv.tw(&label, 11.0, false) + 16.0;
            if cx + cw > x + w - 16.0 {
                break;
            }
            cx += cv.chip(cx, y + 54.0, &label, p.sec, p.card) + 8.0;
        }
    }

    fn draw_detail(&mut self, cv: &mut Canvas, x0: f32, w: f32, top: f32, bot: f32, e: Entry) {
        let p = cv.p;
        let s = cv.s;
        self.links.clear();
        let dx = x0 + 28.0;
        let dw = w - dx - 28.0;
        let y = top + 24.0;
        // install button at the top right
        let inst = self.installed_of(&e.id).map(|x| (x.version.clone(), x.activation.clone()));
        let (label, look, on) = match &inst {
            _ if self.busy => (tr("mgr.installing"), Look::Plain, false),
            Some((v, _)) if catalog::is_newer(v, &e.version) => (trf("mgr.update.to", &[&e.version]), Look::Primary, true),
            Some(_) => (tr("mgr.installed"), Look::Plain, false),
            None => (tr("mgr.install"), Look::Primary, true),
        };
        let bw = (cv.tw(&label, 13.0, false) + 44.0).max(96.0);
        cv.button(dx + dw - bw, y, bw, 34.0, &label, Hit::Install, look, on);
        let mut right_w = bw + 16.0;
        if matches!(inst, Some((ref v, ref a)) if !catalog::is_newer(v, &e.version) && *a != Activation::Active) {
            let hint = tr("mgr.hint.installed");
            for (n, l) in hint.lines().enumerate() {
                let lw = cv.tw(l, 11.0, false);
                cv.text(l, dx + dw - lw, y + 42.0 + n as f32 * 16.0, 11.0, false, p.sec);
                right_w = right_w.max(lw + 16.0);
            }
        }
        let title = cv.fit(&e.name, 22.0, true, dw - right_w);
        cv.text(&title, dx, y - 2.0, 22.0, true, p.text);
        let author = if e.author.is_empty() { "—".to_string() } else { e.author.clone() };
        let meta = trf("mgr.meta", &[&author, &e.version, &browse::human_size(e.size)]);
        let meta = cv.fit(&meta, 12.0, false, dw - right_w);
        cv.text(&meta, dx, y + 34.0, 12.0, false, p.sec);
        let mut ty = y + 64.0;
        if !e.description.is_empty() {
            let first = e.description.lines().next().unwrap_or("");
            let d = cv.fit(first, 13.0, false, dw - right_w);
            cv.text(&d, dx, y + 56.0, 13.0, false, p.text);
            ty += 26.0;
        }
        // sub-tabs
        // actions for an installed plugin: switch on/off and remove
        if let Some(k) = self.inst.iter().position(|x| x.id == e.id).filter(|&k| self.inst[k].manifest.is_ok()) {
            let on = self.inst[k].activation == Activation::Active;
            let l1 = tr(if on { "detail.disable" } else { "detail.enable" });
            let b1 = (cv.tw(&l1, 13.0, false) + 36.0).max(88.0);
            cv.button(dx, ty, b1, 32.0, &l1, Hit::Toggle(k), if on { Look::Plain } else { Look::Primary }, true);
            let mut bx = dx + b1 + 10.0;
            if self.has_settings(&e.id) {
                let ls = tr("mgr.dtab.settings");
                let bs = (cv.tw(&ls, 13.0, false) + 36.0).max(88.0);
                cv.button(bx, ty, bs, 32.0, &ls, Hit::SettingsOpen, Look::Plain, true);
                bx += bs + 10.0;
            }
            let (l2, h2, look2) = if self.confirm == Some(k) { (tr("mgr.remove.confirm"), Hit::Confirm(k), Look::Danger) } else { (tr("detail.uninstall"), Hit::Trash(k), Look::Plain) };
            let b2 = (cv.tw(&l2, 13.0, false) + 36.0).max(88.0);
            cv.button(bx, ty, b2, 32.0, &l2, h2, look2, true);
            ty += 46.0;
        }
        let order = self.detail_tabs(&e.id);
        let active = order.iter().position(|&t| t == self.dtab).unwrap_or(0);
        let dtab = order[active];
        let labels: Vec<String> = order.iter().map(|&t| tr(["mgr.dtab.readme", "mgr.dtab.features", "mgr.dtab.about", "mgr.dtab.changes"][t])).collect();
        cv.tabs(dx, ty, &labels, active, 13.0, Hit::DTab);
        cv.band(x0, ty + 34.0, w - x0, 1.0, p.border);
        // scrolling content
        let cy0 = ty + 46.0;
        let view = bot - cy0;
        self.scroll[1] = self.scroll[1].clamp(0.0, (self.content[1] - view).max(0.0));
        cv.clip = (cy0 * s, bot * s);
        let start = cy0 - self.scroll[1];
        let mut yy = start;
        match dtab {
            0 => self.draw_readme(cv, &e, dx, dw, &mut yy),
            1 => {
                let has_btn = e.kinds.iter().any(|k| k == "buttons");
                let has_page = e.kinds.iter().any(|k| kind_key(k) == "page");
                if has_btn || has_page {
                    let gap = 16.0;
                    let n = has_btn as usize + has_page as usize;
                    let cw = (dw - gap * (n as f32 - 1.0)) / n as f32;
                    let mut cx = dx;
                    if has_btn {
                        cv.fill(cx, yy, cw, 96.0, 10.0, p.soft);
                        cv.text(&tr("mgr.pv.toolbar"), cx + 16.0, yy + 10.0, 12.0, false, p.sec);
                        cv.boxed(cx + 16.0, yy + 38.0, (cw - 32.0).min(260.0), 40.0, 10.0, p.card, p.border);
                        for k in 0..3 {
                            cv.boxed(cx + 28.0 + k as f32 * 28.0, yy + 50.0, 14.0, 14.0, 3.0, p.card, p.off);
                        }
                        let pw = cv.tw(&e.name, 12.0, true) + 28.0;
                        let px = cx + 28.0 + 3.0 * 28.0;
                        cv.fill(px, yy + 46.0, pw.min(cw - 32.0 - 84.0 - 12.0).max(40.0), 24.0, 6.0, p.accent);
                        let nm = cv.fit(&e.name, 12.0, true, pw.min(cw - 32.0 - 84.0 - 12.0).max(40.0) - 20.0);
                        cv.text(&nm, px + 10.0, yy + 50.0, 12.0, true, p.on_accent);
                        cx += cw + gap;
                    }
                    if has_page {
                        cv.fill(cx, yy, cw, 96.0, 10.0, p.soft);
                        let t = trf("mgr.pv.settings", &[&e.name]);
                        let t = cv.fit(&t, 12.0, false, cw - 32.0);
                        cv.text(&t, cx + 16.0, yy + 10.0, 12.0, false, p.sec);
                        cv.boxed(cx + 16.0, yy + 38.0, cw - 32.0, 40.0, 10.0, p.card, p.border);
                        cv.text(&tr("mgr.pv.option"), cx + 28.0, yy + 49.0, 12.0, false, p.text);
                        cv.fill(cx + cw - 16.0 - 12.0 - 40.0, yy + 47.0, 40.0, 22.0, 11.0, p.accent);
                        cv.fill(cx + cw - 16.0 - 12.0 - 20.0, yy + 49.0, 18.0, 18.0, 9.0, p.on_accent);
                    }
                    yy += 96.0 + 24.0;
                }
                let head = tr("mgr.does");
                cv.text(&head, dx, yy, 15.0, false, p.sec);
                yy += 36.0;
                let desc = e.description.lines().next().unwrap_or("").to_string();
                let nk = e.kinds.len();
                for (n, k) in e.kinds.iter().enumerate() {
                    cv.fill(dx, yy, 40.0, 40.0, 10.0, p.sel);
                    cv.fill(dx + 12.0, yy + 12.0, 16.0, 16.0, 4.0, p.accent);
                    let lines = cv.wrap(&kind_does(k), 15.0, false, dw - 60.0);
                    let mut ty = yy + 1.0;
                    for l in &lines {
                        cv.text(l, dx + 56.0, ty, 15.0, false, p.text);
                        ty += 22.0;
                    }
                    if n == 0 && !desc.is_empty() {
                        for l in cv.wrap(&desc, 12.0, false, dw - 60.0) {
                            cv.text(&l, dx + 56.0, ty + 2.0, 12.0, false, p.sec);
                            ty += 18.0;
                        }
                    }
                    yy = (ty + 12.0).max(yy + 52.0);
                    if n + 1 < nk {
                        cv.band(dx, yy - 6.0, dw, 1.0, p.border);
                        yy += 8.0;
                    }
                }
                if nk == 0 && !desc.is_empty() {
                    for l in cv.wrap(&e.description, 13.0, false, dw) {
                        cv.text(&l, dx, yy, 13.0, false, p.text);
                        yy += 21.0;
                    }
                }
                yy += 20.0;
                let head = tr("mgr.perms");
                cv.text(&head, dx, yy, 15.0, false, p.sec);
                yy += 34.0;
                let mut cx = dx;
                for t in permission_tags(&e.net, false, false) {
                    let tw = cv.tw(&t, 12.0, false) + 16.0;
                    if cx + tw > dx + dw {
                        cx = dx;
                        yy += 30.0;
                    }
                    cx += cv.chip(cx, yy, &t, p.sec, p.card) + 8.0;
                }
                yy += 40.0;
                if !e.credits.is_empty() {
                    let head = tr("mgr.credits");
                    cv.text(&head, dx, yy, 13.0, true, p.sec);
                    yy += 28.0;
                    for cr in &e.credits {
                        let line = format!("{}  —  {} · {}", cr.name, cr.by, cr.license);
                        for l in cv.wrap(&line, 12.0, false, dw) {
                            cv.text(&l, dx, yy, 12.0, false, p.text);
                            yy += 19.0;
                        }
                        yy += 4.0;
                    }
                }
            }
            2 => {
                for l in cv.wrap(&e.description, 13.0, false, dw) {
                    cv.text(&l, dx, yy, 13.0, false, p.text);
                    yy += 21.0;
                }
                yy += 14.0;
                let tier = match e.tier {
                    Tier::Official => tr("mgr.tier.official"),
                    Tier::Community => tr("mgr.tier.community"),
                };
                for (k, v) in [(tr("mgr.about.id"), e.id.clone()), (tr("mgr.about.tier"), tier)] {
                    cv.text(&k, dx, yy, 12.0, false, p.sec);
                    cv.text(&v, dx + 72.0, yy, 12.0, false, p.text);
                    yy += 22.0;
                }
            }
            _ => {
                let m = tr("mgr.changes.none");
                for l in cv.wrap(&m, 13.0, false, dw) {
                    cv.text(&l, dx, yy, 13.0, false, p.text);
                    yy += 21.0;
                }
                yy += 10.0;
                cv.text(&trf("mgr.changes.latest", &[&e.version]), dx, yy, 12.0, false, p.sec);
                yy += 20.0;
                if let Some((v, _)) = &inst {
                    cv.text(&trf("mgr.changes.have", &[v]), dx, yy, 12.0, false, p.sec);
                    yy += 20.0;
                }
            }
        }
        self.content[1] = yy - start + 20.0;
        cv.scrollbar(w - 8.0, cy0, view, self.scroll[1], self.content[1]);
        cv.clip = (0.0, bot * s);
    }

    /// The entry shown on the detail page: the catalog's, or one made from the manifest of an installed
    /// plugin the catalog does not list (offline, community, dev).
    fn detail_entry(&self) -> Option<Entry> {
        let id = self.sel.as_ref()?;
        if let Some(e) = self.entries.iter().find(|e| &e.id == id) {
            return Some(e.clone());
        }
        let x = self.installed_of(id)?;
        let m = x.manifest.as_ref().ok()?;
        Some(Entry {
            id: x.id.clone(),
            name: m.name.clone(),
            version: m.version.clone(),
            author: m.author.clone(),
            description: m.description.clone(),
            tier: if x.trust == Trust::Official { Tier::Official } else { Tier::Community },
            kinds: m.provides.clone(),
            net: m.permissions.net.clone(),
            credits: m.credits.clone(),
            url: String::new(),
            sha256: String::new(),
            size: 0,
        })
    }

    /// Opens the detail page of `id` if some list knows it. True when it did.
    fn show(&mut self, id: &str) -> bool {
        if self.entries.iter().any(|e| e.id == id) || self.installed_of(id).is_some() {
            self.tab = 0;
            self.sel = Some(id.to_string());
            self.dtab = self.default_dtab(id);
            self.scroll[1] = 0.0;
            self.spage = None;
            self.add = None;
            true
        } else {
            false
        }
    }

    /// A pending `--show` request, once the lists are there; `final_try` drops it when the id is unknown.
    fn settle_want(&mut self, final_try: bool) {
        if let Some(id) = self.want.clone() {
            // the core settings window asks for a plugin's settings; one without any gets its page of text
            let shown = self.show(&id);
            if shown && self.has_settings(&id) {
                self.open_page(&id);
            }
            if shown || final_try {
                self.want = None;
            }
        }
    }

    fn want_doc(&mut self, id: &str) {
        if self.docs.contains_key(id) {
            return;
        }
        let base = if self.verified { readme::plugin_base(catalog::INDEX_URL, id) } else { None };
        let Some(base) = base else {
            self.docs.insert(id.to_string(), Doc::Ready { base: String::new(), blocks: Vec::new(), auto: Vec::new() });
            return;
        };
        self.docs.insert(id.to_string(), Doc::Loading);
        let id = id.to_string();
        std::thread::spawn(move || {
            let lang = oxelis_i18n::current();
            let text = readme::readme_urls(&base, &lang).into_iter().find_map(|u| net::get(&u, readme::MAX_README).ok().and_then(|b| String::from_utf8(b).ok()));
            post(Msg::Readme { id, text });
        });
    }

    fn want_pic(&mut self, url: &str) {
        if self.pics.contains_key(url) {
            return;
        }
        self.pics.insert(url.to_string(), Pic::Loading);
        let url = url.to_string();
        std::thread::spawn(move || {
            let pm = net::get(&url, readme::MAX_IMAGE).ok().and_then(|b| img::decode(&b));
            post(Msg::Pic { url, pm });
        });
    }

    /// One README picture, scaled to the column (and at most 360 px high). Returns the height used,
    /// 0 when nothing is shown (an optional preview that is not there).
    fn draw_pic(&mut self, cv: &mut Canvas, url: &str, alt: &str, optional: bool, x: f32, y: f32, maxw: f32) -> f32 {
        let p = cv.p;
        let s = cv.s;
        if !url.starts_with("https://") {
            return 0.0;
        }
        self.want_pic(url);
        match self.pics.get(url) {
            Some(Pic::Ready(pm)) => {
                let (pw, ph) = (pm.width() as f32, pm.height() as f32);
                let k = (maxw * s / pw).min(360.0 * s / ph).min(s);
                let dh = ph * k / s;
                if y + dh >= cv.clip.0 / s && y <= cv.clip.1 / s {
                    if let Some(mut mask) = Mask::new(cv.pm.width(), cv.pm.height()) {
                        if let Some(r) = SRect::from_ltrb(0.0, cv.clip.0, cv.pm.width() as f32, cv.clip.1.max(cv.clip.0 + 1.0)) {
                            mask.fill_path(&PathBuilder::from_rect(r), FillRule::Winding, false, Transform::identity());
                            let paint = PixmapPaint { opacity: 1.0, blend_mode: BlendMode::SourceOver, quality: FilterQuality::Bilinear };
                            cv.pm.draw_pixmap(0, 0, pm.as_ref(), &paint, Transform::from_row(k, 0.0, 0.0, k, x * s, y * s), Some(&mask));
                        }
                    }
                }
                dh + 14.0
            }
            Some(Pic::Failed) if optional => 0.0,
            other => {
                let loading = matches!(other, Some(Pic::Loading));
                let label = if loading { tr("detail.img.loading") } else if alt.is_empty() { tr("detail.img.failed") } else { format!("{}: {alt}", tr("detail.img.failed")) };
                cv.fill(x, y, maxw, 56.0, 8.0, p.soft);
                let label = cv.fit(&label, 12.0, false, maxw - 24.0);
                cv.text(&label, x + 12.0, y + 19.0, 12.0, false, p.sec);
                70.0
            }
        }
    }

    fn draw_links(&mut self, cv: &mut Canvas, links: &[(String, String)], dx: f32, dw: f32, yy: &mut f32) {
        let p = cv.p;
        let mut cx = dx;
        let mut any = false;
        for (label, url) in links {
            if !readme::safe_link(url) {
                continue;
            }
            let label = cv.fit(label, 12.0, false, 280.0);
            let tw = cv.tw(&label, 12.0, false) + 16.0;
            if cx + tw > dx + dw {
                cx = dx;
                *yy += 30.0;
            }
            let n = self.links.len();
            self.links.push(url.clone());
            if cv.hit(cx, *yy, tw, 22.0, Hit::Link(n)) {
                cv.fill(cx, *yy, tw, 22.0, 11.0, p.hover);
            }
            cx += cv.chip(cx, *yy, &label, p.accent, p.card) + 8.0;
            any = true;
        }
        if any {
            *yy += 34.0;
        }
    }

    /// The README tab: the plugin's README rendered as text blocks and pictures. Without one (offline, or the
    /// plugin has none) the description from the catalog or the manifest is shown instead.
    fn draw_readme(&mut self, cv: &mut Canvas, e: &Entry, dx: f32, dw: f32, yy: &mut f32) {
        let p = cv.p;
        self.want_doc(&e.id);
        let (ready, base, blocks, auto) = match self.docs.get(&e.id) {
            Some(Doc::Ready { base, blocks, auto }) => (true, base.clone(), blocks.clone(), auto.clone()),
            _ => (false, String::new(), Vec::new(), Vec::new()),
        };
        if !ready {
            cv.text(&tr("detail.loading"), dx, *yy, 13.0, false, p.sec);
            *yy += 30.0;
        } else if blocks.is_empty() {
            for l in cv.wrap(&e.description, 14.0, false, dw) {
                cv.text(&l, dx, *yy, 14.0, false, p.text);
                *yy += 23.0;
            }
            *yy += 8.0;
            if !base.is_empty() {
                cv.text(&tr("detail.noreadme"), dx, *yy, 12.0, false, p.sec);
                *yy += 28.0;
            }
        }
        let mut shown = 0usize;
        for b in &blocks {
            match b {
                Block::Heading(l, t) => {
                    let size = match l {
                        1 => 21.0,
                        2 => 18.0,
                        _ => 15.0,
                    };
                    *yy += if *l <= 2 { 10.0 } else { 4.0 };
                    for line in cv.wrap(t, size, true, dw) {
                        cv.text(&line, dx, *yy, size, true, p.text);
                        *yy += size + 8.0;
                    }
                    *yy += 4.0;
                }
                Block::Para(t, links) => {
                    for line in cv.wrap(t, 13.0, false, dw) {
                        cv.text(&line, dx, *yy, 13.0, false, p.text);
                        *yy += 21.0;
                    }
                    *yy += 8.0;
                    self.draw_links(cv, links, dx, dw, yy);
                }
                Block::Item(l, t, links) => {
                    let ind = *l as f32 * 18.0;
                    cv.text("•", dx + ind + 2.0, *yy, 13.0, false, p.sec);
                    for line in cv.wrap(t, 13.0, false, dw - ind - 18.0) {
                        cv.text(&line, dx + ind + 18.0, *yy, 13.0, false, p.text);
                        *yy += 21.0;
                    }
                    *yy += 3.0;
                    self.draw_links(cv, links, dx + ind + 18.0, dw - ind - 18.0, yy);
                }
                Block::Quote(t, links) => {
                    let lines = cv.wrap(t, 13.0, false, dw - 16.0);
                    cv.fill(dx, *yy, 3.0, lines.len() as f32 * 21.0, 1.5, p.border);
                    for line in &lines {
                        cv.text(line, dx + 14.0, *yy, 13.0, false, p.sec);
                        *yy += 21.0;
                    }
                    *yy += 8.0;
                    self.draw_links(cv, links, dx + 14.0, dw - 14.0, yy);
                }
                Block::Code(t) => {
                    let mut lines = Vec::new();
                    for raw in t.lines().take(60) {
                        if raw.trim().is_empty() {
                            lines.push(String::new());
                        } else {
                            lines.extend(cv.wrap(&raw.replace('\t', "    "), 12.0, false, dw - 24.0));
                        }
                    }
                    let h = lines.len() as f32 * 18.0 + 20.0;
                    cv.fill(dx, *yy, dw, h, 8.0, p.soft);
                    for (n, line) in lines.iter().enumerate() {
                        if !line.is_empty() {
                            cv.text(line, dx + 12.0, *yy + 10.0 + n as f32 * 18.0, 12.0, false, p.text);
                        }
                    }
                    *yy += h + 12.0;
                }
                Block::Rule => {
                    cv.band(dx, *yy + 6.0, dw, 1.0, p.border);
                    *yy += 20.0;
                }
                Block::Image { alt, src } => {
                    shown += 1;
                    if shown > readme::MAX_IMAGES {
                        continue;
                    }
                    match readme::image_url(&base, src) {
                        Some(url) => *yy += self.draw_pic(cv, &url, alt, false, dx, *yy, dw),
                        None => {
                            cv.text(&tr("detail.img.failed"), dx, *yy, 12.0, false, p.sec);
                            *yy += 26.0;
                        }
                    }
                }
            }
        }
        // previews the README does not name: each is asked for only once the one before it has arrived
        for url in &auto {
            let h = self.draw_pic(cv, url, "", true, dx, *yy, dw);
            *yy += h;
            if !matches!(self.pics.get(url), Some(Pic::Ready(_))) {
                break;
            }
        }
    }

    fn draw_installed(&mut self, cv: &mut Canvas, w: f32, top: f32, bot: f32) {
        let p = cv.p;
        let s = cv.s;
        if self.inst.is_empty() {
            let y = top + (bot - top) / 2.0 - 60.0;
            self.draw_message(cv, 0.0, w, y, &tr("mgr.empty.installed"), "", Some((&tr("mgr.goto.browse"), Hit::GoBrowse)));
            return;
        }
        let (rh, gap) = (72.0, 8.0);
        let view = bot - top;
        self.content[0] = self.inst.len() as f32 * (rh + gap) + 24.0;
        self.scroll[0] = self.scroll[0].clamp(0.0, (self.content[0] - view).max(0.0));
        cv.clip = (top * s, bot * s);
        let (x, rw) = (24.0, w - 48.0);
        for i in 0..self.inst.len() {
            let y = top + 16.0 + i as f32 * (rh + gap) - self.scroll[0];
            if y + rh < top || y > bot {
                continue;
            }
            let it = self.inst[i].clone();
            cv.boxed(x, y, rw, rh, 8.0, p.card, p.border);
            if cv.hit(x, y, rw, rh, Hit::InstOpen(i)) {
                cv.boxed(x, y, rw, rh, 8.0, p.hover, p.border);
            }
            // controls from the right edge
            let mut edge = x + rw - 18.0;
            let ok = it.manifest.is_ok();
            if ok {
                let on = it.activation == Activation::Active;
                cv.switch(edge - 40.0, y + (rh - 22.0) / 2.0, on, Hit::Toggle(i));
                edge -= 40.0 + 18.0;
            }
            if self.confirm == Some(i) {
                let label = tr("mgr.remove.confirm");
                let bw = cv.tw(&label, 12.0, false) + 28.0;
                cv.button(edge - bw + 6.0, y + (rh - 30.0) / 2.0, bw, 30.0, &label, Hit::Confirm(i), Look::Danger, true);
                edge -= bw + 12.0;
            } else {
                cv.trash(edge - 20.0 + 6.0, y + (rh - 20.0) / 2.0, Hit::Trash(i));
                edge -= 20.0 + 14.0;
            }
            if matches!(&it.manifest, Ok(m) if !m.settings.is_empty()) {
                cv.gear(edge - 20.0 + 6.0, y + (rh - 20.0) / 2.0, Hit::Gear(i));
                edge -= 20.0 + 14.0;
            }
            let up = self.updates.iter().find(|u| u.id == it.id).cloned();
            if let Some(u) = up {
                let label = tr("mgr.updatable");
                let bw = cv.tw(&label, 12.0, false) + 24.0;
                let ux = edge - bw + 6.0;
                let hot = cv.hit(ux, y + (rh - 26.0) / 2.0, bw, 26.0, Hit::UpdateRow(i));
                cv.fill(ux, y + (rh - 26.0) / 2.0, bw, 26.0, 13.0, if hot { mix(p.accent, p.text, 0.12) } else { p.accent });
                cv.text(&label, ux + 12.0, y + (rh - 26.0) / 2.0 + 4.5, 12.0, false, p.on_accent);
                let _ = u;
                edge -= bw + 12.0;
            }
            // left: name, version, tags
            let left_w = edge - x - 18.0;
            let name = cv.fit(&it.name, 14.0, true, left_w * 0.7);
            cv.text(&name, x + 18.0, y + 12.0, 14.0, true, p.text);
            let name = name;
            if !it.version.is_empty() {
                let nw = cv.tw(&name, 14.0, true);
                cv.chip(x + 18.0 + nw + 10.0, y + 12.0, &it.version, p.sec, p.card);
            }
            match &it.manifest {
                Ok(m) => {
                    let mut cx = x + 18.0;
                    let tier = match it.trust {
                        Trust::Official => tr("mgr.tier.official"),
                        Trust::Community => tr("mgr.tier.community"),
                        Trust::Dev => tr("mgr.tier.dev"),
                    };
                    let mut tags = vec![(tier, p.accent)];
                    if let Some((k, v)) = self.origins.get(&it.id) {
                        tags.push((tr("tag.unverified"), p.warn));
                        let lab = add::origin_label(k, v);
                        tags.push((cv.fit(&lab, 11.0, false, 260.0), p.sec));
                    }
                    if it.activation == Activation::PermissionsChanged {
                        tags.push((tr("mgr.perm.again"), p.warn));
                    }
                    tags.extend(m.provides.iter().map(|k| (kind_label(k), p.sec)));
                    for (label, col) in tags {
                        let cw = cv.tw(&label, 11.0, false) + 16.0;
                        if cx + cw > x + 18.0 + left_w {
                            break;
                        }
                        cx += cv.chip(cx, y + 40.0, &label, col, p.hover) + 6.0;
                    }
                }
                Err(e) => {
                    let line = cv.fit(&format!("{} {e}", tr("mgr.broken")), 12.0, false, left_w);
                    cv.text(&line, x + 18.0, y + 40.0, 12.0, false, p.warn);
                }
            }
        }
        cv.scrollbar(w - 10.0, top, view, self.scroll[0], self.content[0]);
        cv.clip = (0.0, bot * s);
    }

    // ------------------------------------------------------------ actions

    fn click(&mut self, hwnd: HWND, hit: Hit) {
        if !matches!(hit, Hit::SetToggle(_) | Hit::SetEdit(_) | Hit::SetDrop(_) | Hit::SetOpt(..) | Hit::SetSlide(_) | Hit::SetBtn(_)) {
            self.form_blur(None);
        }
        self.focus = hit == Hit::Search;
        if !matches!(hit, Hit::Trash(_) | Hit::Confirm(_)) {
            self.confirm = None;
        }
        match hit {
            Hit::Tab(i) => {
                self.tab = i;
                self.spage = None;
                self.scroll = [0.0; 2];
            }
            Hit::GoBrowse => {
                self.tab = 0;
                self.scroll = [0.0; 2];
            }
            Hit::Check | Hit::Retry => self.fetch_index(),
            Hit::UpdateAll => {
                let list: Vec<Entry> = self.updates.iter().filter_map(|u| self.entries.iter().find(|e| e.id == u.id).cloned()).collect();
                self.install_many(list);
            }
            Hit::Search => {}
            Hit::Sort => {
                self.sort = (self.sort + 1) % 3;
                self.scroll[0] = 0.0;
            }
            Hit::Row(i) => {
                self.spage = None;
                self.sel = self.entries.get(i).map(|e| e.id.clone());
                self.dtab = self.sel.as_deref().map_or(0, |id| self.default_dtab(id));
                self.scroll[1] = 0.0;
            }
            Hit::DTab(i) => {
                if let Some(id) = self.sel.clone() {
                    self.dtab = self.detail_tabs(&id).get(i).copied().unwrap_or(0);
                }
                self.scroll[1] = 0.0;
            }
            Hit::Install => {
                let Some(e) = self.sel.as_ref().and_then(|id| self.entries.iter().find(|e| &e.id == id).cloned()) else { return };
                self.install_entry(hwnd, e);
            }
            Hit::AddOpen => self.add_open(""),
            Hit::AddClose | Hit::AddField | Hit::AddHelp | Hit::AddReg | Hit::RegOfficial | Hit::RegCustom | Hit::RegField | Hit::RegUse | Hit::AddGo | Hit::AddBack | Hit::AddForce => self.add_click(hwnd, hit),
            Hit::Modal => {
                if let Some(a) = self.add.as_mut() {
                    a.close_dropdown();
                }
            }
            Hit::UpdateRow(i) => {
                let entry = self.inst.get(i).and_then(|x| self.entries.iter().find(|e| e.id == x.id).cloned());
                if let Some(e) = entry {
                    self.install_entry(hwnd, e);
                }
            }
            Hit::InstOpen(i) => {
                if let Some(id) = self.inst.get(i).map(|x| x.id.clone()) {
                    self.show(&id);
                }
            }
            Hit::Link(n) => {
                if let Some(url) = self.links.get(n).filter(|u| readme::safe_link(u)).cloned() {
                    unsafe { ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(&url).as_ptr(), null(), null(), SW_SHOWNORMAL) };
                }
            }
            Hit::SetToggle(_) | Hit::SetEdit(_) | Hit::SetDrop(_) | Hit::SetOpt(..) | Hit::SetSlide(_) | Hit::SetBtn(_) => self.form_click(hit),
            Hit::Toggle(i) => self.toggle(hwnd, i),
            Hit::Gear(i) => {
                if let Some(id) = self.inst.get(i).map(|x| x.id.clone()) {
                    self.show(&id);
                    self.open_page(&id);
                }
            }
            Hit::SettingsOpen => {
                if let Some(id) = self.sel.clone() {
                    self.open_page(&id);
                }
            }
            Hit::SettingsBack => self.close_page(),
            Hit::Trash(i) => self.confirm = Some(i),
            Hit::Confirm(i) => {
                self.confirm = None;
                self.remove(i);
            }
        }
    }

    /// Install from the browsed catalog: the signed one directly (after the community question),
    /// a custom one through the unverified-source warning.
    fn install_entry(&mut self, hwnd: HWND, e: Entry) {
        if self.busy {
            return;
        }
        if !self.verified {
            self.add_entry(hwnd, &e);
            return;
        }
        if e.tier == Tier::Community && self.installed_of(&e.id).is_none() {
            let tags = permission_tags(&e.net, false, false).join(", ");
            if !ask(hwnd, &e.name, &trf("mgr.ask.community", &[&e.name, &e.author, &tags])) {
                return;
            }
        }
        self.install_many(vec![e]);
    }

    fn open_page(&mut self, id: &str) {
        if self.has_settings(id) {
            self.spage = Some(id.to_string());
            self.scroll[1] = 0.0;
        }
    }

    fn close_page(&mut self) {
        self.form_blur(None);
        self.spage = None;
        self.scroll[1] = 0.0;
    }

    #[allow(dead_code)]
    fn open_settings(&mut self) {
        let exe = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("oxelis-settings.exe"))).unwrap_or_default();
        match std::process::Command::new(&exe).spawn() {
            Ok(_) => self.say(tr("mgr.status.settings"), false),
            Err(e) => self.say(format!("{}: {e}", exe.display()), true),
        }
    }

    fn fetch_index(&mut self) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = Some((tr("mgr.status.checking"), false));
        self.verified = !self.cfg.use_custom;
        let custom = self.cfg.use_custom.then(|| self.cfg.registry.clone());
        std::thread::spawn(move || {
            let url = custom.as_deref().unwrap_or(catalog::INDEX_URL);
            let text = net::get(url, oxelis_plugins::source::MAX_INDEX).and_then(|b| String::from_utf8(b).map_err(|_| "the index is not text".to_string()));
            let r = text.and_then(|text| if custom.is_some() { catalog::parse_index_unsigned(&text) } else { catalog::parse_index(&text, catalog::MEADOW_KEY.trim()) });
            post(Msg::Index(r));
        });
    }

    /// Downloads, verifies and installs each entry in turn (new installs start switched off).
    fn install_many(&mut self, list: Vec<Entry>) {
        if self.busy || list.is_empty() {
            return;
        }
        self.busy = true;
        self.say(trf("mgr.status.downloading", &[&list[0].name]), false);
        let root = self.root.clone();
        std::thread::spawn(move || {
            for e in list {
                let result = (|| -> Result<String, String> {
                    if !catalog::allowed_url(&e.url) {
                        return Err("the download address is not allowed".into());
                    }
                    let bytes = net::get(&e.url, catalog::MAX_ARCHIVE)?;
                    catalog::verify_archive(&e, &bytes)?;
                    match browse::package_format(&bytes)? {
                        Format::Host => {
                            browse::install_host_plugin(&root, &e, &bytes)?;
                            Ok(tr("mgr.installed.ok"))
                        }
                        Format::Core => {
                            net::hand_to_core(&bytes, &e.id)?;
                            Ok(tr("mgr.installed.core"))
                        }
                    }
                })();
                post(Msg::Installed { name: e.name.clone(), result });
            }
            post(Msg::Done);
        });
    }

    fn toggle(&mut self, hwnd: HWND, i: usize) {
        let Some(x) = self.inst.get(i).cloned() else { return };
        let Ok(m) = &x.manifest else { return };
        let mut state = State::load(&self.root);
        let turning_off = x.activation == Activation::Active;
        let result = if turning_off {
            state.disable(m, x.trust);
            state.save(&self.root)
        } else {
            if x.trust != Trust::Official {
                let tags = permission_tags(&m.permissions.net, m.permissions.clipboard, m.permissions.ml).join(", ");
                if !ask(hwnd, &m.name, &trf("mgr.ask.enable", &[&m.name, &tags])) {
                    return;
                }
            }
            state.enable(m, x.trust);
            state.save(&self.root)
        };
        match result {
            Ok(()) => self.say(trf(if turning_off { "mgr.status.off" } else { "mgr.status.on" }, &[&m.name]), false),
            Err(e) => self.say(e, true),
        }
        self.reload_installed();
    }

    fn remove(&mut self, i: usize) {
        let Some(x) = self.inst.get(i).cloned() else { return };
        match browse::remove(&self.root, &x) {
            Ok(()) => self.say(trf("mgr.status.removed", &[&x.name]), false),
            Err(e) => self.say(e, true),
        }
        self.reload_installed();
    }

    fn handle(&mut self, m: Msg) {
        match m {
            Msg::Index(r) => {
                self.busy = false;
                self.loaded = true;
                match r {
                    Ok(entries) => {
                        self.entries = entries;
                        self.index_error = None;
                        self.reload_installed();
                        self.settle_want(true);
                        let n = self.updates.len();
                        let mut text = if n == 0 { format!("{}  ·  {}", trf("mgr.status.catalog", &[&self.entries.len()]), tr("mgr.status.uptodate")) } else { format!("{}  ·  {}", trf("mgr.status.catalog", &[&self.entries.len()]), trf("mgr.status.updates", &[&n])) };
                        if !self.verified {
                            text = format!("{text}  ·  {}", tr("add.reg.unverified"));
                        }
                        self.say(text, false);
                    }
                    Err(e) => {
                        self.say(trf("mgr.status.catalogerr", &[&e]), true);
                        self.index_error = Some(e);
                        self.settle_want(true);
                    }
                }
            }
            Msg::Readme { id, text } => {
                let base = readme::plugin_base(catalog::INDEX_URL, &id).unwrap_or_default();
                let blocks = text.map(|t| readme::parse(&t)).unwrap_or_default();
                let named = blocks.iter().any(|b| matches!(b, Block::Image { .. }));
                let auto = if named || base.is_empty() { Vec::new() } else { readme::preview_urls(&base) };
                self.docs.insert(id, Doc::Ready { base, blocks, auto });
            }
            Msg::Pic { url, pm } => {
                self.pics.insert(url, pm.map(Pic::Ready).unwrap_or(Pic::Failed));
            }
            Msg::Installed { name, result } => match result {
                Ok(s) => self.say(format!("{name}: {s}"), false),
                Err(e) => self.say(format!("{name}: {e}"), true),
            },
            Msg::Fetched(r) => self.add_fetched(r),
            Msg::Done => {
                self.busy = false;
                self.reload_installed();
            }
        }
    }

    fn type_char(&mut self, u: u32) {
        if self.add.is_none() && !self.form_focused() && (!self.focus || self.tab != 0) {
            return;
        }
        let ch = if (0xD800..0xDC00).contains(&u) {
            self.high = u as u16;
            return;
        } else if (0xDC00..0xE000).contains(&u) {
            char::decode_utf16([self.high, u as u16]).next().and_then(|r| r.ok())
        } else {
            char::from_u32(u)
        };
        if self.add.is_some() {
            if let Some(c) = ch {
                self.add_char(c);
            }
            return;
        }
        if self.form_focused() {
            if let Some(c) = ch {
                self.form_char(c);
            }
            return;
        }
        match ch {
            Some('\u{8}') => {
                self.query.pop();
            }
            Some('\r') | Some('\u{1b}') => self.focus = false,
            Some(c) if !c.is_control() => self.query.push(c),
            _ => return,
        }
        self.scroll[0] = 0.0;
    }
}

// ---------------------------------------------------------------- window

/// Hits that act when the button goes up, so that a drag that starts on them selects text instead.
fn on_release(h: Hit) -> bool {
    matches!(
        h,
        Hit::Tab(_) | Hit::Check | Hit::UpdateAll | Hit::Sort | Hit::Row(_) | Hit::Install | Hit::DTab(_) | Hit::SettingsOpen | Hit::SettingsBack | Hit::Toggle(_) | Hit::Gear(_) | Hit::Trash(_) | Hit::Confirm(_) | Hit::UpdateRow(_) | Hit::Retry | Hit::GoBrowse | Hit::Link(_) | Hit::InstOpen(_)
    )
}

fn over_text(app: &App, x: f32, y: f32) -> bool {
    app.cv.as_ref().is_some_and(|cv| cv.runs.iter().any(|r| r.vis && x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.size * 1.4))
}

fn hit_at(app: &App, x: f32, y: f32) -> Option<Hit> {
    app.cv.as_ref()?.hits.iter().rev().find(|(hx, hy, hw, hh, _)| x >= *hx && x < hx + hw && y >= *hy && y < hy + hh).map(|h| h.4)
}

unsafe fn redraw(hwnd: HWND) {
    InvalidateRect(hwnd, null(), 0);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            with_app(|app| {
                app.render();
                if let Some(cv) = app.cv.as_mut() {
                    cv.fonts.flush(&mut cv.pm);
                    present(&cv.pm, hdc);
                }
            });
            EndPaint(hwnd, &ps);
            0
        }
        WM_SIZE => {
            let (w, h) = ((lp & 0xFFFF) as u32, ((lp >> 16) & 0xFFFF) as u32);
            with_app(|app| {
                if let (Some(pm), Some(cv)) = (Pixmap::new(w, h), app.cv.as_mut()) {
                    cv.pm = pm;
                }
            });
            redraw(hwnd);
            0
        }
        WM_GETMINMAXINFO => {
            let mm = lp as *mut MINMAXINFO;
            let sc = GetDpiForWindow(hwnd).max(96) as i32;
            (*mm).ptMinTrackSize.x = 720 * sc / 96;
            (*mm).ptMinTrackSize.y = 460 * sc / 96;
            0
        }
        WM_MOUSEMOVE => {
            let (mx, my) = ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32);
            with_app(|app| {
                app.mouse = (mx, my);
                let hit = hit_at(app, mx, my);
                if hit != app.hover {
                    app.hover = hit;
                    redraw(hwnd);
                }
                if app.form_dragging() {
                    if (wp & 1) != 0 {
                        app.form_drag(mx);
                    }
                    redraw(hwnd);
                }
                if let Some((_, x0, y0)) = app.press {
                    if (wp & 1) != 0 && (mx - x0).abs() + (my - y0).abs() > 6.0 {
                        // moved with the button down: a text selection, not a click
                        app.press = None;
                    }
                }
                if app.dragging && app.press.is_none() && (wp & 1) != 0 {
                    if let (Some(p), Some((a, _))) = (app.pos_at(mx, my), app.tsel) {
                        app.tsel = Some((a, p));
                        redraw(hwnd);
                    }
                }
                SetCursor(LoadCursorW(null_mut(), match hit {
                    Some(Hit::Search | Hit::SetEdit(_)) => IDC_IBEAM,
                    Some(_) => IDC_HAND,
                    None if over_text(app, mx, my) => IDC_IBEAM,
                    None => IDC_ARROW,
                }));
            });
            0
        }
        WM_LBUTTONDOWN => {
            let (mx, my) = ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32);
            with_app(|app| {
                app.tsel = None;
                app.press = None;
                match hit_at(app, mx, my) {
                    Some(h) if on_release(h) => {
                        app.press = Some((h, mx, my));
                        if let Some(p) = app.pos_at(mx, my) {
                            app.tsel = Some((p, p));
                            app.dragging = true;
                        }
                        SetCapture(hwnd);
                    }
                    Some(h) => {
                        app.click(hwnd, h);
                        if matches!(h, Hit::SetSlide(_)) {
                            SetCapture(hwnd);
                        }
                    }
                    None => {
                        app.focus = false;
                        app.confirm = None;
                        app.form_blur(None);
                        if let Some(p) = app.pos_at(mx, my) {
                            app.tsel = Some((p, p));
                            app.dragging = true;
                            SetCapture(hwnd);
                        }
                    }
                }
                let hit = hit_at(app, mx, my);
                app.hover = hit;
            });
            redraw(hwnd);
            0
        }
        WM_LBUTTONUP => {
            let (mx, my) = ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32);
            with_app(|app| {
                app.dragging = false;
                if let Some((h, _, _)) = app.press.take() {
                    if hit_at(app, mx, my) == Some(h) {
                        app.tsel = None;
                        app.click(hwnd, h);
                        app.hover = hit_at(app, mx, my);
                    }
                }
                app.form_release();
            });
            ReleaseCapture();
            redraw(hwnd);
            0
        }
        WM_RBUTTONUP => {
            let (mx, my) = ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32);
            let has = with_app(|app| {
                if app.range().is_none() && over_text(app, mx, my) && !matches!(hit_at(app, mx, my), Some(Hit::Search | Hit::SetEdit(_) | Hit::SetSlide(_))) {
                    // right click on text with nothing selected: select that line
                    if let Some(p) = app.pos_at(mx, my) {
                        let n = app.cv.as_ref().map_or(0, |c| c.runs[p.0].text.chars().count());
                        app.tsel = Some(((p.0, 0), (p.0, n)));
                    }
                }
                app.range().is_some()
            })
            .unwrap_or(false);
            redraw(hwnd);
            let menu = CreatePopupMenu();
            AppendMenuW(menu, if has { MF_STRING } else { MF_STRING | MF_GRAYED }, 1, wide(&tr("mgr.copy")).as_ptr());
            AppendMenuW(menu, MF_STRING, 2, wide(&tr("mgr.copyall")).as_ptr());
            let mut pt = POINT { x: mx as i32, y: my as i32 };
            ClientToScreen(hwnd, &mut pt);
            let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null());
            DestroyMenu(menu);
            if cmd > 0 {
                with_app(|app| app.copy(hwnd, cmd == 2));
                redraw(hwnd);
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as f32 / 120.0;
            with_app(|app| {
                let sc = app.cv.as_ref().map_or(1.0, |c| c.s);
                let lw = ((app.cv.as_ref().map_or(0, |c| c.pm.width()) as f32 / sc) * 0.38).clamp(300.0, 400.0);
                let pane = if app.spage.is_some() || (app.tab == 0 && app.mouse.0 / sc > lw) { 1 } else { 0 };
                app.tsel = None;
                app.scroll[pane] = (app.scroll[pane] - delta * 64.0).max(0.0);
                // the next paint clamps to the content
            });
            redraw(hwnd);
            0
        }
        WM_CHAR => {
            with_app(|app| app.type_char(wp as u32));
            redraw(hwnd);
            0
        }
        WM_KEYDOWN => {
            if wp as u32 == 'C' as u32 && GetKeyState(VK_CONTROL as i32) < 0 {
                with_app(|app| app.copy(hwnd, false));
                redraw(hwnd);
                return 0;
            }
            if wp as u32 == 'A' as u32 && GetKeyState(VK_CONTROL as i32) < 0 {
                with_app(|app| {
                    if let Some(cv) = app.cv.as_ref() {
                        let n = cv.runs.len();
                        if n > 0 {
                            let last = cv.runs[n - 1].text.chars().count();
                            app.tsel = Some(((0, 0), (n - 1, last)));
                        }
                    }
                });
                redraw(hwnd);
                return 0;
            }
            if wp as u32 == 'V' as u32 && GetKeyState(VK_CONTROL as i32) < 0 {
                if let Some(t) = get_clipboard(hwnd) {
                    with_app(|app| if app.form_focused() { app.form_paste(&t) } else { app.add_paste(&t) });
                    redraw(hwnd);
                }
                return 0;
            }
            if wp as u32 == VK_ESCAPE as u32 {
                if with_app(|app| app.add_escape() || app.form_escape()).unwrap_or(false) {
                    redraw(hwnd);
                    return 0;
                }
                let used = with_app(|app| {
                    let page = app.spage.is_some();
                    if page {
                        app.close_page();
                    }
                    let used = page || app.focus || app.confirm.is_some();
                    app.focus = false;
                    app.confirm = None;
                    used
                })
                .unwrap_or(false);
                if !used {
                    DestroyWindow(hwnd);
                }
                redraw(hwnd);
                return 0;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_SETTINGCHANGE => {
            with_app(|app| app.dark = system_dark());
            redraw(hwnd);
            0
        }
        WM_DONE => {
            let msgs: Vec<Msg> = QUEUE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
            with_app(|app| {
                app.tsel = None;
                for m in msgs {
                    app.handle(m);
                }
            });
            redraw(hwnd);
            0
        }
        WM_COPYDATA => {
            // `oxelis-plugins --show <id>` from another process: jump to that plugin
            let cd = lp as *const COPYDATASTRUCT;
            if !cd.is_null() && (*cd).dwData == SHOW_TAG && (*cd).cbData > 0 && (*cd).cbData <= 128 {
                let bytes = std::slice::from_raw_parts((*cd).lpData as *const u8, (*cd).cbData as usize);
                let id = String::from_utf8_lossy(bytes).into_owned();
                with_app(|app| {
                    app.want = Some(id);
                    app.settle_want(!app.loaded || app.busy == false);
                });
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                SetForegroundWindow(hwnd);
                redraw(hwnd);
            }
            1
        }
        WM_DROPFILES => {
            let hdrop = wp as _;
            let mut buf = [0u16; 1024];
            let n = DragQueryFileW(hdrop, 0, buf.as_mut_ptr(), 1024) as usize;
            DragFinish(hdrop);
            let path = String::from_utf16_lossy(&buf[..n.min(1024)]);
            if n > 0 {
                with_app(|app| app.add_drop(&path));
                redraw(hwnd);
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_DESTROY => {
            with_app(|app| app.form_blur(None));
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn present(pm: &Pixmap, hdc: HDC) {
    let (w, h) = (pm.width() as i32, pm.height() as i32);
    let mut bgra = vec![0u8; pm.data().len()];
    for (d, s) in bgra.chunks_exact_mut(4).zip(pm.data().chunks_exact(4)) {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = 255;
    }
    unsafe {
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..zeroed() };
        SetDIBitsToDevice(hdc, 0, 0, w as u32, h as u32, 0, 0, 0, h as u32, bgra.as_ptr() as *const _, &bi, DIB_RGB_COLORS);
    }
}

fn get_clipboard(hwnd: HWND) -> Option<String> {
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return None;
        }
        let mut out = None;
        let h = GetClipboardData(13); // CF_UNICODETEXT
        if !h.is_null() {
            let p = GlobalLock(h as _) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while n < 4096 && *p.add(n) != 0 {
                    n += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                GlobalUnlock(h as _);
            }
        }
        CloseClipboard();
        out
    }
}

fn set_clipboard(hwnd: HWND, text: &str) -> bool {
    unsafe {
        let data: Vec<u16> = wide(text);
        let mem = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2);
        if mem.is_null() {
            return false;
        }
        let dst = GlobalLock(mem) as *mut u16;
        if dst.is_null() {
            GlobalFree(mem);
            return false;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
        GlobalUnlock(mem);
        if OpenClipboard(hwnd) == 0 {
            GlobalFree(mem);
            return false;
        }
        EmptyClipboard();
        let ok = !SetClipboardData(13, mem as _).is_null(); // CF_UNICODETEXT
        if !ok {
            GlobalFree(mem);
        }
        CloseClipboard();
        ok
    }
}

fn fail(text: &str) {
    unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide("Oxelis plugins").as_ptr(), MB_OK | MB_ICONERROR) };
}

/// Tag of the WM_COPYDATA message that carries a plugin id to a running manager.
const SHOW_TAG: usize = 0x4F58_5348;

/// `--show <id>`: bring a running manager to that plugin's page, or open one there.
pub fn show(id: &str) {
    unsafe {
        let existing = FindWindowW(wide(CLASS).as_ptr(), null());
        if !existing.is_null() && id.len() <= 128 {
            let cd = COPYDATASTRUCT { dwData: SHOW_TAG, cbData: id.len() as u32, lpData: id.as_ptr() as *mut _ };
            SendMessageW(existing, WM_COPYDATA, 0, &cd as *const _ as LPARAM);
            return;
        }
    }
    run_with(Some(id.to_string()));
}

pub fn run() {
    run_with(None);
}

fn run_with(want: Option<String>) {
    crate::secret::install();
    let saved = oxelis_ipc::config::get("language");
    oxelis_i18n::init(&saved.unwrap_or_else(oxelis_i18n::system_language));
    // a panic while starting (a missing font, say) is shown instead of the window silently vanishing
    if let Err(e) = std::panic::catch_unwind(move || run_window(want)) {
        let why = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
        fail(&format!("{}\n\n{why}", tr("mgr.title")));
    }
}

fn run_window(want: Option<String>) {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinst = GetModuleHandleW(null());
        let class = wide(CLASS);
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst, lpszClassName: class.as_ptr(), hIcon: LoadIconW(hinst, 1 as *const u16), hCursor: LoadCursorW(null_mut(), IDC_ARROW), ..zeroed() };
        RegisterClassW(&wc);
        let style = WS_OVERLAPPEDWINDOW;
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide(&tr("mgr.title")).as_ptr(), style, CW_USEDEFAULT, CW_USEDEFAULT, 980, 640, null_mut(), null_mut(), hinst, null());
        if hwnd.is_null() {
            fail("CreateWindow failed");
            return;
        }
        MAIN.store(hwnd as isize, Ordering::SeqCst);
        DragAcceptFiles(hwnd, 1);
        let dpi = GetDpiForWindow(hwnd).max(96);
        let scale = dpi as f32 / 96.0;
        let mut rc = RECT { left: 0, top: 0, right: (940.0 * scale) as i32, bottom: (600.0 * scale) as i32 };
        AdjustWindowRectExForDpi(&mut rc, style, 0, 0, dpi);
        SetWindowPos(hwnd, null_mut(), 0, 0, rc.right - rc.left, rc.bottom - rc.top, SWP_NOMOVE | SWP_NOZORDER);
        GetClientRect(hwnd, &mut rc);
        let mut app = App::new(scale, (rc.right - rc.left) as u32, (rc.bottom - rc.top) as u32);
        app.reload_installed();
        app.want = want;
        app.settle_want(false);
        app.fetch_index();
        APP.with(|a| *a.borrow_mut() = Some(app));
        ShowWindow(hwnd, SW_SHOW);
        let mut m: MSG = zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}
