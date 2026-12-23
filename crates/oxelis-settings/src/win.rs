use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use crate::acc;
use oxelis_ipc::config::DEFAULT_HOTKEY;
use oxelis_worker::capture::{self, Flag, Preferences};
mod capture_page;
use taffy::prelude::*;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Rect as SRect, Transform};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::DirectWrite::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

mod monitor;

const CLASS: &str = "OxelisSettingsWindow";
const GENERAL: usize = 0;
const MONITOR: usize = 1;
const ABOUT: usize = 2;
const PLUGINS: usize = 3;
const CAPTURE: usize = 4;
const BUILTINS: usize = 5;
const DAEMON_CLASS: &str = "OxelisDaemonWindow";
/// Same value as the daemon's `WM_RELOAD`: "read the settings file again".
const WM_RELOAD: u32 = WM_APP + 5;
/// Posted to an open window by `--install`: the extensions folder changed.
const WM_INSTALLED: u32 = WM_APP + 6;
/// The plugin manager of the ecosystem, looked up next to this program. The only things the two
/// programs agree on: this window starts it without arguments, and it hands a verified package
/// back with `Oxelis.exe --install <file>` (docs/design.md, "Extension manager").
const MANAGER_EXE: &str = "oxelis-plugins.exe";
const MANAGER_URL: &str = "https://github.com/noctide/Oxelis-meadow";
const TIMER_MONITOR: usize = 1;
const TIMER_CHECK: usize = 2;
/// `Win32::UI::Controls` owns this message; linking that feature just for the constant is not worth it.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// The name of an OCR language tag as its speakers write it.
fn ocr_name(tag: &str) -> String {
    match tag.split('-').next().unwrap_or("") {
        "en" => "English".into(),
        "zh" if tag.contains("Hant") => "繁體中文".into(),
        "zh" => "简体中文".into(),
        "ja" => "日本語".into(),
        "ko" => "한국어".into(),
        "fr" => "Français".into(),
        "de" => "Deutsch".into(),
        "es" => "Español".into(),
        "ru" => "Русский".into(),
        _ => tag.to_string(),
    }
}

/// The OCR languages installed in Windows, asked of the worker (it has the WinRT bindings).
fn installed_ocr() -> Vec<String> {
    let Ok(exe) = std::env::current_exe() else { return Vec::new() };
    let file = std::env::temp_dir().join(format!("oxelis-ocr-langs-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let ok = launch(&exe, &["--list-ocr".to_string(), file.to_string_lossy().into_owned()], &std::env::temp_dir(), Vec::new(), true) == Some(0);
    let text = if ok { std::fs::read_to_string(&file).unwrap_or_default() } else { String::new() };
    let _ = std::fs::remove_file(&file);
    text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).take(12).collect()
}
const LANGS: [&str; 3] = ["", "zh-CN", "en"];
const APPEARANCES: [&str; 3] = ["", "light", "dark"];
const COLLAPSED_NAV: f32 = 56.0;

fn tr(key: &str) -> String {
    oxelis_i18n::t(key)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Kind {
    Chart,
    CpuChart,
    RailToggle,
    MonitorFooter,
    Processes,
    /// Summary cards on the right of the resource page.
    Events,
    Usage,
    ProcessSummary,
    Nav(usize),
    /// Expand a collapsed navigation rail or collapse it to icons.
    NavToggle,
    Toggle,
    Seg(usize),
    /// Appearance choice: system, light or dark.
    Appearance(usize),
    CaptureF1,
    CaptureFlag(Flag),
    Guide(usize),
    Tool(&'static str),
    ResetToolbar,
    ResetTools,
    CaptureMouse(usize),
    /// An OCR language (index into `App::ocr_tags`).
    Ocr(usize),
    Card,
    /// `tone`: 0 normal, 1 secondary, 2 warning
    Text { size: f32, bold: bool, tone: u8 },
    Chip,
    Side,
    /// The master switch of extensions.
    ExtToggle,
    /// Extension manager: switch of an installed extension, its removal, the install button.
    MToggle(usize),
    MRemove(usize),
    MInstall,
    MBrowse,
    /// the page of a manager plugin (settings, description) in the manager, by index in `installed`
    MOpen(usize),
    /// tab of the extensions page: installed, community
    Tab(usize),
    PToggle(usize),
    PChoice(usize, usize),
    PButton(usize),
}

/// The resource sample or process row the pointer is over.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Detail {
    Chart(bool, usize),
    Row(usize),
}

/// Where a hover tip opens relative to its anchor.
#[derive(Clone, Copy, PartialEq)]
enum TipSide {
    Above,
    Right,
    Left,
}

/// Hover details in window coordinates, anchored at the data point or row.
struct Tip {
    anchor: (f32, f32),
    lines: Vec<String>,
    side: TipSide,
}

fn detail_at(details: &[(f32, f32, f32, f32, Detail)], (x, y): (f32, f32)) -> Option<Detail> {
    details.iter().find(|(dx, dy, dw, dh, _)| x >= *dx && x < dx + dw && y >= *dy && y < dy + dh).map(|d| d.4)
}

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
}

fn c(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgba8(r, g, b, 255)
}

fn tint(base: Color, ink: Color, amount: f32) -> Color {
    let mix = |a: f32, b: f32| a + (b - a) * amount;
    Color::from_rgba(mix(base.red(), ink.red()), mix(base.green(), ink.green()), mix(base.blue(), ink.blue()), 1.0).unwrap()
}

fn palette(dark: bool) -> Pal {
    if dark {
        Pal {
            bg: c(0, 0, 0), side: c(0, 0, 0), card: c(8, 8, 8), border: c(42, 44, 46),
            text: c(251, 247, 236), sec: c(171, 178, 186), accent: c(149, 179, 255), on_accent: c(9, 16, 36),
            hover: c(25, 28, 34), off: c(103, 112, 126), warn: c(255, 167, 133),
        }
    } else {
        Pal {
            bg: c(246, 248, 252), side: c(255, 255, 255), card: c(255, 255, 255), border: c(224, 229, 239),
            text: c(29, 39, 60), sec: c(91, 105, 130), accent: c(63, 88, 212), on_accent: c(255, 255, 255),
            hover: c(240, 243, 249), off: c(136, 149, 171), warn: c(184, 48, 49),
        }
    }
}

/// Text through DirectWrite: the system font collection is shared by all processes, so nothing of
/// the font is parsed or copied into this one. Glyphs are placed one by one (no shaping: enough for
/// Latin and CJK UI text) and drawn by an `IDWriteBitmapRenderTarget` onto a copy of the pixmap.
struct Fonts {
    faces: [IDWriteFontFace; 5],
    em: [f32; 5],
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
            let faces = [
                face(w!("Segoe UI"), DWRITE_FONT_WEIGHT_REGULAR),
                face(w!("Segoe UI"), DWRITE_FONT_WEIGHT_SEMI_BOLD),
                face(w!("Microsoft YaHei UI"), DWRITE_FONT_WEIGHT_REGULAR),
                face(w!("Microsoft YaHei UI"), DWRITE_FONT_WEIGHT_BOLD),
                face(w!("Segoe MDL2 Assets"), DWRITE_FONT_WEIGHT_REGULAR),
            ];
            let em = faces.clone().map(|f| {
                let mut m: DWRITE_FONT_METRICS = zeroed();
                f.GetMetrics(&mut m);
                m.designUnitsPerEm as f32
            });
            Fonts { faces, em, params: factory.CreateRenderingParams().expect("params"), interop: factory.GetGdiInterop().expect("interop"), target: None, adv: HashMap::new(), queue: vec![] }
        }
    }

    fn slot(ch: char, bold: bool) -> u8 {
        if ('\u{e700}'..='\u{f8ff}').contains(&ch) {
            return 4;
        }
        let wide = (ch as u32) > 0x2E7F || ch == '\u{201C}' || ch == '\u{201D}';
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

    fn fit(&mut self, text: &str, px: f32, bold: bool, width: f32) -> String {
        if self.width(text, px, bold) <= width {
            return text.to_owned();
        }
        let mut remaining = width - self.width("…", px, bold);
        if remaining < 0.0 {
            return String::new();
        }
        let mut out = String::new();
        for ch in text.chars() {
            let (slot, _, advance) = self.glyph(ch, bold);
            remaining -= advance * px / self.em[slot as usize];
            if remaining < 0.0 {
                break;
            }
            out.push(ch);
        }
        out.push('…');
        out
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
            // Our layout and font sizes already include the window DPI.
            let _ = rt.SetPixelsPerDip(1.0);
            let hdc = rt.GetMemoryDC();
            let bmp = GetCurrentObject(hdc.0 as _, OBJ_BITMAP as u32);
            let mut ds: DIBSECTION = zeroed();
            GetObjectW(bmp, size_of::<DIBSECTION>() as i32, &mut ds as *mut _ as *mut _);
            if ds.dsBm.bmBits.is_null() {
                return;
            }
            let bits = std::slice::from_raw_parts_mut(ds.dsBm.bmBits as *mut u8, (w * h * 4) as usize);
            let top_down = true; // the render target DIB is top-down although GetObject reports a positive height
            let row = (w * 4) as usize;
            for y in 0..h as usize {
                let d = if top_down { y } else { h as usize - 1 - y };
                for (db, sb) in bits[d * row..(d + 1) * row].chunks_exact_mut(4).zip(pm.data()[y * row..(y + 1) * row].chunks_exact(4)) {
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
                // one run per character keeps the font choice simple (Latin or CJK slot)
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
                let sidx = if top_down { y } else { h as usize - 1 - y };
                for (db, sb) in dst[y * row..(y + 1) * row].chunks_exact_mut(4).zip(bits[sidx * row..(sidx + 1) * row].chunks_exact(4)) {
                    db[0] = sb[2];
                    db[1] = sb[1];
                    db[2] = sb[0];
                    db[3] = 255;
                }
            }
        }
    }
}



