use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use crate::acc;
use taffy::prelude::*;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Rect as SRect, Transform};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::DirectWrite::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::ProcessStatus::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "OxelisSettingsWindow";
const DAEMON_CLASS: &str = "OxelisDaemonWindow";
/// Same value as the daemon's `WM_RELOAD`: "read the settings file again".
const WM_RELOAD: u32 = WM_APP + 5;
/// Posted to an open window by `--install`: the extensions folder changed.
const WM_INSTALLED: u32 = WM_APP + 6;
/// The plugin manager of the ecosystem, looked up next to this program. The only things the two
/// programs agree on: this window starts it without arguments, and it hands a verified package
/// back with `oxelis-settings.exe --install <file>` (docs/design.md, "Extension manager").
const MANAGER_EXE: &str = "oxelis-plugins.exe";
const MANAGER_URL: &str = "https://github.com/noctide/Oxelis-meadow";
/// The official extensions of Oxelis-meadow, shown before anything is installed.
const OFFICIAL: [&str; 9] = ["language-zh-tw", "mcp-server", "selection-stats", "text-tools", "theme-amber", "translate-deepl", "translate-mtran", "translate-mymemory", "translate-openai"];
/// Posted by the thread that waits for the manager: wparam = index in `OFFICIAL`, lparam = exit code.
const WM_GOT: u32 = WM_APP + 7;
const TIMER_CHECK: usize = 2;
const DEFAULT_HOTKEY: &str = "ctrl+shift+y";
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
    let worker = exe.with_file_name("oxelis-worker.exe");
    let file = std::env::temp_dir().join(format!("oxelis-ocr-langs-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let ok = launch(&worker, &["--list-ocr".to_string(), file.to_string_lossy().into_owned()], &std::env::temp_dir(), Vec::new(), true) == Some(0);
    let text = if ok { std::fs::read_to_string(&file).unwrap_or_default() } else { String::new() };
    let _ = std::fs::remove_file(&file);
    text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).take(12).collect()
}
const LANGS: [&str; 3] = ["", "zh-CN", "en"];

fn tr(key: &str) -> String {
    oxelis_i18n::t(key)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Nav(usize),
    Toggle,
    Seg(usize),
    /// An OCR language (index into `App::ocr_tags`).
    Ocr(usize),
    Card,
    /// `tone`: 0 normal, 1 secondary, 2 warning
    Text { size: f32, bold: bool, tone: u8 },
    Chip,
    Side,
    /// A switch, a choice (item, option) and a button of a plugin page (item index).
    /// The master switch of extensions.
    ExtToggle,
    /// Extension manager: switch of an installed extension, its removal, the install button.
    MToggle(usize),
    MRemove(usize),
    MInstall,
    MBrowse,
    /// the page of a manager plugin (settings, description) in the manager, by index in `installed`
    MOpen(usize),
    /// tab of the extensions page: installed, official, community
    Tab(usize),
    /// get the official extension of that index in `OFFICIAL`
    MGet(usize),
    PToggle(usize),
    PChoice(usize, usize),
    PButton(usize),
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

fn palette(dark: bool) -> Pal {
    if dark {
        Pal { bg: c(0x20, 0x20, 0x20), side: c(0x1A, 0x1A, 0x1A), card: c(0x2B, 0x2B, 0x2B), border: c(0x3A, 0x3A, 0x3A), text: c(0xF5, 0xF5, 0xF5), sec: c(0xA6, 0xA6, 0xA6), accent: c(0x4C, 0xC2, 0xFF), on_accent: c(0, 0, 0), hover: c(0x33, 0x33, 0x33), off: c(0x8A, 0x8A, 0x8A), warn: c(0xFF, 0x99, 0xA4) }
    } else {
        Pal { bg: c(0xF3, 0xF3, 0xF3), side: c(0xEA, 0xEA, 0xEA), card: c(0xFF, 0xFF, 0xFF), border: c(0xE2, 0xE2, 0xE2), text: c(0x1B, 0x1B, 0x1B), sec: c(0x60, 0x60, 0x60), accent: c(0x0F, 0x6C, 0xBD), on_accent: c(0xFF, 0xFF, 0xFF), hover: c(0xDD, 0xDD, 0xDD), off: c(0x6B, 0x6B, 0x6B), warn: c(0xC4, 0x2B, 0x1C) }
    }
}

/// Text through DirectWrite: the system font collection is shared by all processes, so nothing of
/// the font is parsed or copied into this one. Glyphs are placed one by one (no shaping: enough for
/// Latin and CJK UI text) and drawn by an `IDWriteBitmapRenderTarget` onto a copy of the pixmap.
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
    theme: crate::theme::Theme,
    pages: Vec<crate::pages::Page>,
    scale: f32,
    dark: bool,
    pm: Pixmap,
    bgra: Vec<u8>,
    fonts: Fonts,
    nav: usize,
    autostart: bool,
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

fn style(f: impl FnOnce(&mut Style)) -> Style {
    let mut x = Style::DEFAULT;
    f(&mut x);
    x
}

type Kinds = HashMap<NodeId, (Kind, String)>;

struct B<'a> {
    t: TaffyTree<()>,
    kinds: Kinds,
    s: f32,
    _p: std::marker::PhantomData<&'a ()>,
}