struct App {
    monitor: monitor::Monitor,
    show_rail: bool,
    theme: crate::theme::Theme,
    pages: Vec<crate::pages::Page>,
    scale: f32,
    dark: bool,
    /// index into `APPEARANCES`
    appearance: usize,
    navigation_collapsed: bool,
    pm: Pixmap,
    bgra: Vec<u8>,
    fonts: Fonts,
    nav: usize,
    autostart: bool,
    prefs: Preferences,
    tool_drag: Option<capture_page::Drag>,
    capture_status: Option<(&'static str, bool)>,
    capture_f1: bool,
    capture_mouse: usize,
    active_triggers: Option<(bool, usize)>,
    extensions: bool,
    tab: usize,
    installed: Vec<crate::install::Entry>,
    /// the extension whose removal waits for a second click
    confirm: Option<usize>,
    ext_status: Option<(String, bool)>,
    /// index into `LANGS`
    lang: usize,
    /// the saved OCR language tag
    ocr: String,
    /// "auto", "profile", then the installed OCR languages
    ocr_tags: Vec<String>,
    /// the capture hotkey as shown: the one the daemon really registered, else the one asked for
    hotkey: String,
    recording: bool,
    status: Option<(String, bool)>,
    asked: Option<String>,
    acc: acc::Shared,
    hover: Option<Kind>,
    hits: Vec<(f32, f32, f32, f32, Kind)>,
    pointer: Option<(f32, f32)>,
    detail: Option<Detail>,
    details: Vec<(f32, f32, f32, f32, Detail)>,
    tip: Option<Tip>,
    mouse_tracked: bool,
    /// the page text as drawn, for selecting and copying
    texts: Vec<(f32, f32, f32, f32, String)>,
    /// the selected text; `all` when everything is
    sel: Option<String>,
    all: bool,
    scroll: f32,
    max_scroll: f32,
    scroll_nav: usize,
}

thread_local! { static APP: RefCell<Option<App>> = const { RefCell::new(None) }; }

/// Starts a plugin program without a window and without waiting; `env` is added to our environment.
/// (CreateProcess directly: `std::process` would add some 100 KB to this small program.)
/// Runs the plugin manager next to this program; with arguments it is waited for, without it opens its window.
fn manager_run(args: &[&str]) -> Option<u32> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let m = dir.join(MANAGER_EXE);
    if !m.is_file() {
        return None;
    }
    let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    launch(&m, &a, &dir, Vec::new(), !args.is_empty())
}

/// The manager's page of a plugin (not waited for).
fn manager_run_bg(id: &str) {
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf())) {
        let m = d.join(MANAGER_EXE);
        if m.is_file() {
            launch(&m, &["--show".to_string(), id.to_string()], &d, Vec::new(), false);
        }
    }
}

fn launch(command: &std::path::Path, args: &[String], dir: &std::path::Path, env: Vec<(String, String)>, wait: bool) -> Option<u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, CreateProcessW, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, STARTUPINFOW};
    let quote = |a: &str| format!("\"{}\"", a.replace('"', ""));
    let mut line = quote(&command.to_string_lossy());
    for a in args {
        line.push(' ');
        line.push_str(&quote(a));
    }
    let mut block: Vec<u16> = Vec::new();
    for (k, v) in std::env::vars_os().filter(|(k, _)| !env.iter().any(|(n, _)| k.to_string_lossy().eq_ignore_ascii_case(n)) && !k.to_string_lossy().eq_ignore_ascii_case("NoDefaultCurrentDirectoryInExePath")) {
        block.extend(k.encode_wide());
        block.push('=' as u16);
        block.extend(v.encode_wide());
        block.push(0);
    }
    for (k, v) in &env {
        block.extend(format!("{k}={v}").encode_utf16());
        block.push(0);
    }
    block.push(0);
    let dir: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let mut si: STARTUPINFOW = zeroed();
        si.cb = size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = zeroed();
        if CreateProcessW(null(), wide(&line).as_mut_ptr(), null(), null(), 0, CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT, block.as_ptr() as *const _, dir.as_ptr(), &si, &mut pi) == 0 {
            return None;
        }
        // the exit code, when asked to wait (at most a minute)
        let mut code = Some(0); // started; the exit code only exists when waiting
        if wait {
            code = None;
            let mut c = 0u32;
            if WaitForSingleObject(pi.hProcess, 60_000) == 0 && GetExitCodeProcess(pi.hProcess, &mut c) != 0 {
                code = Some(c);
            }
        }
        CloseHandle(pi.hProcess);
        CloseHandle(pi.hThread);
        code
    }
}

/// Unpacks an extension package (a zip) and puts it in the plugins folder, switched off.
fn install_file(file: &std::path::Path) -> Result<String, String> {
    let root = oxelis_ipc::config::dir().join("plugins");
    let tmp = root.join(format!(".install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let result = std::fs::create_dir_all(&tmp).map_err(|e| e.to_string()).and_then(|_| {
        // Windows' own tar unpacks zip files and refuses paths that climb out of the target
        let tar = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32").join("tar.exe");
        let args = ["-xf".to_string(), file.to_string_lossy().into_owned(), "-C".to_string(), tmp.to_string_lossy().into_owned()];
        match launch(&tar, &args, &root, Vec::new(), true) {
            Some(0) => crate::install::adopt(&tmp, &root, &file.file_stem().unwrap_or_default().to_string_lossy()),
            _ => Err(tr("set.ext.unpack")),
        }
    });
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

fn open_url(url: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    unsafe {
        ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(url).as_ptr(), null(), null(), SW_SHOWNORMAL);
    }
}

/// The file dialog of Windows, for an extension package.
fn pick_file(owner: HWND) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW};
    let filter: Vec<u16> = "*.oxplugin, *.zip\0*.oxplugin;*.zip\0\0".encode_utf16().collect();
    let mut buf = [0u16; 520];
    unsafe {
        let mut o: OPENFILENAMEW = zeroed();
        o.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        o.hwndOwner = owner;
        o.lpstrFilter = filter.as_ptr();
        o.lpstrFile = buf.as_mut_ptr();
        o.nMaxFile = buf.len() as u32;
        o.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
        if GetOpenFileNameW(&mut o) == 0 {
            return None;
        }
    }
    let n = buf.iter().position(|&c| c == 0)?;
    Some(std::ffi::OsString::from_wide(&buf[..n]).into())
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

fn hline(pm: &mut Pixmap, x: f32, y: f32, w: f32, t: f32, col: Color) {
    if let Some(r) = SRect::from_xywh(x, y, w, t) {
        let mut paint = Paint::default();
        paint.set_color(col);
        pm.fill_rect(r, &paint, Transform::identity(), None);
    }
}

/// Match the transparent capture mark in assets/brand/oxelis-mark.svg.
fn brand(pm: &mut Pixmap, x: f32, y: f32, size: f32) {
    let mut path = PathBuilder::new();
    path.move_to(151., 58.);
    path.line_to(151., 35.);
    path.quad_to(151., 9., 125., 9.);
    path.line_to(52., 9.);
    path.quad_to(9., 9., 9., 52.);
    path.line_to(9., 108.);
    path.quad_to(9., 151., 52., 151.);
    path.line_to(81., 151.);
    path.line_to(59., 59.);
    path.line_to(151., 88.);
    path.line_to(114., 110.);
    path.line_to(149., 149.);
    if let Some(path) = path.finish() {
        let mut paint = Paint::default();
        paint.set_color(c(129, 129, 140));
        let stroke = tiny_skia::Stroke {
            width: 14.0,
            line_cap: tiny_skia::LineCap::Round,
            line_join: tiny_skia::LineJoin::Round,
            ..Default::default()
        };
        let k = size / 160.0;
        pm.stroke_path(&path, &paint, &stroke, Transform::from_row(k, 0., 0., k, x, y), None);
    }
}

fn style(f: impl FnOnce(&mut Style)) -> Style {
    let mut x = Style::DEFAULT;
    f(&mut x);
    x
}

type Kinds = HashMap<NodeId, (Kind, String)>;

struct B {
    t: TaffyTree<()>,
    kinds: Kinds,
    s: f32,
}

impl B {
    fn len(&self, v: f32) -> Dimension {
        Dimension::Length(v * self.s)
    }
    fn pad(&self, v: f32) -> LengthPercentage {
        LengthPercentage::Length(v * self.s)
    }
    fn sz(&self, w: Option<f32>, h: f32) -> Size<Dimension> {
        Size { width: w.map_or(Dimension::Auto, |w| self.len(w)), height: self.len(h) }
    }
    fn leaf(&mut self, w: Option<f32>, h: f32, k: Kind, label: &str) -> NodeId {
        let st = style(|x| x.size = self.sz(w, h));
        let n = self.t.new_leaf(st).unwrap();
        self.kinds.insert(n, (k, label.to_string()));
        n
    }
    fn text(&mut self, size: f32, bold: bool, sec: bool, label: &str) -> NodeId {
        self.leaf(None, size * 1.5 + 2.0, Kind::Text { size, bold, tone: sec as u8 }, label)
    }
    fn message(&mut self, msg: &str, warn: bool) -> NodeId {
        self.leaf(None, 20.0, Kind::Text { size: 12.0, bold: false, tone: if warn { 2 } else { 1 } }, msg)
    }

    fn choices(&mut self, options: Vec<NodeId>) -> NodeId {
        self.t.new_with_children(style(|x| {
            x.flex_wrap = FlexWrap::Wrap;
            x.gap = Size { width: self.pad(5.0), height: self.pad(5.0) };
        }), &options).unwrap()
    }

    fn stacked(&mut self, children: Vec<NodeId>) -> NodeId {
        self.t.new_with_children(style(|x| {
            x.flex_direction = FlexDirection::Column;
            x.padding = Rect { left: self.pad(18.0), right: self.pad(18.0), top: self.pad(14.0), bottom: self.pad(16.0) };
            x.gap = Size { width: self.pad(0.0), height: self.pad(5.0) };
        }), &children).unwrap()
    }

    fn row(&mut self, left: Vec<NodeId>, right: NodeId) -> NodeId {
        self.padded_row(left, right, 14.0)
    }

    fn padded_row(&mut self, left: Vec<NodeId>, right: NodeId, padding: f32) -> NodeId {
        let lab = self.t.new_with_children(style(|x| { x.flex_direction = FlexDirection::Column; x.flex_grow = 1.0; x.gap = Size { width: LengthPercentage::Length(0.0), height: self.pad(2.0) }; }), &left).unwrap();
        let p = |v| self.pad(v);
        self.t.new_with_children(style(|x| {
            x.align_items = Some(AlignItems::Center);
            x.padding = Rect { left: p(18.0), right: p(18.0), top: p(padding), bottom: p(padding) };
            x.gap = Size { width: p(16.0), height: LengthPercentage::Length(0.0) };
        }), &[lab, right]).unwrap()
    }
    fn card(&mut self, rows: Vec<NodeId>) -> NodeId {
        let n = self.t.new_with_children(style(|x| x.flex_direction = FlexDirection::Column), &rows).unwrap();
        self.kinds.insert(n, (Kind::Card, String::new()));
        n
    }
}



impl App {
    fn colors(&self) -> Pal {
        let mut p = palette(self.dark);
        for (name, slot) in [("bg", &mut p.bg), ("side", &mut p.side), ("card", &mut p.card), ("border", &mut p.border), ("text", &mut p.text), ("sec", &mut p.sec), ("accent", &mut p.accent), ("on_accent", &mut p.on_accent), ("hover", &mut p.hover), ("off", &mut p.off), ("warn", &mut p.warn)] {
            if let Some((r, g, b)) = self.theme.color(self.dark, name) {
                *slot = c(r, g, b);
            }
        }
        p
    }

    fn render(&mut self) {
        let (w, h) = (self.pm.width() as f32, self.pm.height() as f32);
        let p = self.colors();
        let th = &self.theme;
        let mut detail_hits = Vec::new();
        let mut tip = None;
        let s = self.scale;
        let side_w = if self.navigation_collapsed { COLLAPSED_NAV } else { th.measure("side_width").min((w / s - 500.0).max(140.0)) };
        let nav_h = th.measure("nav_height");
        let radius = th.measure("radius");
        let pad_x = th.measure("content_pad").min(if self.nav == MONITOR { 18.0 } else { 80.0 }).min(((w / s - side_w - 440.0) / 2.0).max(12.0));
        let gap = th.measure("gap");
        let side_right = th.side_right;
        let mut b = B { t: TaffyTree::new(), kinds: HashMap::new(), s };
        let pd = |v: f32| LengthPercentage::Length(v * s);

        let mut nav_names = vec![tr("set.nav.general"), tr("set.nav.monitor"), tr("set.nav.about"), tr("set.nav.ext"), tr("set.nav.capture")];
        nav_names.extend(self.pages.iter().map(|pg| pg.title.clone()));
        let toggle = tr(if self.navigation_collapsed { "set.nav.expand" } else { "set.nav.collapse" });
        let mut nav_items = vec![b.leaf(None, 40.0, Kind::NavToggle, &toggle)];
        for i in [MONITOR, GENERAL, CAPTURE, PLUGINS].into_iter().chain(BUILTINS..nav_names.len()) {
            nav_items.push(b.leaf(None, nav_h, Kind::Nav(i), &nav_names[i]));
        }
        nav_items.push(b.t.new_leaf(style(|x| x.flex_grow = 1.0)).unwrap());
        nav_items.push(b.leaf(None, nav_h, Kind::Nav(ABOUT), &nav_names[ABOUT]));
        let side = b.t.new_with_children(style(|x| {
            x.flex_direction = FlexDirection::Column;
            x.size = Size { width: Dimension::Length(side_w * s), height: Dimension::Length(h) };
            x.padding = Rect { left: pd(12.0), right: pd(12.0), top: pd(12.0), bottom: pd(14.0) };
            x.gap = Size { width: pd(0.0), height: pd(4.0) };
            x.flex_shrink = 0.0;
        }), &nav_items).unwrap();
        b.kinds.insert(side, (Kind::Side, String::new()));

        let title = if self.nav == MONITOR { tr("set.monitor.title") } else { nav_names[self.nav].clone() };
        let mut col = vec![b.text(18.0, true, false, &title)];
        match self.nav {
            MONITOR => {
                let (overview, rows) = self.monitor.summary();
                let (events, usage, processes) = (self.monitor.events_summary(), self.monitor.usage_summary(), self.monitor.process_summary());
                let available = w / s - side_w - 2.0 * pad_x;
                let stacked = available < 740.0 + gap;
                let left_w = available - if stacked || !self.show_rail { 0.0 } else { 248.0 + gap };
                let header = col[0];
                b.t.set_style(header, style(|x| x.flex_grow = 1.0)).unwrap();
                let toggle = b.leaf(Some(78.0), 29.0, Kind::RailToggle, &tr("set.monitor.rail"));
                col[0] = b.t.new_with_children(style(|x| x.justify_content = Some(JustifyContent::SpaceBetween)), &[header, toggle]).unwrap();
                let vertical = left_w < 460.0 + gap;
                let width = if vertical { left_w } else { (left_w - gap) / 2.0 };
                let memory = b.leaf(Some(width), 214.0, Kind::Chart, &overview);
                let memory = b.card(vec![memory]);
                let cpu = b.leaf(Some(width), 214.0, Kind::CpuChart, &self.monitor.cpu_summary());
                let cpu = b.card(vec![cpu]);
                let chart = b.t.new_with_children(style(|x| {
                    x.flex_direction = if vertical { FlexDirection::Column } else { FlexDirection::Row };
                    x.gap = Size { width: pd(gap), height: pd(gap) };
                }), &[memory, cpu]).unwrap();
                let details = b.text(13.0, true, false, &tr("set.monitor.details"));
                let table = b.leaf(None, 236.0, Kind::Processes, &rows);
                let table = b.card(vec![table]);
                let left = b.t.new_with_children(style(|x| {
                    x.flex_direction = FlexDirection::Column;
                    x.gap = Size { width: LengthPercentage::Length(0.0), height: LengthPercentage::Length(gap * s) };
                    x.min_size.width = Dimension::Length(0.0);
                    x.flex_grow = if stacked { 0.0 } else { 1.0 };
                }), &[chart, details, table]).unwrap();
                let events = b.leaf(None, monitor::EVENTS_H, Kind::Events, &events);
                let usage = b.leaf(None, monitor::USAGE_H, Kind::Usage, &usage);
                let processes = b.leaf(None, monitor::PROCESS_H, Kind::ProcessSummary, &processes);
                let rail = b.t.new_with_children(style(|x| {
                    x.flex_direction = FlexDirection::Column;
                    x.gap = Size { width: LengthPercentage::Length(0.0), height: LengthPercentage::Length(gap * s) };
                    x.size.width = if stacked { Dimension::Percent(1.0) } else { Dimension::Length(248.0 * s) };
                    x.flex_shrink = 0.0;
                }), &[usage, processes, events]).unwrap();
                let columns = [left, rail];
                let body = b.t.new_with_children(style(|x| {
                    x.flex_direction = if stacked { FlexDirection::Column } else { FlexDirection::Row };
                    x.align_items = Some(if stacked { AlignItems::Stretch } else { AlignItems::Start });
                    x.gap = Size { width: LengthPercentage::Length(gap * s), height: LengthPercentage::Length(gap * s) };
                    x.size.width = Dimension::Percent(1.0);
                }), &columns[..if self.show_rail { 2 } else { 1 }]).unwrap();
                col.push(body);
                col.push(b.leaf(None, 32.0, Kind::MonitorFooter, &self.monitor.footer()));
            }
            CAPTURE => self.capture_page(&mut b, &mut col),
            GENERAL => {
                let title = b.text(13.5, true, false, &tr("set.autostart"));
                let desc = b.text(12.0, false, true, &tr("set.autostart.d"));
                let toggle = b.leaf(Some(38.0), 20.0, Kind::Toggle, "");
                let startup = b.row(vec![title, desc], toggle);
                let title = b.text(13.5, true, false, &tr("set.head.hotkey"));
                let mut left = vec![title];
                if let Some((msg, warn)) = &self.status {
                    left.push(b.message(msg, *warn));
                } else {
                    left.push(b.text(12.0, false, true, &tr("set.hotkey.d")));
                }
                let label = if self.recording { tr("set.hotkey.press") } else { show_hotkey(&self.hotkey) };
                let key_width = (self.fonts.width(&label, 12.5 * s, false) / s + 24.0).clamp(152.0, 228.0);
                let chip = b.leaf(Some(key_width), 30.0, Kind::Chip, &label);
                let hotkey = b.row(left, chip);
                let title = b.text(13.5, true, false, &tr("set.capture.f1"));
                let hint = if self.capture_f1 && self.active_triggers.is_some_and(|(ok, _)| !ok) {
                    b.message(&tr("set.capture.busy"), true)
                } else {
                    b.text(12.0, false, true, &tr("set.capture.f1.d"))
                };
                let toggle = b.leaf(Some(38.0), 20.0, Kind::CaptureF1, "");
                let f1 = b.row(vec![title, hint], toggle);
                let title = b.text(13.5, true, false, &tr("set.capture.mouse"));
                let names = [tr("set.capture.off"), tr("set.capture.back"), tr("set.capture.forward")];
                let choices = names.iter().enumerate().map(|(i, name)| b.leaf(Some(100.0), 30.0, Kind::CaptureMouse(i), name)).collect();
                let choices = b.choices(choices);
                let hint = if self.active_triggers.is_some_and(|(_, side)| side != self.capture_mouse) {
                    b.message(&tr("set.capture.busy"), true)
                } else {
                    b.text(12.0, false, true, &tr("set.capture.mouse.d"))
                };
                let mouse = b.stacked(vec![title, choices, hint]);
                col.push(b.card(vec![startup, hotkey, f1, mouse]));

                let title = b.text(13.5, true, false, &tr("set.appearance"));
                let names = [tr("set.appearance.auto"), tr("set.appearance.light"), tr("set.appearance.dark")];
                let choices = names.iter().enumerate().map(|(i, name)| b.leaf(Some(100.0), 30.0, Kind::Appearance(i), name)).collect();
                let choices = b.choices(choices);
                let hint = b.text(12.0, false, true, &tr("set.appearance.d"));
                let appearance = b.stacked(vec![title, choices, hint]);

                let lang = b.text(13.5, true, false, &tr("set.lang"));
                let names = [tr("set.lang.auto"), "简体中文".to_string(), "English".to_string()];
                let choices = names.iter().enumerate().map(|(i, name)| b.leaf(Some(100.0), 30.0, Kind::Seg(i), name)).collect();
                let choices = b.choices(choices);
                let hint = b.text(12.0, false, true, &tr("set.lang.d"));
                let language = b.stacked(vec![lang, choices, hint]);

                let title = b.text(13.5, true, false, &tr("set.ocr"));
                let choices = self.ocr_tags.iter().enumerate().map(|(i, tag)| {
                    let name = match tag.as_str() {
                        "auto" => tr("set.ocr.auto"),
                        "profile" => tr("set.ocr.profile"),
                        t => ocr_name(t),
                    };
                    b.leaf(Some(100.0), 30.0, Kind::Ocr(i), &name)
                }).collect();
                let choices = b.choices(choices);
                let hint = b.text(12.0, false, true, &tr("set.ocr.d"));
                let ocr = b.stacked(vec![title, choices, hint]);
                col.push(b.card(vec![appearance, language, ocr]));
            }
            PLUGINS => {
                let title = b.text(13.5, true, false, &tr("set.ext"));
                let desc = b.text(12.0, false, true, &tr("set.ext.d"));
                let toggle = b.leaf(Some(38.0), 20.0, Kind::ExtToggle, "");
                let mut rows = vec![b.row(vec![title, desc], toggle)];
                if self.extensions {
                    let title = b.text(13.5, true, false, &tr("set.ext.install"));
                    let desc = b.text(12.0, false, true, &tr("set.ext.install.d"));
                    let pick = b.leaf(Some(112.0), 30.0, Kind::MInstall, &tr("set.ext.pick"));
                    let browse = b.leaf(Some(112.0), 30.0, Kind::MBrowse, &tr("set.ext.browse"));
                    let buttons = b.choices(vec![pick, browse]);
                    let install = b.stacked(vec![title, desc, buttons]);
                    rows.push(install);
                }
                col.push(b.card(rows));
                if let Some((msg, warn)) = &self.ext_status {
                    col.push(b.message(msg, *warn));
                }
                if self.extensions {
                    let tabs: Vec<NodeId> = ["set.tab.installed", "set.tab.community"].iter().enumerate().map(|(i, k)| b.leaf(Some(100.0), 32.0, Kind::Tab(i), &tr(k))).collect();
                    col.push(b.choices(tabs));
                    let mut rows = Vec::new();
                    for (i, e) in self.installed.iter().enumerate().filter(|(_, e)| self.tab == 0 || e.community) {
                        let mut title = e.title.clone();
                        let sub = if e.about.is_empty() { &e.folder } else { &e.about };
                        if !e.meta.is_empty() {
                            title = format!("{title}   {}", e.meta);
                        }
                        let (t1, t2) = (b.text(13.5, true, false, &title), b.text(12.0, false, true, sub));
                        let sw = b.leaf(Some(38.0), 20.0, Kind::MToggle(i), &e.title);
                        let rm = b.leaf(Some(96.0), 30.0, Kind::MRemove(i), &tr(if self.confirm == Some(i) { "set.ext.sure" } else { "set.ext.remove" }));
                        let kids = if e.managed { vec![b.leaf(Some(80.0), 30.0, Kind::MOpen(i), &tr("set.ext.settings")), sw, rm] } else { vec![sw, rm] };
                        let right = b.t.new_with_children(style(|x| {
                            x.align_items = Some(AlignItems::Center);
                            x.gap = Size { width: pd(12.0), height: LengthPercentage::Length(0.0) };
                        }), &kids).unwrap();
                        rows.push(b.row(vec![t1, t2], right));
                    }
                    if rows.is_empty() {
                        col.push(b.text(13.0, false, true, &tr("set.ext.none")));
                    } else {
                        col.push(b.card(rows));
                    }
                }
            }
            n if n >= BUILTINS => {
                use crate::pages::Item;
                let page = &self.pages[n - BUILTINS];
                for (ii, item) in page.items.iter().enumerate() {
                    match item {
                        Item::Head(h) => col.push(b.text(13.0, true, true, h)),
                        Item::Text(t) => col.push(b.text(14.0, false, false, t)),
                        Item::Toggle { label, desc, .. } => {
                            let (t1, t2) = (b.text(14.0, false, false, label), b.text(12.0, false, true, desc));
                            let sw = b.leaf(Some(38.0), 20.0, Kind::PToggle(ii), label);
                            let r = b.row(vec![t1, t2], sw);
                            col.push(b.card(vec![r]));
                        }
                        Item::Choice { label, desc, options, .. } => {
                            let segs: Vec<NodeId> = options.iter().enumerate().map(|(oi, o)| b.leaf(Some(80.0), 32.0, Kind::PChoice(ii, oi), o)).collect();
                            let segrow = b.choices(segs);
                            let (t1, t2) = (b.text(14.0, false, false, label), b.text(12.0, false, true, desc));
                            let r = b.stacked(vec![t1, t2, segrow]);
                            col.push(b.card(vec![r]));
                        }
                        Item::Button { label, desc, .. } => {
                            let t1 = b.text(14.0, false, false, desc);
                            let btn = b.leaf(Some(110.0), 32.0, Kind::PButton(ii), label);
                            let r = b.row(vec![t1], btn);
                            col.push(b.card(vec![r]));
                        }
                    }
                }
            }
            _ => {
                let name = b.text(17.0, true, false, "Oxelis");
                let subtitle = b.text(13.0, false, true, &tr("set.about.d"));
                let version = b.text(12.0, false, true, &oxelis_i18n::tf("set.about.ver", &[&env!("CARGO_PKG_VERSION")]));
                let product = b.stacked(vec![name, subtitle, version]);
                col.push(b.card(vec![product]));
                col.push(b.text(12.0, false, true, &tr("set.about.local")));
            }
        }

        let col_head = col[0];
        let content = b.t.new_with_children(style(|x| {
            x.flex_direction = FlexDirection::Column;
            x.size.width = Dimension::Length(w - side_w * s);
            x.min_size.width = Dimension::Length(0.0);
            x.align_self = Some(AlignSelf::Start); // as tall as the page, which then scrolls
            x.padding = Rect { left: pd(pad_x), right: pd(pad_x), top: pd(14.0), bottom: pd(if self.nav == MONITOR { 0.0 } else { 20.0 }) };
            x.gap = Size { width: LengthPercentage::Length(0.0), height: pd(gap) };
        }), &col).unwrap();
        let root = b.t.new_with_children(style(|x| x.size = Size { width: Dimension::Length(w), height: Dimension::Length(h) }), &(if side_right { [content, side] } else { [side, content] })).unwrap();
        b.t.compute_layout(root, Size { width: AvailableSpace::Definite(w), height: AvailableSpace::Definite(h) }).unwrap();
        let page_h = b.t.layout(content).unwrap().size.height.max(h);
        let (t, kinds) = (b.t, b.kinds);
        if self.scroll_nav != self.nav {
            self.scroll_nav = self.nav;
            self.scroll = 0.0;
        }
        self.max_scroll = (page_h - h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, self.max_scroll);

        self.pm.fill(p.bg);
        self.hits.clear();
        self.texts.clear();
        let mut stack = vec![(root, 0.0f32, 0.0f32)];
        let mut order = vec![];
        while let Some((n, ox, oy)) = stack.pop() {
            let l = t.layout(n).unwrap();
            let (x, y) = (ox + l.location.x, oy + l.location.y - if n == content { self.scroll } else { 0.0 });
            let y = if matches!(kinds.get(&n), Some((Kind::MonitorFooter, _))) {
                page_h - l.size.height - self.scroll
            } else { y };
            order.push((n, x, y, l.size.width, l.size.height));
            for ch in t.children(n).unwrap().into_iter().rev() {
                stack.push((ch, x, y));
            }
        }
        if self.nav == MONITOR {
            let header = t.layout(col_head).unwrap();
            let top = header.location.y + header.size.height + gap * s / 3.0 - self.scroll;
            let bottom = page_h - 32.0 * s - self.scroll;
            let start = t.layout(content).unwrap().location.x;
            let width = w - side_w * s;
            if self.dark {
                let dot = tint(p.bg, p.text, 0.06);
                let cross = tint(p.bg, p.text, 0.10);
                let mut path = PathBuilder::new();
                for j in 0..((bottom - top) / (20.0 * s)).ceil() as usize {
                    let y = (top + (7.0 + 20.0 * j as f32) * s).round();
                    if y < 0.0 || y >= bottom.min(h) { continue; }
                    for i in 0..(width / (20.0 * s)) as usize {
                        let x = (start + (9.0 + 20.0 * i as f32) * s).round();
                        if i % 4 == 0 && j % 4 == 0 {
                            hline(&mut self.pm, x - 2.0 * s, y, 5.0 * s, 1.0, cross);
                            hline(&mut self.pm, x, y - 2.0 * s, 1.0, 5.0 * s, cross);
                        } else if let Some(rect) = SRect::from_xywh(x, y, s, s) {
                            path.push_rect(rect);
                        }
                    }
                }
                if let Some(path) = path.finish() {
                    let mut paint = Paint::default();
                    paint.set_color(dot);
                    self.pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
            hline(&mut self.pm, start, top.round(), width, 1.0, p.border);
            for &(node, x, y, ww, _) in &order {
                match kinds.get(&node).map(|entry| entry.0) {
                    Some(Kind::Usage) if x > start + (pad_x + 1.0) * s => {
                        hline(&mut self.pm, x - gap * s / 2.0, top, 1.0, bottom - top, p.border);
                    }
                    Some(Kind::ProcessSummary | Kind::Events) => {
                        hline(&mut self.pm, x + 14.0 * s, y - gap * s / 2.0, ww - 28.0 * s, 1.0, p.border);
                    }
                    _ => {}
                }
            }
        }
        // backgrounds first
        for &(n, x, y, ww, hh) in &order {
            match kinds.get(&n).map(|k| k.0) {
                Some(Kind::Side) => {
                    hline(&mut self.pm, x, y, ww, hh, p.side);
                    hline(&mut self.pm, if side_right { x } else { x + ww - 1.0 }, y, 1.0, hh, p.border);
                }
                Some(Kind::Card) => {
                    rrect(&mut self.pm, x, y, ww, hh, radius * s, p.border);
                    rrect(&mut self.pm, x + s, y + s, ww - 2.0 * s, hh - 2.0 * s, (radius - 1.0).max(0.0) * s, p.card);
                    for k2 in t.children(n).unwrap().iter().skip(1) {
                        let ly = y + t.layout(*k2).unwrap().location.y;
                        hline(&mut self.pm, x + 18.0 * s, ly, ww - 36.0 * s, s.max(1.0), p.border);
                    }
                }
                _ => {}
            }
        }
        // Draw and publish the same controls, in reading order, with the same selection state.
        let mut items = Vec::new();
        for &(n, x, y, ww, hh) in &order {
            let Some((k, label)) = kinds.get(&n).cloned() else { continue };
            let hov = self.hover == Some(k);
            let (role, on) = match k {
                Kind::NavToggle => {
                    if hov {
                        rrect(&mut self.pm, x, y, ww, hh, 6.0 * s, p.hover);
                        let side = if side_right { TipSide::Left } else { TipSide::Right };
                        let edge = if side_right { x - 12.0 * s } else { x + ww + 12.0 * s };
                        tip = Some(Tip { anchor: (edge, y + hh / 2.0), lines: vec![format!("{label}  Ctrl+B")], side });
                    }
                    let size = 23.0 * s;
                    let logo_x = if self.navigation_collapsed { x + (ww - size) / 2.0 } else { x + 5.0 * s };
                    brand(&mut self.pm, logo_x, y + (hh - size) / 2.0, size);
                    if !self.navigation_collapsed {
                        self.fonts.draw("Oxelis", x + 35.0 * s, y + 9.0 * s, 17.0 * s, true, p.text);
                        let arrow = if side_right { "\u{e76c}" } else { "\u{e76b}" };
                        self.fonts.draw(arrow, x + ww - 19.0 * s, y + 12.0 * s, 12.0 * s, false, p.sec);
                    }
                    (acc::Role::Button, false)
                }
                Kind::RailToggle => {
                    let bg = if hov { p.hover } else { tint(p.bg, p.accent, 0.14) };
                    if hov || self.show_rail { rrect(&mut self.pm, x, y, ww, hh, 5.0 * s, bg); }
                    let ink = if self.show_rail { p.accent } else { p.sec };
                    self.fonts.draw("\u{e8a1}", x + 7.0 * s, y + 5.0 * s, 15.0 * s, false, ink);
                    self.fonts.draw(&label, x + 28.0 * s, y + 6.0 * s, 12.5 * s, false, ink);
                    (acc::Role::Toggle, self.show_rail)
                }
                Kind::MonitorFooter => {
                    hline(&mut self.pm, x - pad_x * s, y, ww + 2.0 * pad_x * s, 1.0, p.border);
                    self.fonts.draw(&label, x, y + 7.0 * s, 12.0 * s, false, p.sec);
                    let version = concat!("Oxelis  ", env!("CARGO_PKG_VERSION"));
                    let end = x + ww - self.fonts.width(version, 12.0 * s, false);
                    if end > x + self.fonts.width(&label, 12.0 * s, false) + 12.0 * s {
                        self.fonts.draw(version, end, y + 7.0 * s, 12.0 * s, false, p.sec);
                    }
                    (acc::Role::Text, false)
                }
                Kind::Chart | Kind::CpuChart | Kind::Processes => {
                    if let Some(t) = self.monitor.draw(&mut self.pm, &mut self.fonts, &p, k, (x, y, ww, hh), s, self.pointer, &mut detail_hits) {
                        tip = Some(t);
                    }
                    self.texts.push((x, y, ww, hh, label.clone()));
                    (acc::Role::Text, false)
                }
                Kind::Events | Kind::Usage | Kind::ProcessSummary => {
                    self.monitor.draw_rail(&mut self.pm, &mut self.fonts, &p, k, (x, y, ww, hh), s);
                    self.texts.push((x, y, ww, hh, label.clone()));
                    (acc::Role::Text, false)
                }
                Kind::Nav(i) => {
                    let sel = self.nav == i;
                    let brand = if self.dark && th.color(true, "accent").is_none() { c(54, 102, 250) } else { p.accent };
                    let accent = tint(p.side, brand, if self.dark { 0.16 } else { 0.10 });
                    if sel || hov {
                        rrect(&mut self.pm, x, y, ww, hh, 7.0 * s, if sel { accent } else { p.hover });
                    }
                    if sel {
                        rrect(&mut self.pm, x, y + hh / 2.0 - 8.0 * s, 3.0 * s, 16.0 * s, s, brand);
                    }
                    let icon = match i {
                        MONITOR => "\u{e9d9}",
                        GENERAL => "\u{e713}",
                        CAPTURE => "\u{e722}",
                        PLUGINS => "\u{e74c}",
                        ABOUT => "\u{e946}",
                        _ => "\u{e8a5}",
                    };
                    let fg = if sel { p.accent } else { p.text };
                    let px = 13.5 * s;
                    if self.navigation_collapsed {
                        self.fonts.draw(icon, x + (ww - 16.0 * s) / 2.0, y + hh / 2.0 - 10.0 * s, 16.0 * s, false, if sel { fg } else { p.sec });
                        if hov && !sel {
                            let side = if side_right { TipSide::Left } else { TipSide::Right };
                            let edge = if side_right { x - 12.0 * s } else { x + ww + 12.0 * s };
                            tip = Some(Tip { anchor: (edge, y + hh / 2.0), lines: vec![label.clone()], side });
                        }
                    } else {
                        let name = self.fonts.fit(&label, px, sel, ww - 48.0 * s);
                        self.fonts.draw(icon, x + 12.0 * s, y + hh / 2.0 - 10.0 * s, 16.0 * s, false, if sel { fg } else { p.sec });
                        self.fonts.draw(&name, x + 40.0 * s, y + (hh - px * 1.3) / 2.0, px, sel, fg);
                    }
                    (acc::Role::Nav, sel)
                }
                Kind::Text { size, bold, tone } => {
                    let px = size * s;
                    let col = match tone {
                        2 => p.warn,
                        1 => p.sec,
                        _ => p.text,
                    };
                    let visible = self.fonts.fit(&label, px, bold, ww);
                    let tw = self.fonts.width(&visible, px, bold);
                    if self.all || self.sel.as_deref() == Some(label.as_str()) {
                        rrect(&mut self.pm, x - 3.0 * s, y, tw + 6.0 * s, hh, 3.0 * s, p.border);
                    }
                    self.fonts.draw(&visible, x, y + (hh - px * 1.3) / 2.0, px, bold, col);
                    self.texts.push((x, y, tw, hh, label.clone()));
                    if label.is_empty() {
                        continue;
                    }
                    (acc::Role::Text, false)
                }
                Kind::Tool(id) => {
                    let on = self.prefs.layout.iter().any(|&entry| entry == (id, true));
                    let source = self.tool_drag.as_ref().is_some_and(|d| d.id == id);
                    capture_page::tile(&mut self.pm, &p, (x, y, ww, hh), s, id, on, hov, source);
                    if let Some(drag) = self.tool_drag.as_ref().filter(|d| hov && !source && d.moved) {
                        let from = drag.id;
                        let position = |id| self.prefs.layout.iter().position(|v| v.0 == id);
                        let edge = if position(from) < position(id) { x + ww + s } else { x - 3.0*s };
                        hline(&mut self.pm, edge, y, 2.0*s, hh, p.accent);
                    }
                    (acc::Role::Toggle, on)
                }
                Kind::Toggle | Kind::CaptureFlag(_) | Kind::CaptureF1 | Kind::ExtToggle | Kind::PToggle(_) | Kind::MToggle(_) => {
                    let on = match k {
                        Kind::MToggle(i) => self.installed.get(i).is_some_and(|e| e.enabled),
                        Kind::CaptureFlag(flag) => self.prefs.on(flag),
                        Kind::CaptureF1 => self.capture_f1,
                        Kind::ExtToggle => self.extensions,
                        Kind::PToggle(ii) => self.page_value(ii) == "on",
                        _ => self.autostart,
                    };
                    let track = if on { p.accent } else { p.off };
                    rrect(&mut self.pm, x, y, ww, hh, hh / 2.0, track);
                    let r = hh * if hov { 0.38 } else { 0.34 };
                    let cx = if on { x + ww - hh / 2.0 } else { x + hh / 2.0 };
                    rrect(&mut self.pm, cx - r, y + hh / 2.0 - r, r * 2.0, r * 2.0, r, if on { p.on_accent } else { p.card });
                    (acc::Role::Toggle, on)
                }
                Kind::ResetToolbar | Kind::ResetTools | Kind::PButton(_) | Kind::MInstall | Kind::MBrowse | Kind::MOpen(_) | Kind::MRemove(_) => {
                    rrect(&mut self.pm, x, y, ww, hh, 6.0 * s, if hov { p.accent } else { p.border });
                    rrect(&mut self.pm, x + s, y + s, ww - 2.0 * s, hh - 2.0 * s, 5.0 * s, if hov { p.accent } else { p.bg });
                    let px = 12.5 * s;
                    let label = self.fonts.fit(&label, px, false, ww - 10.0 * s);
                    let tw = self.fonts.width(&label, px, false);
                    self.fonts.draw(&label, x + (ww - tw) / 2.0, y + (hh - px * 1.3) / 2.0, px, false, if hov { p.on_accent } else { p.text });
                    (acc::Role::Button, false)
                }
                Kind::Guide(_) | Kind::Seg(_) | Kind::Tab(_) | Kind::PChoice(..) | Kind::Ocr(_) | Kind::CaptureMouse(_) | Kind::Appearance(_) => {
                    let sel = match k {
                        Kind::Guide(i) => self.prefs.guide == i,
                        Kind::Tab(i) => self.tab == i,
                        Kind::Ocr(i) => self.ocr_tags.get(i) == Some(&self.ocr),
                        Kind::PChoice(ii, _) => self.page_value(ii) == label,
                        Kind::Seg(i) => self.lang == i,
                        Kind::CaptureMouse(i) => self.capture_mouse == i,
                        Kind::Appearance(i) => self.appearance == i,
                        _ => false,
                    };
                    let surface = tint(p.card, p.accent, if self.dark { 0.18 } else { 0.09 });
                    let px = 12.5 * s;
                    let label = self.fonts.fit(&label, px, sel, ww - 10.0 * s);
                    let tw = self.fonts.width(&label, px, sel);
                    if matches!(k, Kind::Tab(_)) {
                        if sel {
                            rrect(&mut self.pm, x + (ww - tw) / 2.0, y + hh - 2.0 * s, tw, 2.0 * s, s, p.accent);
                        } else if hov {
                            rrect(&mut self.pm, x, y, ww, hh, 6.0 * s, p.hover);
                        }
                    } else {
                        rrect(&mut self.pm, x, y, ww, hh, 6.0 * s, if sel { p.accent } else if hov { p.off } else { p.border });
                        rrect(&mut self.pm, x + s, y + s, ww - 2.0 * s, hh - 2.0 * s, 5.0 * s, if sel { surface } else { p.card });
                    }
                    self.fonts.draw(&label, x + (ww - tw) / 2.0, y + (hh - px * 1.3) / 2.0, px, sel, if sel { p.accent } else { p.text });
                    (acc::Role::Seg, sel)
                }
                Kind::Chip => {
                    let edge = if self.recording { p.accent } else if hov { p.sec } else { p.border };
                    rrect(&mut self.pm, x, y, ww, hh, 6.0 * s, edge);
                    rrect(&mut self.pm, x + s, y + s, ww - 2.0 * s, hh - 2.0 * s, 5.0 * s, p.bg);
                    let px = 12.5 * s;
                    let label = self.fonts.fit(&label, px, false, ww - 10.0 * s);
                    let tw = self.fonts.width(&label, px, false);
                    self.fonts.draw(&label, x + (ww - tw) / 2.0, y + (hh - px * 1.3) / 2.0, px, false, p.text);
                    (acc::Role::Button, false)
                }
                Kind::Side | Kind::Card => continue,
            };
            if role != acc::Role::Text {
                self.hits.push((x, y, ww, hh, k));
            }
            let name = match k {
                Kind::Chip => oxelis_i18n::tf("set.hotkey.name", &[&label]),
                Kind::Toggle => tr("set.autostart"),
                Kind::CaptureF1 => tr("set.capture.f1"),
                Kind::CaptureMouse(_) => format!("{} · {label}", tr("set.capture.mouse")),
                Kind::ExtToggle => tr("set.ext"),
                Kind::Ocr(_) => format!("{} · {label}", tr("set.ocr")),
                Kind::MOpen(i) | Kind::MRemove(i) => format!("{label} · {}", self.installed[i].title),
                _ => label,
            };
            items.push(acc::Item { kind: k, role, name, rect: (x, y, ww, hh), on, focus: false });
        }
        self.details = detail_hits;
        self.detail = self.pointer.and_then(|pointer| detail_at(&self.details, pointer));
        self.tip = tip;
        if self.max_scroll > 0.0 {
            let ph = page_h.max(1.0);
            let edge = if side_right { w - side_w * s } else { w };
            rrect(&mut self.pm, edge - 6.0 * s, h * self.scroll / ph, 4.0 * s, h * h / ph, 2.0 * s, p.border);
        }
        if let Ok(mut st) = self.acc.lock() {
            st.publish(self.nav, items);
        }
    }

    /// Draws hover details after the page text, so the text of the page underneath does not
    /// show through the box. The caller flushes the queued text again afterwards.
    fn draw_tip(&mut self) -> bool {
        let Some(tip) = self.tip.take() else { return false };
        let s = self.scale;
        let p = self.colors();
        let px = 12.0 * s;
        let pad_x = 10.0 * s;
        let pad_y = 8.0 * s;
        let line_h = px * 1.5;
        let max_text = (self.pm.width() as f32 - 32.0 * s).max(1.0);
        let lines: Vec<String> = tip.lines.iter().map(|line| self.fonts.fit(line, px, false, max_text)).collect();
        let width = lines.iter().map(|line| self.fonts.width(line, px, false)).fold(0.0, f32::max) + 2.0 * pad_x;
        let height = lines.len() as f32 * line_h + 2.0 * pad_y;
        let (ww, hh) = (self.pm.width() as f32, self.pm.height() as f32);
        let margin = 8.0 * s;
        let gap = 10.0 * s;
        let (mut x, mut y) = match tip.side {
            TipSide::Above => {
                let mut y = tip.anchor.1 - gap - height;
                if y < margin {
                    y = (tip.anchor.1 + gap).min(hh - margin - height);
                }
                (tip.anchor.0 - width / 2.0, y)
            }
            TipSide::Right => (tip.anchor.0 + gap, tip.anchor.1 - height / 2.0),
            TipSide::Left => (tip.anchor.0 - gap - width, tip.anchor.1 - height / 2.0),
        };
        x = x.clamp(margin, (ww - margin - width).max(margin));
        y = y.clamp(margin, (hh - margin - height).max(margin));
        let r = 6.0 * s;
        rrect(&mut self.pm, x, y, width, height, r, p.border);
        rrect(&mut self.pm, x + s, y + s, width - 2.0 * s, height - 2.0 * s, (r - s).max(0.0), p.card);
        for (i, line) in lines.iter().enumerate() {
            self.fonts.draw(line, x + pad_x, y + pad_y + i as f32 * line_h, px, false, p.text);
        }
        true
    }

    fn present(&mut self, hdc: HDC) {
        let (w, h) = (self.pm.width() as i32, self.pm.height() as i32);
        let src = self.pm.data();
        self.bgra.resize(src.len(), 0);
        for (d, s) in self.bgra.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 255;
        }
        unsafe {
            let mut bi: BITMAPINFO = zeroed();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..zeroed() };
            SetDIBitsToDevice(hdc, 0, 0, w as u32, h as u32, 0, 0, 0, h as u32, self.bgra.as_ptr() as *const _, &bi, DIB_RGB_COLORS);
        }
    }