impl<'a> B<'a> {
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
    fn row(&mut self, left: Vec<NodeId>, right: NodeId) -> NodeId {
        let lab = self.t.new_with_children(style(|x| { x.flex_direction = FlexDirection::Column; x.flex_grow = 1.0; x.gap = Size { width: LengthPercentage::Length(0.0), height: self.pad(2.0) }; }), &left).unwrap();
        let p = |v| self.pad(v);
        self.t.new_with_children(style(|x| {
            x.align_items = Some(AlignItems::Center);
            x.padding = Rect { left: p(18.0), right: p(18.0), top: p(14.0), bottom: p(14.0) };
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
    fn render(&mut self) {
        let (w, h) = (self.pm.width() as f32, self.pm.height() as f32);
        let mut p = palette(self.dark);
        let th = &self.theme;
        for (name, slot) in [("bg", &mut p.bg), ("side", &mut p.side), ("card", &mut p.card), ("border", &mut p.border), ("text", &mut p.text), ("sec", &mut p.sec), ("accent", &mut p.accent), ("on_accent", &mut p.on_accent), ("hover", &mut p.hover), ("off", &mut p.off), ("warn", &mut p.warn)] {
            if let Some((r, g, b)) = th.color(self.dark, name) {
                *slot = c(r, g, b);
            }
        }
        let (side_w, nav_h, radius, pad_x, gap) = (th.measure("side_width"), th.measure("nav_height"), th.measure("radius"), th.measure("content_pad"), th.measure("gap"));
        let side_right = th.side_right;
        let s = self.scale;
        let mut b = B { t: TaffyTree::new(), kinds: HashMap::new(), s, _p: std::marker::PhantomData };
        let pd = |v: f32| LengthPercentage::Length(v * s);

        let mut nav_names = vec![tr("set.nav.general"), tr("set.nav.hotkey"), tr("set.nav.about"), tr("set.nav.ext")];
        nav_names.extend(self.pages.iter().map(|pg| pg.title.clone()));
        let mut nav_items = vec![b.text(15.0, true, false, "Oxelis")];
        for (i, n) in nav_names.iter().enumerate() {
            nav_items.push(b.leaf(None, nav_h, Kind::Nav(i), n));
        }
        let side = b.t.new_with_children(style(|x| {
            x.flex_direction = FlexDirection::Column;
            x.size = Size { width: Dimension::Length(side_w * s), height: Dimension::Auto };
            x.padding = Rect { left: pd(12.0), right: pd(12.0), top: pd(20.0), bottom: pd(12.0) };
            x.gap = Size { width: LengthPercentage::Length(0.0), height: pd(4.0) };
            x.flex_shrink = 0.0;
        }), &nav_items).unwrap();
        b.kinds.insert(side, (Kind::Side, String::new()));

        let mut col = vec![b.text(26.0, true, false, &nav_names[self.nav])];
        match self.nav {
            0 => {
                col.push(b.text(13.0, true, true, &tr("set.head.startup")));
                let t1 = b.text(14.0, false, false, &tr("set.autostart"));
                let t2 = b.text(12.0, false, true, &tr("set.autostart.d"));
                let sw = b.leaf(Some(44.0), 22.0, Kind::Toggle, "");
                let r = b.row(vec![t1, t2], sw);
                col.push(b.card(vec![r]));
                col.push(b.text(13.0, true, true, &tr("set.head.language")));
                let names = [tr("set.lang.auto"), "简体中文".to_string(), "English".to_string()];
                let segs: Vec<NodeId> = names.iter().enumerate().map(|(i, n)| b.leaf(Some(96.0), 32.0, Kind::Seg(i), n)).collect();
                let segrow = b.t.new_with_children(style(|x| x.gap = Size { width: pd(4.0), height: LengthPercentage::Length(0.0) }), &segs).unwrap();
                let t1 = b.text(14.0, false, false, &tr("set.lang"));
                let t2 = b.text(12.0, false, true, &tr("set.lang.d"));
                let r = b.row(vec![t1, t2], segrow);
                col.push(b.card(vec![r]));
                col.push(b.text(13.0, true, true, &tr("set.head.ocr")));
                let names: Vec<String> = self.ocr_tags.iter().map(|t| match t.as_str() {
                    "auto" => tr("set.ocr.auto"),
                    "profile" => tr("set.ocr.profile"),
                    t => ocr_name(t),
                }).collect();
                let segs: Vec<NodeId> = names.iter().enumerate().map(|(i, n)| b.leaf(Some(92.0), 32.0, Kind::Ocr(i), n)).collect();
                let segrow = b.t.new_with_children(style(|x| {
                    x.flex_wrap = FlexWrap::Wrap;
                    x.gap = Size { width: pd(6.0), height: pd(6.0) };
                }), &segs).unwrap();
                let t1 = b.text(14.0, false, false, &tr("set.ocr"));
                let t2 = b.text(12.0, false, true, &tr("set.ocr.d"));
                let inner = b.t.new_with_children(style(|x| {
                    x.flex_direction = FlexDirection::Column;
                    x.padding = Rect { left: pd(18.0), right: pd(18.0), top: pd(14.0), bottom: pd(16.0) };
                    x.gap = Size { width: LengthPercentage::Length(0.0), height: pd(8.0) };
                }), &[t1, t2, segrow]).unwrap();
                col.push(b.card(vec![inner]));
            }
            1 => {
                col.push(b.text(13.0, true, true, &tr("set.head.hotkey")));
                let t1 = b.text(14.0, false, false, &tr("set.hotkey"));
                let t2 = b.text(12.0, false, true, &tr("set.hotkey.d"));
                let label = if self.recording { tr("set.hotkey.press") } else { show_hotkey(&self.hotkey) };
                let chip = b.leaf(Some(150.0), 30.0, Kind::Chip, &label);
                let r = b.row(vec![t1, t2], chip);
                col.push(b.card(vec![r]));
                if let Some((msg, warn)) = &self.status {
                    col.push(b.text(12.0, false, !*warn, msg));
                    if *warn {
                        if let Some((Kind::Text { tone, .. }, _)) = b.kinds.get_mut(col.last().unwrap()) {
                            *tone = 2;
                        }
                    }
                }
            }
            3 => {
                let t1 = b.text(14.0, false, false, &tr("set.ext"));
                let t2 = b.text(12.0, false, true, &tr("set.ext.d"));
                let sw = b.leaf(Some(44.0), 22.0, Kind::ExtToggle, "");
                let r = b.row(vec![t1, t2], sw);
                col.push(b.card(vec![r]));
                if self.extensions {
                    col.push(b.text(13.0, true, true, &tr("set.ext.install")));
                    let t1 = b.text(12.0, false, true, &tr("set.ext.install.d"));
                    let btn = b.leaf(Some(120.0), 32.0, Kind::MInstall, &tr("set.ext.pick"));
                    let r = b.row(vec![t1], btn);
                    col.push(b.card(vec![r]));
                    let t1 = b.text(12.0, false, true, &tr("set.ext.browse.d"));
                    let btn = b.leaf(Some(120.0), 32.0, Kind::MBrowse, &tr("set.ext.browse"));
                    let r = b.row(vec![t1], btn);
                    col.push(b.card(vec![r]));
                    if let Some((msg, warn)) = &self.ext_status {
                        col.push(b.text(12.0, false, !*warn, msg));
                        if *warn {
                            if let Some((Kind::Text { tone, .. }, _)) = b.kinds.get_mut(col.last().unwrap()) {
                                *tone = 2;
                            }
                        }
                    }
                    let tabs: Vec<NodeId> = ["set.tab.installed", "set.tab.official", "set.tab.community"].iter().enumerate().map(|(i, k)| b.leaf(Some(100.0), 32.0, Kind::Tab(i), &tr(k))).collect();
                    col.push(b.t.new_with_children(style(|x| x.gap = Size { width: pd(8.0), height: LengthPercentage::Length(0.0) }), &tabs).unwrap());
                    if self.tab == 1 {
                    // the official extensions are always listed; getting one is the manager's job
                    col.push(b.text(13.0, true, true, &tr("set.head.official")));
                    let plugins = oxelis_ipc::config::dir().join("plugins");
                    for (oi, id) in OFFICIAL.iter().enumerate() {
                        let mut left = vec![b.text(14.0, false, false, &tr(&format!("off.{id}")))];
                        for line in tr(&format!("off.{id}.d")).split('|') {
                            left.push(b.text(12.0, false, true, line));
                        }
                        let right = if plugins.join("official").join(id).is_dir() || plugins.join(id).is_dir() {
                            b.leaf(Some(96.0), 30.0, Kind::MGet(oi), &tr("set.ext.have"))
                        } else {
                            b.leaf(Some(96.0), 30.0, Kind::MGet(oi), &tr("set.ext.get"))
                        };
                        let r = b.row(left, right);
                        col.push(b.card(vec![r]));
                    }
                    } else {
                        let mut any = false;
                        for (i, e) in self.installed.iter().enumerate().filter(|(_, e)| self.tab == 0 || e.community) {
                            any = true;
                            // an official plugin is named and described in the language of the window
                            let (mut title, mut sub) = (e.title.clone(), if e.about.is_empty() { e.folder.clone() } else { e.about.clone() });
                            let key = format!("off.{}", e.folder);
                            if OFFICIAL.contains(&e.folder.as_str()) {
                                title = tr(&key);
                                sub = tr(&format!("{key}.d")).split('|').next().unwrap_or("").to_string();
                            }
                            if !e.meta.is_empty() {
                                title = format!("{title}   {}", e.meta);
                            }
                            let (t1, t2) = (b.text(14.0, false, false, &title), b.text(12.0, false, true, &sub));
                            let sw = b.leaf(Some(44.0), 22.0, Kind::MToggle(i), &e.title);
                            let rm = b.leaf(Some(96.0), 30.0, Kind::MRemove(i), &tr(if self.confirm == Some(i) { "set.ext.sure" } else { "set.ext.remove" }));
                            let kids = if e.managed { vec![b.leaf(Some(80.0), 30.0, Kind::MOpen(i), &tr("set.ext.settings")), sw, rm] } else { vec![sw, rm] };
                            let right = b.t.new_with_children(style(|x| {
                                x.align_items = Some(AlignItems::Center);
                                x.gap = Size { width: pd(12.0), height: LengthPercentage::Length(0.0) };
                            }), &kids).unwrap();
                            let r = b.row(vec![t1, t2], right);
                            col.push(b.card(vec![r]));
                        }
                        if !any {
                            col.push(b.text(14.0, false, true, &tr("set.ext.none")));
                        }
                    }
                }
            }
            n if n >= 4 && self.pages.get(n - 4).is_some() => {
                use crate::pages::Item;
                let page = &self.pages[n - 4];
                for (ii, item) in page.items.iter().enumerate() {
                    match item {
                        Item::Head(h) => col.push(b.text(13.0, true, true, h)),
                        Item::Text(t) => col.push(b.text(14.0, false, false, t)),
                        Item::Toggle { label, desc, .. } => {
                            let (t1, t2) = (b.text(14.0, false, false, label), b.text(12.0, false, true, desc));
                            let sw = b.leaf(Some(44.0), 22.0, Kind::PToggle(ii), label);
                            let r = b.row(vec![t1, t2], sw);
                            col.push(b.card(vec![r]));
                        }
                        Item::Choice { label, desc, options, .. } => {
                            let segs: Vec<NodeId> = options.iter().enumerate().map(|(oi, o)| b.leaf(Some(80.0), 32.0, Kind::PChoice(ii, oi), o)).collect();
                            let segrow = b.t.new_with_children(style(|x| x.gap = Size { width: pd(4.0), height: LengthPercentage::Length(0.0) }), &segs).unwrap();
                            let (t1, t2) = (b.text(14.0, false, false, label), b.text(12.0, false, true, desc));
                            let r = b.row(vec![t1, t2], segrow);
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
                col.push(b.text(14.0, false, false, &tr("set.about.d")));
                col.push(b.text(12.0, false, true, &oxelis_i18n::tf("set.about.ver", &[&env!("CARGO_PKG_VERSION")])));
                col.push(b.text(12.0, false, true, &tr("set.about.local")));
            }
        }

        let content = b.t.new_with_children(style(|x| {
            x.flex_direction = FlexDirection::Column;
            x.flex_grow = 1.0;
            x.align_self = Some(AlignSelf::Start); // as tall as the page, which then scrolls
            x.padding = Rect { left: pd(pad_x), right: pd(pad_x), top: pd(24.0), bottom: pd(24.0) };
            x.gap = Size { width: LengthPercentage::Length(0.0), height: pd(gap) };
        }), &col).unwrap();
        let root = b.t.new_with_children(style(|x| x.size = Size { width: Dimension::Length(w), height: Dimension::Length(h) }), &(if side_right { [content, side] } else { [side, content] })).unwrap();
        b.t.compute_layout(root, Size { width: AvailableSpace::Definite(w), height: AvailableSpace::Definite(h) }).unwrap();
        let page_h = b.t.layout(content).unwrap().size.height;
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
            order.push((n, x, y, l.size.width, l.size.height));
            for ch in t.children(n).unwrap().into_iter().rev() {
                stack.push((ch, x, y));
            }
        }
        // backgrounds first
        for &(n, x, y, ww, hh) in &order {
            match kinds.get(&n).map(|k| k.0) {
                Some(Kind::Side) => hline(&mut self.pm, x, y, ww, hh, p.side),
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
        for &(n, x, y, ww, hh) in &order {
            let Some((k, label)) = kinds.get(&n).cloned() else { continue };
            let hov = self.hover == Some(k);
            match k {
                Kind::Nav(i) => {
                    let sel = self.nav == i;
                    if sel || hov {
                        rrect(&mut self.pm, x, y, ww, hh, 6.0 * s, p.hover);
                    }
                    if sel {
                        rrect(&mut self.pm, x, y + hh * 0.28, 3.0 * s, hh * 0.44, 1.5 * s, p.accent);
                    }
                    let px = 14.0 * s;
                    self.fonts.draw(&label, x + 16.0 * s, y + (hh - px * 1.3) / 2.0, px, sel, p.text);
                    self.hits.push((x, y, ww, hh, k));
                }
                Kind::Text { size, bold, tone } => {
                    let px = size * s;
                    let col = match tone {
                        2 => p.warn,
                        1 => p.sec,
                        _ => p.text,
                    };
                    let tw = self.fonts.width(&label, px, bold);
                    if self.all || self.sel.as_deref() == Some(label.as_str()) {
                        rrect(&mut self.pm, x - 3.0 * s, y, tw + 6.0 * s, hh, 3.0 * s, p.border);
                    }
                    self.fonts.draw(&label, x, y + (hh - px * 1.3) / 2.0, px, bold, col);
                    self.texts.push((x, y, tw, hh, label));
                }
                Kind::Toggle | Kind::ExtToggle | Kind::PToggle(_) | Kind::MToggle(_) => {
                    let on = match k {
                        Kind::MToggle(i) => self.installed.get(i).is_some_and(|e| e.enabled),
                        Kind::ExtToggle => self.extensions,
                        Kind::PToggle(ii) => self.page_value(ii) == "on",
                        _ => self.autostart,
                    };
                    if on {
                        rrect(&mut self.pm, x, y, ww, hh, hh / 2.0, p.accent);
                    } else {
                        rrect(&mut self.pm, x, y, ww, hh, hh / 2.0, p.off);
                        rrect(&mut self.pm, x + 1.5 * s, y + 1.5 * s, ww - 3.0 * s, hh - 3.0 * s, hh / 2.0, p.card);
                    }
                    let r = hh * if hov { 0.30 } else { 0.25 };
                    let cx = if on { x + ww - hh / 2.0 } else { x + hh / 2.0 };
                    rrect(&mut self.pm, cx - r, y + hh / 2.0 - r, r * 2.0, r * 2.0, r, if on { p.on_accent } else { p.off });
                    self.hits.push((x, y, ww, hh, k));
                }
                Kind::PButton(_) | Kind::MInstall | Kind::MBrowse | Kind::MOpen(_) | Kind::MGet(_) | Kind::MRemove(_) => {
                    rrect(&mut self.pm, x, y, ww, hh, 6.0 * s, if hov { p.accent } else { p.border });
                    rrect(&mut self.pm, x + s, y + s, ww - 2.0 * s, hh - 2.0 * s, 5.0 * s, if hov { p.accent } else { p.bg });
                    let px = 13.0 * s;
                    let tw = self.fonts.width(&label, px, false);
                    self.fonts.draw(&label, x + (ww - tw) / 2.0, y + (hh - px * 1.3) / 2.0, px, false, if hov { p.on_accent } else { p.text });
                    self.hits.push((x, y, ww, hh, k));
                }
                Kind::Seg(_) | Kind::Tab(_) | Kind::PChoice(..) | Kind::Ocr(_) => {
                    let sel = match k {
                        Kind::Tab(i) => self.tab == i,
                        Kind::Ocr(i) => self.ocr_tags.get(i) == Some(&self.ocr),
                        Kind::PChoice(ii, _) => self.page_value(ii) == label,
                        Kind::Seg(i) => self.lang == i,
                        _ => false,
                    };
                    rrect(&mut self.pm, x, y, ww, hh, 6.0 * s, if sel { p.accent } else if hov { p.hover } else { p.bg });
                    let px = 13.0 * s;
                    let tw = self.fonts.width(&label, px, sel);
                    self.fonts.draw(&label, x + (ww - tw) / 2.0, y + (hh - px * 1.3) / 2.0, px, sel, if sel { p.on_accent } else { p.text });
                    self.hits.push((x, y, ww, hh, k));
                }
                Kind::Chip => {
                    let edge = if self.recording { p.accent } else if hov { p.sec } else { p.border };
                    rrect(&mut self.pm, x, y, ww, hh, 6.0 * s, edge);
                    rrect(&mut self.pm, x + s, y + s, ww - 2.0 * s, hh - 2.0 * s, 5.0 * s, p.bg);
                    let px = 12.0 * s;
                    let tw = self.fonts.width(&label, px, false);
                    self.fonts.draw(&label, x + (ww - tw) / 2.0, y + (hh - px * 1.3) / 2.0, px, false, p.text);
                    self.hits.push((x, y, ww, hh, k));
                }
                _ => {}
            }
        }
        if self.max_scroll > 0.0 {
            let ph = page_h.max(1.0);
            rrect(&mut self.pm, w - 6.0 * s, h * self.scroll / ph, 4.0 * s, h * h / ph, 2.0 * s, p.border);
        }
        // the accessibility list, in reading order
        let mut items = vec![];
        for &(n, x, y, ww, hh) in &order {
            let Some((k, label)) = kinds.get(&n).cloned() else { continue };
            let mk = |role, name: String, idx, on| acc::Item { role, name, rect: (x, y, ww, hh), on, focus: false, idx };
            match k {
                Kind::Text { .. } if !label.is_empty() => items.push(mk(acc::Role::Text, label, 0, false)),
                Kind::Chip => items.push(mk(acc::Role::Button, oxelis_i18n::tf("set.hotkey.name", &[&label]), 0, false)),
                Kind::Nav(i) => items.push(mk(acc::Role::Nav, label, i, self.nav == i)),
                Kind::Toggle => items.push(mk(acc::Role::Toggle, tr("set.autostart"), 0, self.autostart)),
                Kind::MToggle(i) => items.push(mk(acc::Role::Toggle, label, 0, self.installed.get(i).is_some_and(|e| e.enabled))),
                Kind::MInstall | Kind::MBrowse | Kind::MOpen(_) | Kind::MGet(_) | Kind::MRemove(_) => items.push(mk(acc::Role::Button, label, 0, false)),
                Kind::ExtToggle => items.push(mk(acc::Role::Toggle, tr("set.ext"), 0, self.extensions)),
                Kind::PToggle(ii) => items.push(mk(acc::Role::Toggle, label, 0, self.page_value(ii) == "on")),
                Kind::PButton(_) => items.push(mk(acc::Role::Button, label, 0, false)),
                Kind::Tab(i) => items.push(mk(acc::Role::Seg, label.clone(), i, self.tab == i)),
                Kind::PChoice(ii, oi) => items.push(mk(acc::Role::Seg, label.clone(), oi, self.page_value(ii) == label)),
                Kind::Seg(i) => items.push(mk(acc::Role::Seg, label, i, self.lang == i)),
                _ => {}
            }
        }
        if let Ok(mut st) = self.acc.lock() {
            st.items = items;
        }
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

    /// What the user chose in the switch or choice `ii` of the open plugin page.
    fn page_value(&self, ii: usize) -> String {
        let page = self.nav.checked_sub(4).and_then(|i| self.pages.get(i));
        page.and_then(|pg| pg.items.get(ii).map(|i| pg.value(i))).unwrap_or_default()
    }

    /// A click on a switch, a choice or a button of a plugin page.
    fn page_click(&mut self, k: Kind) {
        use crate::pages::Item;
        let Some(page) = self.nav.checked_sub(4).and_then(|i| self.pages.get_mut(i)) else { return };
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

    /// Has the manager download and install an official extension, without a window of its own.
    fn get(&mut self, hwnd: HWND, i: usize) {
        let Some(id) = OFFICIAL.get(i) else { return };
        let Some(m) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(MANAGER_EXE))).filter(|m| m.is_file()) else {
            open_url(MANAGER_URL);
            self.ext_status = Some((oxelis_i18n::tf("set.ext.mgr.missing", &[&MANAGER_EXE]), true));
            return;
        };
        let dir = oxelis_ipc::config::dir().join("plugins");
        if dir.join("official").join(id).is_dir() || dir.join(id).is_dir() {
            // already installed: its page in the manager (description, previews, switch, removal)
            launch(&m, &["--show".to_string(), id.to_string()], m.parent().unwrap_or(std::path::Path::new(".")), Vec::new(), false);
            return;
        }
        self.ext_status = Some((oxelis_i18n::tf("set.ext.getting", &[&tr(&format!("off.{id}"))]), false));
        let h = hwnd as isize;
        let args = ["--get".to_string(), id.to_string()];
        std::thread::spawn(move || {
            let code = launch(&m, &args, m.parent().unwrap_or(std::path::Path::new(".")), Vec::new(), true).unwrap_or(1);
            unsafe { PostMessageW(h as HWND, WM_GOT, i, code as isize) };
        });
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
            Kind::MRemove(i) => self.confirm = Some(i),
            _ => {}
        }
        self.load_extensions();
    }

    fn load_extensions(&mut self) {
        let root = oxelis_ipc::config::dir().join("plugins");
        let on = self.extensions;
        self.theme = if on { crate::theme::Theme::load(&root) } else { Default::default() };
        self.pages = if on { crate::pages::load(&root) } else { Vec::new() };
        self.installed = if on { crate::install::list(&root) } else { Vec::new() };
        if self.nav >= 4 + self.pages.len() {
            self.nav = 0;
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
        if !ok {
            self.status = Some((tr("set.hotkey.off"), true));
        }
        unsafe {
            SetTimer(hwnd, TIMER_CHECK, 400, None);
        }
    }

    /// The daemon has had time to act: show what really happened.
    fn verify(&mut self) {
        self.autostart = autostart_enabled();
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

/// "ctrl+shift+y" as "Ctrl + Shift + Y".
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


fn mem() -> (f64, f64) {
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS_EX = zeroed();
        c.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb);
        (c.PrivateUsage as f64 / 1048576.0, c.WorkingSetSize as f64 / 1048576.0)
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
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            with_app(|app| {
                app.render();
                app.fonts.flush(&mut app.pm);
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
                let mut changed = hit != app.hover;
                app.hover = hit;
                unsafe {
                    SetCursor(LoadCursorW(null_mut(), if hit.is_some() { IDC_HAND } else { IDC_ARROW }));
                }
                if msg == WM_LBUTTONDOWN {
                    if hit != Some(Kind::Chip) {
                        app.recording = false;
                    }
                    if !matches!(hit, Some(Kind::MRemove(_))) {
                        app.confirm = None;
                    }
                    // a click on page text selects it, to copy it with Ctrl+C
                    app.all = false;
                    app.sel = app.texts.iter().find(|(x, y, w, h, _)| mx >= *x && mx < x + w && my >= *y && my < y + h).map(|t| t.4.clone());
                    match hit {
                        Some(Kind::Nav(i)) => app.nav = i,
                        Some(Kind::Toggle) => app.toggle_autostart(hwnd),
                        Some(Kind::ExtToggle) => app.toggle_extensions(),
                        Some(Kind::MInstall) => app.install_dialog(hwnd),
                        Some(Kind::MBrowse) => app.browse_more(),
                        Some(Kind::MOpen(i)) => {
                            if let Some(e) = app.installed.get(i) {
                                manager_run_bg(&e.folder.clone());
                            }
                        }
                        Some(Kind::Tab(i)) => app.tab = i,
                        Some(Kind::MGet(i)) => app.get(hwnd, i),
                        Some(k @ (Kind::MToggle(_) | Kind::MRemove(_))) => app.manage_click(k),
                        Some(Kind::Seg(i)) => app.set_language(hwnd, i),
                        Some(Kind::Ocr(i)) => {
                            if let Some(tag) = app.ocr_tags.get(i).cloned() {
                                let _ = oxelis_ipc::config::set("ocr_lang", &tag);
                                app.ocr = tag;
                            }
                        }
                        Some(Kind::Chip) => {
                            app.recording = true;
                            app.status = None;
                        }
                        Some(k @ (Kind::PToggle(_) | Kind::PChoice(..) | Kind::PButton(_))) => app.page_click(k),
                        _ => {}
                    }
                    changed = true;
                }
                if changed {
                    unsafe { redraw(hwnd) };
                }
            });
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
            with_app(|app| {
                let i = lp as usize;
                match wp {
                    acc::ACT_NAV => app.nav = i,
                    acc::ACT_TOGGLE => app.toggle_autostart(hwnd),
                    acc::ACT_SEG => app.set_language(hwnd, i),
                    acc::ACT_PRESS => {
                        app.recording = true;
                        app.status = None;
                    }
                    _ => {}
                }
                unsafe { redraw(hwnd) };
            });
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let used = with_app_ret(|app| {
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
        WM_TIMER if wp == TIMER_CHECK => {
            KillTimer(hwnd, TIMER_CHECK);
            with_app(|app| app.verify());
            redraw(hwnd);
            0
        }
        WM_SETTINGCHANGE => {
            // the system light/dark choice may have changed
            with_app(|app| app.dark = system_dark());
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
                app.nav = 3;
                if app.extensions {
                    app.install_from(&file);
                } else {
                    app.ext_status = Some((tr("set.ext.dropoff"), true));
                }
            });
            redraw(hwnd);
            0
        }
        WM_GOT => {
            with_app(|app| {
                let name = tr(&format!("off.{}", OFFICIAL.get(wp).unwrap_or(&"")));
                app.ext_status = Some(if lp == 0 { (oxelis_i18n::tf("set.ext.done", &[&name]), false) } else { (oxelis_i18n::tf("set.ext.fail", &[&name]), true) });
                app.load_extensions();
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
        let mut rc = RECT { left: 0, top: 0, right: (880.0 * scale) as i32, bottom: (560.0 * scale) as i32 };
        AdjustWindowRectExForDpi(&mut rc, style, 0, 0, dpi);
        SetWindowPos(hwnd, null_mut(), 0, 0, rc.right - rc.left, rc.bottom - rc.top, SWP_NOMOVE | SWP_NOZORDER);
        GetClientRect(hwnd, &mut rc);
        let lang = LANGS.iter().position(|l| *l == saved_lang.as_deref().unwrap_or("")).unwrap_or(0);
        let hotkey = active_hotkey().filter(|h| !h.is_empty()).or_else(|| oxelis_ipc::config::get("hotkey")).unwrap_or_else(|| DEFAULT_HOTKEY.to_string());
        let ocr = oxelis_ipc::config::get("ocr_lang").filter(|l| !l.is_empty()).unwrap_or_else(|| "auto".into());
        let mut ocr_tags = vec!["auto".to_string(), "profile".to_string()];
        ocr_tags.extend(installed_ocr());
        let app = App {
            theme: Default::default(),
            pages: Vec::new(),
            extensions: oxelis_ipc::config::extensions_enabled(),
            tab: 0,
            installed: Vec::new(),
            confirm: None,
            ext_status: None,
            scale,
            dark: system_dark(),
            pm: Pixmap::new((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32).unwrap(),
            bgra: vec![],
            fonts: Fonts::load(),
            nav: 0,
            autostart: autostart_enabled(),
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
            let (p, ws) = mem();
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