    /// Switches this window's language at once; the daemon and the worker read the file when they
    /// start or open.
    fn set_language(&mut self, hwnd: HWND, i: usize) {
        self.lang = i;
        let _ = oxelis_ipc::config::set("language", LANGS[i]);
        let requested = if LANGS[i].is_empty() { oxelis_i18n::system_language() } else { LANGS[i].to_string() };
        oxelis_i18n::init(&requested);
        unsafe {
            SetWindowTextW(hwnd, wide(&tr("set.title")).as_ptr());
        }
        self.status = None;
    }

    fn toggle_navigation(&mut self) {
        self.navigation_collapsed = !self.navigation_collapsed;
        let _ = oxelis_ipc::config::set("nav_collapsed", if self.navigation_collapsed { "1" } else { "0" });
    }

    fn set_appearance(&mut self, hwnd: HWND, i: usize) {
        self.appearance = i;
        let _ = oxelis_ipc::config::set("appearance", APPEARANCES[i]);
        self.dark = appearance_dark(i);
        apply_titlebar(hwnd, self.dark);
    }

    /// Pointer clicks and UI Automation use the same controls and confirmation rules.
    fn activate(&mut self, hwnd: HWND, hit: Option<Kind>) {
        self.recording = hit == Some(Kind::Chip);
        if !matches!(hit, Some(Kind::MRemove(_))) {
            self.confirm = None;
        }
        self.all = false;
        self.sel = None;
        match hit {
            Some(Kind::Nav(i)) if i < BUILTINS + self.pages.len() => self.nav = i,
            Some(Kind::NavToggle) => self.toggle_navigation(),
            Some(Kind::RailToggle) => self.show_rail = !self.show_rail,
            Some(Kind::Appearance(i)) if i < APPEARANCES.len() => self.set_appearance(hwnd, i),
            Some(Kind::Toggle) => self.toggle_autostart(hwnd),
            Some(k @ (Kind::CaptureFlag(_) | Kind::Tool(_) | Kind::Guide(_) | Kind::ResetToolbar | Kind::ResetTools)) => self.capture_action(k),
            Some(Kind::CaptureF1) => {
                if oxelis_ipc::config::set("capture_f1", if self.capture_f1 { "0" } else { "1" }).is_ok() {
                    self.capture_f1 = !self.capture_f1;
                    self.ask_daemon(hwnd);
                }
            }
            Some(Kind::CaptureMouse(i)) => {
                if oxelis_ipc::config::set("capture_mouse", &i.to_string()).is_ok() {
                    self.capture_mouse = i;
                    self.ask_daemon(hwnd);
                }
            }
            Some(Kind::ExtToggle) => self.toggle_extensions(),
            Some(Kind::MInstall) => self.install_dialog(hwnd),
            Some(Kind::MBrowse) => self.browse_more(),
            Some(Kind::MOpen(i)) => {
                if let Some(e) = self.installed.get(i) {
                    manager_run_bg(&e.folder);
                }
            }
            Some(Kind::Tab(i)) => {
                self.tab = i;
                self.scroll = 0.0;
            }
            Some(k @ (Kind::MToggle(_) | Kind::MRemove(_))) => self.manage_click(k),
            Some(Kind::Seg(i)) if i < LANGS.len() => self.set_language(hwnd, i),
            Some(Kind::Ocr(i)) => {
                if let Some(tag) = self.ocr_tags.get(i) {
                    let _ = oxelis_ipc::config::set("ocr_lang", tag);
                    self.ocr.clone_from(tag);
                }
            }
            Some(Kind::Chip) => self.status = None,
            Some(k @ (Kind::PToggle(_) | Kind::PChoice(..) | Kind::PButton(_))) => self.page_click(k),
            _ => {}
        }
    }

    /// What the user chose in the switch or choice `ii` of the open plugin page.
    fn page_value(&self, ii: usize) -> String {
        let page = self.nav.checked_sub(BUILTINS).and_then(|i| self.pages.get(i));
        page.and_then(|pg| pg.items.get(ii).map(|i| pg.value(i))).unwrap_or_default()
    }

    /// A click on a switch, a choice or a button of a plugin page.
    fn page_click(&mut self, k: Kind) {
        use crate::pages::Item;
        let Some(page) = self.nav.checked_sub(BUILTINS).and_then(|i| self.pages.get_mut(i)) else { return };
        match k {
            Kind::PToggle(ii) => {
                if let Some(item @ Item::Toggle { .. }) = page.items.get(ii).cloned() {
                    let Item::Toggle { key, .. } = &item else { return };
                    let now = if page.value(&item) == "on" { "off" } else { "on" };
                    page.set(key, now);
                }
            }
            Kind::PChoice(ii, oi) => {
                if let Some(Item::Choice { key, options, .. }) = page.items.get(ii).cloned() {
                    if let Some(o) = options.get(oi) {
                        page.set(&key, o);
                    }
                }
            }
            Kind::PButton(ii) => {
                if let Some(Item::Button { command, args, .. }) = page.items.get(ii) {
                    launch(command, args, &page.dir, page.env(), false);
                }
            }
            _ => {}
        }
    }

    /// The extension switch: themes and plugin pages are read only while it is on.
    fn toggle_extensions(&mut self) {
        self.extensions = !self.extensions;
        let _ = oxelis_ipc::config::set("extensions", if self.extensions { "1" } else { "0" });
        self.load_extensions();
    }

    /// Asks for an extension file and installs it.
    fn install_dialog(&mut self, hwnd: HWND) {
        if let Some(file) = pick_file(hwnd) {
            self.install_from(&file);
        }
    }

    /// Puts the selected text, or the whole page when everything is selected, on the clipboard.
    fn copy(&self, hwnd: HWND) {
        use windows_sys::Win32::System::DataExchange::*;
        use windows_sys::Win32::System::Memory::*;
        let text = match (&self.sel, self.all) {
            (Some(t), false) => t.clone(),
            _ => self.texts.iter().map(|t| t.4.as_str()).collect::<Vec<_>>().join("
"),
        };
        let u: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        unsafe {
            if OpenClipboard(hwnd) == 0 {
                return;
            }
            EmptyClipboard();
            let mem = GlobalAlloc(GMEM_MOVEABLE, u.len() * 2);
            if !mem.is_null() {
                std::ptr::copy_nonoverlapping(u.as_ptr(), GlobalLock(mem) as *mut u16, u.len());
                GlobalUnlock(mem);
                SetClipboardData(13, mem); // CF_UNICODETEXT
            }
            CloseClipboard();
        }
    }

    fn install_from(&mut self, file: &std::path::Path) {
        self.ext_status = Some(match install_file(file) {
            Ok(name) => (oxelis_i18n::tf("set.ext.done", &[&name]), false),
            Err(e) => (oxelis_i18n::tf("set.ext.fail", &[&e]), true),
        });
        self.load_extensions();
    }

    /// Starts the plugin manager, or says where to get it.
    fn browse_more(&mut self) {
        let manager = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(MANAGER_EXE))).filter(|m| m.is_file());
        self.ext_status = match manager {
            Some(m) if launch(&m, &[], m.parent().unwrap_or(std::path::Path::new(".")), Vec::new(), false).is_some() => None,
            Some(_) => Some((tr("set.ext.mgr.fail"), true)),
            None => {
                open_url(MANAGER_URL);
                Some((oxelis_i18n::tf("set.ext.mgr.missing", &[&MANAGER_EXE]), true))
            }
        };
    }

    /// A click on the switch or the removal of an installed extension.
    fn manage_click(&mut self, k: Kind) {
        let root = oxelis_ipc::config::dir().join("plugins");
        match k {
            Kind::MToggle(i) => {
                if let Some(e) = self.installed.get(i) {
                    if e.managed {
                        // exit code 2: a community plugin needs its permissions confirmed in the manager window
                        if manager_run(&["--set", &e.folder.clone(), if e.enabled { "off" } else { "on" }]) == Some(2) {
                            manager_run(&[]);
                        }
                    } else {
                        let _ = crate::install::set_enabled(&root, &e.folder, !e.enabled);
                    }
                }
            }
            Kind::MRemove(i) if self.confirm == Some(i) => {
                if let Some(e) = self.installed.get(i) {
                    if e.managed {
                        manager_run(&["--remove", &e.folder.clone()]);
                    } else {
                        let _ = crate::install::remove(&root, &e.folder);
                    }
                }
                self.confirm = None;
            }
            Kind::MRemove(i) => {
                self.confirm = Some(i);
                return;
            }
            _ => {}
        }
        self.load_extensions();
    }

    fn load_extensions(&mut self) {
        let root = oxelis_ipc::config::dir().join("plugins");
        let on = self.extensions;
        self.theme = if on { crate::theme::Theme::load(&root) } else { Default::default() };
        let pages = if on { crate::pages::load(&root) } else { Vec::new() };
        let installed = if on { crate::install::list(&root) } else { Vec::new() };
        // Folder order can change while a UIA client holds a plugin button or page.
        self.confirm = None;
        let pages_changed = self.pages != pages;
        if let Ok(mut state) = self.acc.lock() {
            state.invalidate(|kind| match kind {
                Kind::MOpen(i) | Kind::MToggle(i) | Kind::MRemove(i) => {
                    self.installed.get(i).zip(installed.get(i)).is_none_or(|(old, new)| {
                        old.folder != new.folder || old.managed != new.managed
                    })
                }
                Kind::Nav(i) if i >= BUILTINS => self.pages.get(i - BUILTINS) != pages.get(i - BUILTINS),
                Kind::PToggle(_) | Kind::PChoice(..) | Kind::PButton(_) => pages_changed,
                _ => false,
            });
        }
        self.pages = pages;
        self.installed = installed;
        if self.nav >= BUILTINS + self.pages.len() {
            self.nav = GENERAL;
        }
    }

    fn toggle_autostart(&mut self, hwnd: HWND) {
        let want = !self.autostart;
        let _ = oxelis_ipc::config::set("autostart", if want { "1" } else { "0" });
        self.autostart = want;
        self.ask_daemon(hwnd);
    }

    /// Tells the daemon to read the settings again, and checks the outcome a moment later.
    fn ask_daemon(&mut self, hwnd: HWND) {
        let ok = unsafe {
            let d = FindWindowW(wide(DAEMON_CLASS).as_ptr(), null());
            !d.is_null() && PostMessageW(d, WM_RELOAD, 0, 0) != 0
        };
        if !ok && self.asked.is_some() {
            self.status = Some((tr("set.hotkey.off"), true));
        }
        unsafe {
            SetTimer(hwnd, TIMER_CHECK, 400, None);
        }
    }

    /// The daemon has had time to act: show what really happened.
    fn verify(&mut self) {
        self.autostart = autostart_enabled();
        self.active_triggers = active_triggers();
        let active = active_hotkey();
        if let Some(asked) = self.asked.take() {
            match active {
                Some(a) if a == asked => {
                    self.hotkey = a;
                    self.status = Some((tr("set.hotkey.ok"), false));
                }
                Some(a) => {
                    self.status = Some((oxelis_i18n::tf("set.hotkey.taken", &[&show_hotkey(&a)]), true));
                    self.hotkey = a;
                }
                None => {} // the daemon is not running: the message from `ask_daemon` stays
            }
        }
    }

    /// A key pressed while the chip waits for a new hotkey. Returns true when it was used.
    fn record(&mut self, hwnd: HWND, vk: u32) -> bool {
        if matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5) {
            return true; // a modifier on its own: wait for the key
        }
        if vk == VK_ESCAPE as u32 {
            self.recording = false;
            return true;
        }
        let Some(key) = key_name(vk) else { return true };
        let down = |k: u16| unsafe { GetKeyState(k as i32) } < 0;
        let (ctrl, alt, shift, win) = (down(VK_CONTROL), down(VK_MENU), down(VK_SHIFT), down(VK_LWIN) || down(VK_RWIN));
        if alt {
            self.status = Some((tr("set.hotkey.alt"), true));
            self.recording = false;
            return true;
        }
        let alone_ok = (key.starts_with('f') && key.len() > 1) || matches!(key.as_str(), "printscreen" | "pause" | "scrolllock");
        if !(ctrl || shift || win) && !alone_ok {
            self.status = Some((tr("set.hotkey.mod"), true));
            self.recording = false;
            return true;
        }
        let mut spec = String::new();
        for (on, name) in [(ctrl, "ctrl"), (shift, "shift"), (win, "win")] {
            if on {
                spec.push_str(name);
                spec.push('+');
            }
        }
        spec.push_str(&key);
        self.recording = false;
        self.status = None;
        let _ = oxelis_ipc::config::set("hotkey", &spec);
        self.asked = Some(spec);
        self.ask_daemon(hwnd);
        true
    }
}

/// The key names the daemon's hotkey grammar knows.
fn key_name(vk: u32) -> Option<String> {
    Some(match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_ascii_lowercase().to_string(),
        0x70..=0x87 => format!("f{}", vk - 0x6F),
        0x2C => "printscreen".into(),
        0x13 => "pause".into(),
        0x91 => "scrolllock".into(),
        0x20 => "space".into(),
        _ => return None,
    })
}

/// "ctrl+shift+a" as "Ctrl + Shift + A".
fn show_hotkey(spec: &str) -> String {
    spec.split('+')
        .map(|p| match p {
            "printscreen" => "PrintScreen".to_string(),
            "scrolllock" => "ScrollLock".to_string(),
            _ => {
                let mut cs = p.chars();
                cs.next().map(|f| f.to_uppercase().collect::<String>() + cs.as_str()).unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

fn active_triggers() -> Option<(bool, usize)> {
    if unsafe { FindWindowW(wide(DAEMON_CLASS).as_ptr(), null()) }.is_null() { return None; }
    let text = std::fs::read_to_string(oxelis_ipc::config::dir().join("capture-active.txt")).ok()?;
    let (f1, side) = text.split_once(' ')?;
    Some((f1 == "1", side.parse().ok()?))
}

/// The hotkey the daemon really holds (it writes it after every registration); None when it is not running.
fn active_hotkey() -> Option<String> {
    let alive = unsafe { !FindWindowW(wide(DAEMON_CLASS).as_ptr(), null()).is_null() };
    if !alive {
        return None;
    }
    std::fs::read_to_string(oxelis_ipc::config::dir().join("hotkey-active.txt")).ok().map(|s| s.trim().to_string())
}

/// Whether the Run key holds Oxelis (the daemon is the only writer of that key).
fn autostart_enabled() -> bool {
    unsafe {
        let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let val = wide("Oxelis");
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), val.as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), null_mut()) == 0
    }
}

fn system_dark() -> bool {
    unsafe {
        let key: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0".encode_utf16().collect();
        let val: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();
        let mut data: u32 = 1;
        let mut len = 4u32;
        let r = RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), val.as_ptr(), RRF_RT_REG_DWORD, null_mut(), &mut data as *mut _ as *mut _, &mut len);
        r == 0 && data == 0
    }
}

fn appearance_dark(appearance: usize) -> bool {
    match appearance {
        1 => false,
        2 => true,
        _ => system_dark(),
    }
}

fn navigation_collapsed_from(value: Option<&str>) -> bool {
    value != Some("0")
}

/// Keeps the standard title bar in the same light/dark mode as the custom-painted client area.
fn apply_titlebar(hwnd: HWND, dark: bool) {
    let value: u32 = dark as u32;
    unsafe {
        if DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, &value as *const _ as *const _, size_of::<u32>() as u32) != 0 {
            let _ = DwmSetWindowAttribute(hwnd, 19, &value as *const _ as *const _, size_of::<u32>() as u32);
        }
    }
}


fn with_app(f: impl FnOnce(&mut App)) {
    with_app_ret(f);
}

fn with_app_ret<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

unsafe fn redraw(hwnd: HWND) {
    InvalidateRect(hwnd, null(), 0);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_GETMINMAXINFO => {
            let limits = &mut *(lp as *mut MINMAXINFO);
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            limits.ptMinTrackSize = POINT { x: 640 * dpi / 96, y: 430 * dpi / 96 };
            0
        }
        WM_DPICHANGED => {
            let proposed = &*(lp as *const RECT);
            with_app(|app| app.scale = (wp & 0xffff) as f32 / 96.0);
            SetWindowPos(hwnd, null_mut(), proposed.left, proposed.top, proposed.right - proposed.left, proposed.bottom - proposed.top, SWP_NOZORDER | SWP_NOACTIVATE);
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            with_app(|app| {
                let visible = app.nav == MONITOR && IsIconic(hwnd) == 0;
                if visible != app.monitor.active {
                    if visible {
                        app.monitor.sample();
                        app.monitor.active = SetTimer(hwnd, TIMER_MONITOR, 1000, None) != 0;
                    } else {
                        KillTimer(hwnd, TIMER_MONITOR);
                        app.monitor = monitor::Monitor::default();
                    }
                }
                app.render();
                app.fonts.flush(&mut app.pm);
                if app.draw_tip() {
                    app.fonts.flush(&mut app.pm);
                }
                app.present(hdc);
                #[cfg(feature = "dump")]
                if let Some(path) = std::env::args().skip_while(|a| a != "--png").nth(1) {
                    let _ = app.pm.save_png(path);
                }
            });
            EndPaint(hwnd, &ps);
            0
        }
        WM_SIZE => {
            with_app(|app| {
                if wp == SIZE_MINIMIZED as usize {
                    KillTimer(hwnd, TIMER_MONITOR);
                    app.monitor = monitor::Monitor::default();
                    return;
                }
                let (w, h) = ((lp & 0xFFFF) as u32, ((lp >> 16) & 0xFFFF) as u32);
                if let Some(pm) = Pixmap::new(w, h) {
                    app.pm = pm;
                }
            });
            redraw(hwnd);
            0
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN => {
            let (mx, my) = ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32);
            with_app(|app| {
                let hit = app.hits.iter().find(|(x, y, w, h, _)| mx >= *x && mx < x + w && my >= *y && my < y + h).map(|h| h.4);
                let detail = detail_at(&app.details, (mx, my));
                let mut changed = hit != app.hover || detail != app.detail;
                app.hover = hit;
                app.detail = detail;
                if msg == WM_MOUSEMOVE {
                    if let Some(drag) = &mut app.tool_drag {
                        let moved = (mx - drag.x).abs().max((my - drag.y).abs()) > 4.0 * app.scale;
                        changed |= moved && !drag.moved;
                        drag.moved |= moved;
                    }
                    app.pointer = Some((mx, my));
                    if !app.mouse_tracked {
                        let mut track = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        app.mouse_tracked = unsafe { TrackMouseEvent(&mut track) != 0 };
                    }
                }
                unsafe {
                    SetCursor(LoadCursorW(null_mut(), if hit.is_some() { IDC_HAND } else { IDC_ARROW }));
                }
                if msg == WM_LBUTTONDOWN {
                    if let Some(Kind::Tool(id)) = hit {
                        app.tool_drag = Some(capture_page::Drag { id, x: mx, y: my, moved: false });
                        SetCapture(hwnd);
                    } else {
                        app.activate(hwnd, hit);
                    }
                    // a click on page text selects it, to copy it with Ctrl+C
                    app.sel = app.texts.iter().find(|(x, y, w, h, _)| mx >= *x && mx < x + w && my >= *y && my < y + h).map(|t| t.4.clone());
                    changed = true;
                }
                if changed {
                    unsafe { redraw(hwnd) };
                }
            });
            0
        }
        WM_LBUTTONUP => {
            let (mx, my) = ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32);
            if with_app_ret(|app| app.drop_tool(mx, my)).unwrap_or(false) {
                ReleaseCapture();
                redraw(hwnd);
            }
            0
        }
        WM_CAPTURECHANGED => {
            with_app(|app| app.tool_drag = None);
            redraw(hwnd);
            0
        }
        WM_MOUSELEAVE => {
            with_app(|app| {
                app.mouse_tracked = false;
                app.pointer = None;
                app.detail = None;
                app.hover = None;
            });
            redraw(hwnd);
            0
        }
        WM_MOUSEWHEEL => {
            let notches = (wp >> 16) as i16 as f32 / 120.0;
            with_app(|app| app.scroll -= notches * 56.0 * app.scale);
            redraw(hwnd);
            0
        }
        WM_GETOBJECT => {
            if lp as i32 == -25 {
                if let Some(st) = with_app_ret(|app| app.acc.clone()) {
                    use windows::Win32::Foundation as wf;
                    let h = wf::HWND(hwnd as _);
                    let prov = acc::root(h, st);
                    return windows::Win32::UI::Accessibility::UiaReturnRawElementProvider(h, wf::WPARAM(wp), wf::LPARAM(lp), &prov).0;
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        acc::WM_ACC => {
            // A posted action may arrive before WM_PAINT following a page or plugin change.
            UpdateWindow(hwnd);
            with_app(|app| {
                let hit = app.acc.lock().ok().and_then(|st| st.action(wp));
                if let Some(kind) = hit {
                    app.activate(hwnd, Some(kind));
                    redraw(hwnd);
                }
            });
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let used = with_app_ret(|app| {
                if !app.recording && wp == b'B' as usize && GetKeyState(VK_CONTROL as i32) < 0 {
                    if lp & (1 << 30) == 0 {
                        app.activate(hwnd, Some(Kind::NavToggle));
                        redraw(hwnd);
                    }
                    return true;
                }
                if GetKeyState(VK_CONTROL as i32) < 0 && matches!(wp as u8, b'C' | b'A') {
                    if wp as u8 == b'A' {
                        app.all = true;
                    } else {
                        app.copy(hwnd);
                    }
                    unsafe { redraw(hwnd) };
                    return true;
                }
                let used = app.recording && app.record(hwnd, wp as u32);
                unsafe { redraw(hwnd) };
                used
            })
            .unwrap_or(false);
            if !used && wp as u32 == VK_ESCAPE as u32 {
                DestroyWindow(hwnd);
            }
            if used {
                return 0; // no system beep for Alt+key while recording
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_KILLFOCUS => {
            with_app(|app| app.recording = false);
            redraw(hwnd);
            0
        }
        WM_TIMER if wp == TIMER_MONITOR => {
            with_app(|app| {
                if app.nav == MONITOR && app.monitor.active {
                    app.monitor.sample();
                    redraw(hwnd);
                }
            });
            0
        }
        WM_TIMER if wp == TIMER_CHECK => {
            KillTimer(hwnd, TIMER_CHECK);
            with_app(|app| app.verify());
            redraw(hwnd);
            0
        }
        WM_SETTINGCHANGE => {
            // The system light/dark choice may have changed; a manual appearance stays put.
            with_app(|app| {
                if app.appearance == 0 {
                    app.dark = system_dark();
                    apply_titlebar(hwnd, app.dark);
                }
            });
            redraw(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_DROPFILES => {
            // a package dropped on the window installs like one chosen with the button
            use windows_sys::Win32::UI::Shell::{DragFinish, DragQueryFileW};
            let drop = wp as isize as *mut core::ffi::c_void;
            let mut buf = [0u16; 520];
            let n = DragQueryFileW(drop, 0, buf.as_mut_ptr(), buf.len() as u32) as usize;
            DragFinish(drop);
            let file = std::path::PathBuf::from(<std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&buf[..n.min(buf.len())]));
            with_app(|app| {
                app.nav = PLUGINS;
                if app.extensions {
                    app.install_from(&file);
                } else {
                    app.ext_status = Some((tr("set.ext.dropoff"), true));
                }
            });
            redraw(hwnd);
            0
        }
        WM_INSTALLED => {
            with_app(|app| app.load_extensions());
            redraw(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub fn run() {
    unsafe {
        let saved_lang = oxelis_ipc::config::get("language");
        let saved_appearance = oxelis_ipc::config::get("appearance");
        oxelis_i18n::init(&saved_lang.clone().unwrap_or_else(oxelis_i18n::system_language));
        let open = FindWindowW(wide(CLASS).as_ptr(), null());
        // `--install <file>`: the plugin manager hands over a verified package; no window of ours
        let args: Vec<String> = std::env::args().collect();
        if let Some(i) = args.iter().position(|a| a == "--install") {
            let code = match args.get(i + 1).map(|f| install_file(std::path::Path::new(f))) {
                Some(Ok(_)) => 0,
                _ => 1,
            };
            if !open.is_null() {
                PostMessageW(open, WM_INSTALLED, 0, 0);
            }
            std::process::exit(code);
        }
        // a second launch only brings the open window forward
        if !open.is_null() {
            if IsIconic(open) != 0 {
                ShowWindow(open, SW_RESTORE);
            }
            SetForegroundWindow(open);
            return;
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hi = GetModuleHandleW(null());
        let class = wide(CLASS);
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hi, lpszClassName: class.as_ptr(), hIcon: LoadIconW(hi, 1 as *const u16), hCursor: LoadCursorW(null_mut(), IDC_ARROW), ..zeroed() };
        RegisterClassW(&wc);
        let style = WS_OVERLAPPEDWINDOW;
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide(&tr("set.title")).as_ptr(), style, CW_USEDEFAULT, CW_USEDEFAULT, 900, 620, null_mut(), null_mut(), hi, null());
        windows_sys::Win32::UI::Shell::DragAcceptFiles(hwnd, 1);
        let dpi = GetDpiForWindow(hwnd).max(96);
        let scale = dpi as f32 / 96.0;
        let mut rc = RECT { left: 0, top: 0, right: (984.0 * scale) as i32, bottom: (622.0 * scale) as i32 };
        AdjustWindowRectExForDpi(&mut rc, style, 0, 0, dpi);
        let mut screen: MONITORINFO = zeroed();
        screen.cbSize = size_of::<MONITORINFO>() as u32;
        let (mut width, mut height) = (rc.right - rc.left, rc.bottom - rc.top);
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut screen) != 0 {
            let work = screen.rcWork;
            width = width.min(work.right - work.left);
            height = height.min(work.bottom - work.top);
            let x = work.left + (work.right - work.left - width) / 2;
            let y = work.top + (work.bottom - work.top - height) / 2;
            SetWindowPos(hwnd, null_mut(), x, y, width, height, SWP_NOZORDER);
        } else {
            SetWindowPos(hwnd, null_mut(), 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER);
        }
        GetClientRect(hwnd, &mut rc);
        let lang = LANGS.iter().position(|l| *l == saved_lang.as_deref().unwrap_or("")).unwrap_or(0);
        let appearance = APPEARANCES.iter().position(|a| *a == saved_appearance.as_deref().unwrap_or("")).unwrap_or(0);
        let dark = appearance_dark(appearance);
        let navigation_collapsed = navigation_collapsed_from(oxelis_ipc::config::get("nav_collapsed").as_deref());
        apply_titlebar(hwnd, dark);
        let hotkey = active_hotkey().filter(|h| !h.is_empty()).or_else(|| oxelis_ipc::config::get("hotkey")).unwrap_or_else(|| DEFAULT_HOTKEY.to_string());
        let ocr = oxelis_ipc::config::get("ocr_lang").filter(|l| !l.is_empty()).unwrap_or_else(|| "auto".into());
        let mut ocr_tags = vec!["auto".to_string(), "profile".to_string()];
        ocr_tags.extend(installed_ocr());
        let app = App {
            monitor: monitor::Monitor::default(),
            show_rail: true,
            theme: Default::default(),
            pages: Vec::new(),
            extensions: oxelis_ipc::config::extensions_enabled(),
            tab: 0,
            installed: Vec::new(),
            confirm: None,
            ext_status: None,
            scale,
            dark,
            appearance,
            navigation_collapsed,
            pm: Pixmap::new((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32).unwrap(),
            bgra: vec![],
            fonts: Fonts::load(),
            nav: MONITOR,
            autostart: autostart_enabled(),
            prefs: Preferences::load(),
            tool_drag: None,
            capture_status: None,
            capture_f1: oxelis_ipc::config::capture_f1(),
            capture_mouse: oxelis_ipc::config::capture_mouse(),
            active_triggers: active_triggers(),
            lang,
            ocr: ocr.clone(),
            ocr_tags: ocr_tags,
            hotkey,
            recording: false,
            status: None,
            asked: None,
            acc: Default::default(),
            hover: None,
            hits: vec![],
            pointer: None,
            detail: None,
            details: vec![],
            tip: None,
            mouse_tracked: false,
            texts: vec![],
            sel: None,
            all: false,
            scroll: 0.0,
            max_scroll: 0.0,
            scroll_nav: 0,
        };
        let mut app = app;
        app.load_extensions();
        APP.with(|a| *a.borrow_mut() = Some(app));
        ShowWindow(hwnd, SW_SHOW);
        if std::env::args().any(|a| a == "--bench") {
            // paint once, then print what the page costs
            UpdateWindow(hwnd);
            let (p, ws) = monitor::memory(GetCurrentProcess()).unwrap_or_default();
            println!("settings window: private {p:.1} MB, working set {ws:.1} MB");
            return;
        }
        let mut m: MSG = zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_choice_is_the_default_for_appearance_and_language() {
        assert_eq!(APPEARANCES[0], "");
        assert_eq!(LANGS[0], "");
    }

    #[test]
    fn manual_appearance_overrides_the_system() {
        assert!(!appearance_dark(1));
        assert!(appearance_dark(2));
    }

    #[test]
    fn the_nav_starts_collapsed_and_remembers_expansion() {
        assert!(navigation_collapsed_from(None));
        assert!(navigation_collapsed_from(Some("1")));
        assert!(!navigation_collapsed_from(Some("0")));
    }
}
