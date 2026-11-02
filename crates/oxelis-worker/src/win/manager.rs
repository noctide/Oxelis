//! The manager window (tray menu: "Plugins…" and "Settings…"): the installed plugins and their
//! settings, the catalog, Oxelis's own settings, and a status page. Everything is drawn by hand in
//! one window with the same palette as the capture overlay: no controls except the text box that
//! appears over a field while it is edited, so the window costs next to nothing and looks like the
//! rest of the program. What goes where is decided in `crate::mgr` (tested without a screen).

use super::translate::plugins_root;
use crate::chrome::{self, Palette};
use crate::mgr::form;
use crate::select::Rect;
use oxelis_plugins::appconfig::{self, AppConfig};
use oxelis_plugins::catalog::{self, Entry, Tier};
use oxelis_plugins::{read_settings, scan, unsaved_keys, write_settings, Activation, Found, Manifest, SettingDef, SettingKind, State, Trust};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint, FillRect,
    InvalidateRect, IntersectClipRect, Polygon, RestoreDC, RoundRect, SaveDC, SelectObject, SetBkColor, SetBkMode, SetMapMode, SetTextColor, SetViewportExtEx,
    SetWindowExtEx, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, HDC, HFONT, HGDIOBJ, MM_ISOTROPIC,
    MM_TEXT, NULL_BRUSH, NULL_PEN, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE, VK_RETURN};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass, ShellExecuteW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW, GetClientRect, GetMessageW,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, KillTimer, LoadCursorW, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW, SetTimer, ShowWindow,
    TrackPopupMenu, TranslateMessage, CW_USEDEFAULT, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_PASSWORD, ES_WANTRETURN, IDC_ARROW, IDYES, MB_ICONQUESTION, MB_YESNO, MF_CHECKED, MF_STRING,
    MSG, SW_SHOW, SW_SHOWNORMAL, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_PAINT, WM_SETFONT, WM_TIMER, WNDCLASSW, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_SYSMENU, WS_VISIBLE,
};

const WM_INDEX_DONE: u32 = WM_APP + 1;
const WM_INSTALL_DONE: u32 = WM_APP + 2;
/// Posted by the text box: Enter pressed / Escape pressed.
const WM_EDIT_ENTER: u32 = WM_APP + 10;
const WM_EDIT_ESC: u32 = WM_APP + 11;
/// To the resident daemon: read the hotkey from the settings again.
const WM_DAEMON_RELOAD: u32 = WM_APP + 5;
const WM_CTLCOLOREDIT: u32 = 0x0133;
const EN_KILLFOCUS: u32 = 0x0200;
const ID_EDIT: usize = 900;
const TIMER_STATUS: usize = 1;
const TIMER_HOTKEY: usize = 2;

/// The window's size in logical pixels (the drawing is scaled to the screen's DPI).
const WIN_W: i32 = 1000;
const WIN_H: i32 = 720;
const HEADER_H: i32 = 64;
const LIST_W: i32 = 300;
const MARGIN: i32 = 20;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 0xRRGGBB as a GDI colour.
const fn cr(c: u32) -> u32 {
    ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}

fn t(key: &str) -> String {
    oxelis_i18n::t(key)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Installed,
    Browse,
    General,
    Status,
}

/// What a click on a hot spot does.
#[derive(Clone, Debug)]
enum Act {
    Tab(Tab),
    Pick(usize),
    Primary,
    Refresh,
    Field(usize),
}

struct Hot {
    r: Rect,
    act: Act,
    /// For a slider: the track (x, width) in window coordinates.
    track: Option<(i32, i32)>,
}

struct Item {
    found: Found,
    activation: Option<Activation>,
}

impl Item {
    fn manifest(&self) -> Option<&Manifest> {
        self.found.manifest.as_ref().ok()
    }
}

/// What a form writes to.
enum Target {
    Plugin { id: String, keys: Vec<String>, secret: Vec<String> },
    General,
    None,
}

struct Form {
    defs: Vec<SettingDef>,
    values: HashMap<String, String>,
    target: Target,
}

struct Editing {
    hwnd: HWND,
    field: usize,
}

struct Fonts {
    normal: HFONT,
    small: HFONT,
    bold: HFONT,
    big: HFONT,
}

struct Win {
    root: PathBuf,
    hwnd: HWND,
    dpi: i32,
    fonts: Fonts,
    pal: Palette,
    tab: Tab,
    items: Vec<Item>,
    online: Option<Vec<Entry>>,
    sel: usize,
    sel_online: usize,
    list_scroll: i32,
    doc_scroll: i32,
    /// Content heights of the last paint, to clamp scrolling.
    list_h: i32,
    doc_h: i32,
    form: Form,
    hots: Vec<Hot>,
    hover: Option<usize>,
    editing: Option<Editing>,
    drag: Option<(usize, i32, i32)>,
    status: String,
    busy: bool,
    config: AppConfig,
    mem: Vec<(String, Option<(u64, u64)>)>,
    input_brush: HGDIOBJ,
}

thread_local! {
    static WINDOW: RefCell<Option<Win>> = const { RefCell::new(None) };
}

fn window_title() -> String {
    format!("{}  [{}]", t("mgr.title"), env!("OXELIS_BUILD"))
}

fn trust_label(t_: Trust) -> String {
    t(match t_ {
        Trust::Official => "mgr.trust.official",
        Trust::Community => "mgr.trust.community",
        Trust::Dev => "mgr.trust.dev",
    })
}

fn state_label(a: &Option<Activation>) -> String {
    t(match a {
        Some(Activation::Active) => "mgr.state.active",
        Some(Activation::Off) => "mgr.state.off",
        Some(Activation::PermissionsChanged) => "mgr.state.changed",
        None => "mgr.state.invalid",
    })
}

fn load_items(root: &std::path::Path) -> Vec<Item> {
    let state = State::load(root);
    scan(root)
        .into_iter()
        .map(|found| {
            let activation = found.manifest.as_ref().ok().map(|m| state.activation(m, found.trust));
            Item { found, activation }
        })
        .collect()
}

fn permissions_text(m: &Manifest) -> String {
    let mut lines: Vec<String> = Vec::new();
    if !m.permissions.net.is_empty() {
        lines.push(oxelis_i18n::tf("mgr.perm.net", &[&m.permissions.net.join(&t("mgr.list_sep"))]));
    }
    for key in &m.permissions.net_from_settings {
        let label = m.settings.iter().find(|s| &s.key == key).map_or(key.as_str(), |s| s.label.as_str());
        lines.push(oxelis_i18n::tf("mgr.perm.net_setting", &[&label]));
    }
    if m.permissions.clipboard {
        lines.push(t("mgr.perm.clipboard"));
    }
    if m.permissions.ml {
        lines.push(t("mgr.perm.ml"));
    }
    if lines.is_empty() {
        lines.push(t("mgr.perm.none"));
    }
    lines.join("\n")
}

fn credits_lines(credits: &[oxelis_plugins::Credit]) -> String {
    credits.iter().map(|c| format!("{} — {} ({})\n{}", c.name, c.by, c.license, c.url)).collect::<Vec<_>>().join("\n\n")
}

// ---- small definitions for the synthesized rows ------------------------------------------------

fn def(kind: SettingKind, key: &str, label: &str, desc: &str) -> SettingDef {
    SettingDef {
        key: key.to_string(),
        kind,
        label: label.to_string(),
        desc: desc.to_string(),
        placeholder: String::new(),
        secret: false,
        default: String::new(),
        options: Vec::new(),
        min: 0.0,
        max: 100.0,
        step: 1.0,
        show_if: None,
        action: String::new(),
    }
}

fn heading(label: &str) -> SettingDef {
    def(SettingKind::Heading, "_h", label, "")
}

fn note(text: &str) -> SettingDef {
    def(SettingKind::Note, "_n", text, "")
}

fn button(key: &str, label: &str, action: &str) -> SettingDef {
    let mut d = def(SettingKind::Button, key, label, "");
    d.action = action.to_string();
    d
}

// ---- forms of the current selection ------------------------------------------------------------

fn plugin_form(root: &std::path::Path, it: &Item) -> Form {
    let Some(m) = it.manifest() else { return Form { defs: Vec::new(), values: HashMap::new(), target: Target::None } };
    let mut defs = Vec::new();
    if m.settings.iter().any(|s| s.kind != SettingKind::Heading && s.kind != SettingKind::Note) {
        defs.push(heading(&t("mgr.h.settings")));
    }
    defs.extend(m.settings.iter().cloned());
    defs.push(heading(&t("mgr.h.permissions")));
    defs.push(note(&permissions_text(m)));
    if !m.credits.is_empty() {
        defs.push(heading(&t("mgr.h.credits")));
        defs.push(note(&credits_lines(&m.credits)));
    }
    defs.push(heading(&t("mgr.h.location")));
    defs.push(note(&it.found.dir.display().to_string()));
    let mut open = button("_open", &t("mgr.open_folder"), "folder");
    open.desc = String::new();
    defs.push(open);
    let keys: Vec<String> = m.settings.iter().filter(|s| s.kind.stores()).map(|s| s.key.clone()).collect();
    let secret: Vec<String> = m.settings.iter().filter(|s| s.secret).map(|s| s.key.clone()).collect();
    Form { defs, values: read_settings(root, &m.id), target: Target::Plugin { id: m.id.clone(), keys, secret } }
}

fn online_form(e: &Entry, items: &[Item]) -> Form {
    let mut defs = vec![heading(&t("mgr.h.about"))];
    let who = t(if e.tier == Tier::Official { "mgr.online.official" } else { "mgr.online.community" });
    defs.push(note(&who));
    let net = if e.net.is_empty() { t("mgr.online.no_net") } else { oxelis_i18n::tf("mgr.online.net", &[&e.net.join(&t("mgr.list_sep"))]) };
    defs.push(note(&net));
    defs.push(note(&format!("{} KB   sha256 {}", e.size / 1024 + 1, e.sha256)));
    if !e.credits.is_empty() {
        defs.push(heading(&t("mgr.h.credits")));
        defs.push(note(&credits_lines(&e.credits)));
    }
    let _ = items;
    Form { defs, values: HashMap::new(), target: Target::None }
}

fn general_form(root: &std::path::Path, config: &AppConfig) -> Form {
    let mut theme = def(SettingKind::Select, "theme", &t("mgr.g.theme"), &t("mgr.g.theme_desc"));
    theme.options = vec![("auto".into(), t("mgr.g.auto")), ("light".into(), t("mgr.g.light")), ("dark".into(), t("mgr.g.dark"))];
    theme.default = "auto".into();
    let mut language = def(SettingKind::Select, "language", &t("mgr.g.language"), &t("mgr.g.language_desc"));
    language.options = vec![("auto".into(), t("mgr.g.follow_windows")), ("en".into(), "English".into()), ("zh-CN".into(), "简体中文".into())];
    for p in oxelis_plugins::language_packs(root) {
        if !language.options.iter().any(|(c, _)| c == &p.code) {
            language.options.push((p.code.clone(), p.name.clone()));
        }
    }
    language.default = "auto".into();
    let mut motion = def(SettingKind::Select, "motion", &t("mgr.g.motion"), &t("mgr.g.motion_desc"));
    motion.options = vec![("auto".into(), t("mgr.g.follow_windows")), ("reduce".into(), t("mgr.g.motion_reduce")), ("full".into(), t("mgr.g.motion_full"))];
    motion.default = "auto".into();
    let mut hotkey = def(SettingKind::Text, "hotkey", &t("mgr.g.hotkey"), &t("mgr.g.hotkey_desc"));
    hotkey.placeholder = "Ctrl+Shift+Y".into();
    let active = std::fs::read_to_string(root.join("hotkey-active.txt")).unwrap_or_default();
    let active_note = if active.trim().is_empty() { t("mgr.g.hotkey_none") } else { oxelis_i18n::tf("mgr.g.hotkey_active", &[&active.trim()]) };
    let defs = vec![
        heading(&t("mgr.g.h_look")),
        theme,
        language,
        motion,
        heading(&t("mgr.g.h_capture")),
        hotkey,
        note(&active_note),
        heading(&t("mgr.g.h_data")),
        button("_open", &t("mgr.open_folder"), "folder"),
        heading(&t("mgr.g.h_about")),
        note(&oxelis_i18n::tf("mgr.g.about", &[&env!("OXELIS_BUILD")])),
    ];
    let mut values = HashMap::new();
    values.insert("theme".into(), config.theme.clone());
    values.insert("language".into(), config.language.clone());
    values.insert("motion".into(), config.motion.clone());
    values.insert("hotkey".into(), config.hotkey.clone());
    Form { defs, values, target: Target::General }
}

/// The form of whatever is selected on the current tab.
fn rebuild_form(win: &mut Win) {
    win.doc_scroll = 0;
    win.form = match win.tab {
        Tab::Installed => win.items.get(win.sel).map(|it| plugin_form(&win.root, it)).unwrap_or(Form { defs: Vec::new(), values: HashMap::new(), target: Target::None }),
        Tab::Browse => win.online.as_ref().and_then(|o| o.get(win.sel_online)).map(|e| online_form(e, &win.items)).unwrap_or(Form { defs: Vec::new(), values: HashMap::new(), target: Target::None }),
        Tab::General => general_form(&win.root, &win.config),
        Tab::Status => Form { defs: Vec::new(), values: HashMap::new(), target: Target::None },
    };
}

// ---- saving ------------------------------------------------------------------------------------

unsafe fn say(win: &mut Win, text: String) {
    win.status = text;
    SetTimer(win.hwnd, TIMER_STATUS, 3500, None);
    InvalidateRect(win.hwnd, null(), 0);
}

unsafe fn daemon_hwnd() -> HWND {
    FindWindowW(wide("OxelisDaemonWindow").as_ptr(), null())
}

/// Stores the new value of field `i` and applies it.
unsafe fn set_value(win: &mut Win, i: usize, value: String) {
    let key = win.form.defs[i].key.clone();
    win.form.values.insert(key.clone(), value);
    match &win.form.target {
        Target::Plugin { id, keys, secret } => {
            let values = win.form.values.clone();
            let result = write_settings(&win.root, id, keys, secret, &values).and_then(|_| {
                let lost = unsaved_keys(keys, &values, &read_settings(&win.root, id));
                if lost.is_empty() { Ok(()) } else { Err(oxelis_i18n::tf("mgr.save_mismatch", &[&lost.join(", ")])) }
            });
            match result {
                Ok(()) => say(win, t("mgr.saved")),
                Err(e) => say(win, oxelis_i18n::tf("mgr.save_failed", &[&e])),
            }
        }
        Target::General => {
            let v = |k: &str| win.form.values.get(k).cloned().unwrap_or_default();
            let hotkey_changed = key == "hotkey";
            win.config.theme = v("theme");
            win.config.language = v("language");
            win.config.motion = v("motion");
            win.config.hotkey = v("hotkey");
            match appconfig::save(&win.root, &win.config) {
                Ok(()) => {
                    say(win, t("mgr.saved"));
                    if matches!(win.config.theme.as_str(), "light" | "dark" | "auto") {
                        win.pal = window_palette(&win.config);
                    }
                    if hotkey_changed {
                        let d = daemon_hwnd();
                        if !d.is_null() {
                            PostMessageW(d, WM_DAEMON_RELOAD, 0, 0);
                        }
                        SetTimer(win.hwnd, TIMER_HOTKEY, 900, None);
                    }
                }
                Err(e) => say(win, oxelis_i18n::tf("mgr.save_failed", &[&e])),
            }
        }
        Target::None => {}
    }
}

unsafe fn reset_plugin(win: &mut Win) {
    if let Target::Plugin { id, keys, secret } = &win.form.target {
        let empty: HashMap<String, String> = HashMap::new();
        let (id, keys, secret) = (id.clone(), keys.clone(), secret.clone());
        match write_settings(&win.root, &id, &keys, &secret, &empty) {
            Ok(()) => {
                win.form.values.clear();
                say(win, t("mgr.reset_done"));
            }
            Err(e) => say(win, oxelis_i18n::tf("mgr.save_failed", &[&e])),
        }
    }
}

// ---- plugin on/off, install ----------------------------------------------------------------------

unsafe fn confirm(parent: HWND, text: &str) -> bool {
    MessageBoxW(parent, wide(&oxelis_i18n::crlf(text)).as_ptr(), wide(&t("mgr.confirm_title")).as_ptr(), MB_YESNO | MB_ICONQUESTION) == IDYES
}

fn confirmation_text(m: &Manifest, trust: Trust) -> String {
    oxelis_i18n::tf("mgr.confirm_text", &[&m.name, &trust_label(trust), &permissions_text(m)])
}

unsafe fn toggle_selected(hwnd: HWND) {
    // read without keeping the state borrowed: the question below runs a message loop of its own
    let picked = WINDOW.with(|w| {
        let b = w.borrow();
        let win = b.as_ref()?;
        let it = win.items.get(win.sel)?;
        Some((it.manifest()?.clone(), it.found.trust, matches!(it.activation, Some(Activation::Active)), win.root.clone()))
    });
    let Some((manifest, trust, active, root)) = picked else { return };
    let mut state = State::load(&root);
    if active {
        state.disable(&manifest, trust);
    } else if trust == Trust::Official || confirm(hwnd, &confirmation_text(&manifest, trust)) {
        state.enable(&manifest, trust);
    } else {
        return;
    }
    let saved = state.save(&root);
    WINDOW.with(|w| {
        if let Some(win) = w.borrow_mut().as_mut() {
            match saved {
                Ok(()) => {
                    win.items = load_items(&win.root);
                    rebuild_form(win);
                    InvalidateRect(win.hwnd, null(), 0);
                }
                Err(e) => say(win, oxelis_i18n::tf("mgr.save_failed", &[&e])),
            }
        }
    });
}

fn fetch_index() -> Result<Vec<Entry>, String> {
    use oxelis_translate::Http;
    let bytes = super::http::WinHttp.request("GET", catalog::INDEX_URL, &[], None).map_err(|e| oxelis_i18n::tf("mgr.catalog_error", &[&e]))?;
    let text = String::from_utf8(bytes).map_err(|_| t("mgr.catalog_not_text"))?;
    catalog::parse_index(&text, catalog::MEADOW_KEY.trim())
}

/// Sends `value` to the window's message loop (callable from any thread).
fn post<T: Send + 'static>(hwnd: isize, msg: u32, value: T) {
    let raw = Box::into_raw(Box::new(value));
    // SAFETY: plain message post; if the window is gone the allocation is taken back
    unsafe {
        if PostMessageW(hwnd as HWND, msg, 0, raw as LPARAM) == 0 {
            drop(Box::from_raw(raw));
        }
    }
}

unsafe fn start_fetch(win: &mut Win) {
    if win.busy {
        return;
    }
    win.busy = true;
    say(win, t("mgr.title_fetching"));
    let hwnd = win.hwnd as isize;
    std::thread::spawn(move || post(hwnd, WM_INDEX_DONE, fetch_index()));
}

unsafe fn install_selected(hwnd: HWND) {
    use oxelis_translate::Http;
    let picked = WINDOW.with(|w| {
        let b = w.borrow();
        let win = b.as_ref()?;
        if win.busy {
            return None;
        }
        Some((win.online.as_ref()?.get(win.sel_online)?.clone(), win.root.clone()))
    });
    let Some((entry, root)) = picked else { return };
    if entry.tier == Tier::Community {
        let net = if entry.net.is_empty() { t("mgr.online.no_net") } else { oxelis_i18n::tf("mgr.online.net", &[&entry.net.join(&t("mgr.list_sep"))]) };
        if !confirm(hwnd, &oxelis_i18n::tf("mgr.confirm_install", &[&entry.name, &entry.version, &entry.author, &net])) {
            return;
        }
    }
    WINDOW.with(|w| {
        if let Some(win) = w.borrow_mut().as_mut() {
            win.busy = true;
            say(win, t("mgr.title_downloading"));
        }
    });
    let h = hwnd as isize;
    std::thread::spawn(move || {
        let outcome = super::http::WinHttp.request("GET", &entry.url, &[], None).and_then(|bytes| catalog::install(&root, &entry, &bytes)).map(|_| ());
        post(h, WM_INSTALL_DONE, (entry, outcome));
    });
}

// ---- status page ---------------------------------------------------------------------------------

/// (working set, private bytes) of a process.
unsafe fn process_memory(process: windows_sys::Win32::Foundation::HANDLE) -> Option<(u64, u64)> {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    let mut c: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
    c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    (K32GetProcessMemoryInfo(process, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb) != 0).then_some((c.WorkingSetSize as u64, c.PrivateUsage as u64))
}

/// Reads the memory of the resident daemon and of this window, once: nothing runs in between.
unsafe fn read_memory(win: &mut Win) {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess};
    let mut rows = Vec::new();
    let d = daemon_hwnd();
    let daemon = if d.is_null() {
        None
    } else {
        let mut pid = 0u32;
        GetWindowThreadProcessId(d, &mut pid);
        let h = OpenProcess(0x1000, 0, pid); // PROCESS_QUERY_LIMITED_INFORMATION
        let m = if h.is_null() { None } else { process_memory(h) };
        if !h.is_null() {
            windows_sys::Win32::Foundation::CloseHandle(h);
        }
        m
    };
    rows.push((t("mgr.s.daemon"), daemon));
    rows.push((t("mgr.s.manager"), process_memory(GetCurrentProcess())));
    win.mem = rows;
}

fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_048_576.0)
}

// ---- drawing ---------------------------------------------------------------------------------------

/// A drawing surface: the colours of the window and its fonts.
struct P {
    dc: HDC,
    pal: Palette,
    f: Fonts,
}

fn input_bg(pal: &Palette) -> u32 {
    if *pal == chrome::LIGHT { 0xFFFFFF } else { 0x15191F }
}

impl P {
    unsafe fn fill(&self, r: Rect, c: u32) {
        let b = CreateSolidBrush(cr(c));
        FillRect(self.dc, &RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }, b);
        DeleteObject(b);
    }

    unsafe fn round(&self, r: Rect, fill: Option<u32>, line: Option<u32>, radius: i32) {
        let (b, p) = (
            fill.map(|c| CreateSolidBrush(cr(c))),
            line.map(|c| CreatePen(PS_SOLID, 1, cr(c))),
        );
        let ob = SelectObject(self.dc, b.map_or(windows_sys::Win32::Graphics::Gdi::GetStockObject(NULL_BRUSH), |b| b));
        let op = SelectObject(self.dc, p.map_or(windows_sys::Win32::Graphics::Gdi::GetStockObject(NULL_PEN), |p| p));
        RoundRect(self.dc, r.x, r.y, r.right(), r.bottom(), radius * 2, radius * 2);
        SelectObject(self.dc, ob);
        SelectObject(self.dc, op);
        if let Some(b) = b {
            DeleteObject(b);
        }
        if let Some(p) = p {
            DeleteObject(p);
        }
    }

    unsafe fn disc(&self, cx: i32, cy: i32, r: i32, c: u32) {
        let (b, p) = (CreateSolidBrush(cr(c)), CreatePen(PS_SOLID, 1, cr(c)));
        let (ob, op) = (SelectObject(self.dc, b), SelectObject(self.dc, p));
        Ellipse(self.dc, cx - r, cy - r, cx + r, cy + r);
        SelectObject(self.dc, ob);
        SelectObject(self.dc, op);
        DeleteObject(b);
        DeleteObject(p);
    }

    /// The chrome's box: fill, line, two corners cut.
    unsafe fn cut(&self, r: Rect, fill: u32, line: u32, cut: i32) {
        let (b, p) = (CreateSolidBrush(cr(fill)), CreatePen(PS_SOLID, 1, cr(line)));
        let (ob, op) = (SelectObject(self.dc, b), SelectObject(self.dc, p));
        let pts = chrome::cut_outline(r.x, r.y, r.right(), r.bottom(), cut).map(|(x, y)| POINT { x, y });
        Polygon(self.dc, pts.as_ptr(), pts.len() as i32);
        SelectObject(self.dc, ob);
        SelectObject(self.dc, op);
        DeleteObject(b);
        DeleteObject(p);
    }

    unsafe fn text(&self, r: Rect, s: &str, font: HFONT, color: u32, flags: u32) {
        let old = SelectObject(self.dc, font);
        SetBkMode(self.dc, TRANSPARENT as i32);
        SetTextColor(self.dc, cr(color));
        let mut rc = RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() };
        DrawTextW(self.dc, wide(s).as_ptr(), -1, &mut rc, flags | DT_NOPREFIX);
        SelectObject(self.dc, old);
    }

    /// Height of `s` wrapped to `width`.
    unsafe fn text_h(&self, s: &str, width: i32, font: HFONT) -> i32 {
        let old = SelectObject(self.dc, font);
        let mut rc = RECT { left: 0, top: 0, right: width.max(10), bottom: 0 };
        DrawTextW(self.dc, wide(s).as_ptr(), -1, &mut rc, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
        SelectObject(self.dc, old);
        rc.bottom - rc.top
    }

    unsafe fn text_w(&self, s: &str, font: HFONT) -> i32 {
        let old = SelectObject(self.dc, font);
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        DrawTextW(self.dc, wide(s).as_ptr(), -1, &mut rc, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(self.dc, old);
        rc.right - rc.left
    }
}

/// A "chip": a short word in a small rounded box. Returns its width.
unsafe fn chip(p: &P, x: i32, y: i32, text: &str, color: u32, strong: bool) -> i32 {
    let w = p.text_w(text, p.f.small) + 18;
    let r = Rect { x, y, w, h: 22 };
    if strong {
        p.round(r, Some(color), None, 11);
        p.text(r, text, p.f.small, 0xFFFFFF, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    } else {
        p.round(r, None, Some(color), 11);
        p.text(r, text, p.f.small, color, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
    w
}

fn clip_to(r: Rect, view: Rect) -> Option<Rect> {
    let (x0, y0, x1, y1) = (r.x.max(view.x), r.y.max(view.y), r.right().min(view.right()), r.bottom().min(view.bottom()));
    (x1 > x0 && y1 > y0).then_some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

impl Win {
    fn hot(&mut self, r: Rect, view: Rect, act: Act) {
        if let Some(c) = clip_to(r, view) {
            self.hots.push(Hot { r: c, act, track: None });
        }
    }
}

/// Draws one control of a form.
unsafe fn draw_control(p: &P, def: &SettingDef, value: &str, r: Rect, hovered: bool, editing: bool) {
    let pal = &p.pal;
    let field = input_bg(pal);
    match def.kind {
        SettingKind::Toggle => {
            let on = value == "true";
            let track = Rect { x: r.x, y: r.y, w: 44, h: 24 };
            p.round(track, Some(if on { pal.active } else { pal.line }), None, 12);
            let kx = if on { track.right() - 12 } else { track.x + 12 };
            p.disc(kx, track.y + 12, 9, 0xFFFFFF);
        }
        SettingKind::Select => {
            p.round(r, Some(field), Some(if hovered { pal.active } else { pal.line }), 6);
            let label = def.options.iter().find(|(v, _)| v == value).map(|(_, l)| l.as_str()).unwrap_or(value);
            p.text(Rect { x: r.x + 12, y: r.y, w: r.w - 36, h: r.h }, label, p.f.normal, pal.text, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
            // a small down arrow
            let (ax, ay) = (r.right() - 18, r.y + r.h / 2 - 2);
            let (b, pen) = (CreateSolidBrush(cr(pal.dim)), CreatePen(PS_SOLID, 1, cr(pal.dim)));
            let (ob, op) = (SelectObject(p.dc, b), SelectObject(p.dc, pen));
            let pts = [POINT { x: ax - 5, y: ay }, POINT { x: ax + 5, y: ay }, POINT { x: ax, y: ay + 5 }];
            Polygon(p.dc, pts.as_ptr(), 3);
            SelectObject(p.dc, ob);
            SelectObject(p.dc, op);
            DeleteObject(b);
            DeleteObject(pen);
        }
        SettingKind::Slider => {
            let track_w = r.w - 52;
            let mid = r.y + r.h / 2;
            p.round(Rect { x: r.x, y: mid - 2, w: track_w, h: 4 }, Some(pal.line), None, 2);
            let f = form::slider_fraction(def, value);
            let kx = r.x + (f * track_w as f64) as i32;
            p.round(Rect { x: r.x, y: mid - 2, w: (kx - r.x).max(0), h: 4 }, Some(pal.active), None, 2);
            p.disc(kx, mid, 8, 0xFFFFFF);
            p.disc(kx, mid, 6, pal.active);
            p.text(Rect { x: r.x + track_w + 10, y: r.y, w: 42, h: r.h }, value, p.f.normal, pal.text, DT_SINGLELINE | DT_VCENTER);
        }
        SettingKind::Color => {
            let sw = Rect { x: r.x, y: r.y, w: 32, h: r.h };
            p.round(sw, Some(form::color_rgb(value)), Some(pal.line), 6);
            p.text(Rect { x: r.x + 42, y: r.y, w: r.w - 42, h: r.h }, value, p.f.normal, pal.text, DT_SINGLELINE | DT_VCENTER);
        }
        SettingKind::Button => {
            p.round(r, Some(if hovered { pal.hover } else { field }), Some(if hovered { pal.active } else { pal.line }), 6);
            p.text(r, &def.label, p.f.normal, pal.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        SettingKind::Text | SettingKind::Secret | SettingKind::Number | SettingKind::Textarea => {
            p.round(r, Some(field), Some(if hovered || editing { pal.active } else { pal.line }), 6);
            if !editing {
                let inner = Rect { x: r.x + 10, y: r.y + 4, w: r.w - 20, h: r.h - 8 };
                if value.is_empty() {
                    p.text(inner, &def.placeholder, p.f.normal, pal.dim, if def.kind == SettingKind::Textarea { DT_WORDBREAK } else { DT_SINGLELINE | DT_VCENTER });
                } else if def.kind == SettingKind::Secret {
                    p.text(inner, &"●".repeat(value.chars().count().min(24)), p.f.normal, pal.text, DT_SINGLELINE | DT_VCENTER);
                } else {
                    p.text(inner, value, p.f.normal, pal.text, if def.kind == SettingKind::Textarea { DT_WORDBREAK } else { DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS });
                }
            }
        }
        SettingKind::Heading | SettingKind::Note => {}
    }
}

/// Draws the rows of the current form with its top-left corner at (x, y) (already scrolled) and
/// registers what can be clicked. `view` is the visible part of the window.
unsafe fn draw_form(win: &mut Win, p: &P, x: i32, y: i32, width: i32, view: Rect) -> i32 {
    let text_h = |s: &str, w: i32, bold: bool| p.text_h(s, w, if bold { p.f.bold } else { p.f.small });
    let lay = form::layout(&win.form.defs, &win.form.values, width, &text_h);
    for row in &lay.rows {
        let def = win.form.defs[row.field].clone();
        let (ty, cy) = (y + row.text.y, y + row.control.y);
        let in_view = y + row.y + row.h > view.y && y + row.y < view.bottom();
        if !in_view {
            continue;
        }
        match def.kind {
            SettingKind::Heading => {
                p.text(Rect { x, y: ty, w: width, h: form::LABEL_H }, &def.label, p.f.bold, p.pal.text, DT_SINGLELINE | DT_VCENTER);
                p.fill(Rect { x, y: y + row.y + row.h - 6, w: width, h: 1 }, p.pal.line);
            }
            SettingKind::Note => {
                p.text(Rect { x, y: ty, w: width, h: row.text.h }, &def.label, p.f.small, p.pal.dim, DT_WORDBREAK);
            }
            _ => {
                if def.kind != SettingKind::Button {
                    p.text(Rect { x, y: ty, w: row.text.w, h: form::LABEL_H }, &def.label, p.f.normal, p.pal.text, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
                }
                if !def.desc.is_empty() {
                    let dh = row.text.h - form::LABEL_H;
                    p.text(Rect { x, y: ty + form::LABEL_H, w: row.text.w, h: dh }, &def.desc, p.f.small, p.pal.dim, DT_WORDBREAK);
                }
                let value = def.effective(win.form.values.get(&def.key));
                let r = Rect { x: x + row.control.x, y: cy, w: row.control.w, h: row.control.h };
                let hovered = win.hover.is_some_and(|h| win.hots.get(h).is_some_and(|hot| matches!(hot.act, Act::Field(f) if f == row.field)));
                let editing = win.editing.as_ref().is_some_and(|e| e.field == row.field);
                draw_control(p, &def, &value, r, hovered, editing);
                if let Some(c) = clip_to(r, view) {
                    let track = (def.kind == SettingKind::Slider).then_some((r.x, r.w - 52));
                    win.hots.push(Hot { r: c, act: Act::Field(row.field), track });
                }
            }
        }
    }
    lay.height
}

unsafe fn draw_scrollbar(p: &P, view: Rect, content: i32, scroll: i32) {
    if content <= view.h {
        return;
    }
    let bar_h = (view.h as i64 * view.h as i64 / content as i64).max(30) as i32;
    let y = view.y + ((view.h - bar_h) as i64 * scroll as i64 / (content - view.h) as i64) as i32;
    p.round(Rect { x: view.right() - 5, y, w: 4, h: bar_h }, Some(p.pal.line), None, 2);
}

unsafe fn draw_header(win: &mut Win, p: &P) {
    p.fill(Rect { x: 0, y: 0, w: WIN_W, h: HEADER_H }, p.pal.bg);
    p.fill(Rect { x: 0, y: HEADER_H - 1, w: WIN_W, h: 1 }, p.pal.line);
    draw_mark(p, 22, 14);
    p.text(Rect { x: 68, y: 12, w: 160, h: 28 }, "Oxelis", p.f.big, p.pal.text, DT_SINGLELINE | DT_VCENTER);
    p.text(Rect { x: 70, y: 38, w: 200, h: 18 }, env!("OXELIS_BUILD"), p.f.small, p.pal.dim, DT_SINGLELINE);
    let tabs = [(Tab::Installed, "mgr.tab.installed"), (Tab::Browse, "mgr.tab.browse"), (Tab::General, "mgr.tab.general"), (Tab::Status, "mgr.tab.status")];
    let mut x = 250;
    for (tab, key) in tabs {
        let label = t(key);
        let w = p.text_w(&label, p.f.normal) + 36;
        let r = Rect { x, y: 14, w, h: HEADER_H - 14 };
        let on = win.tab == tab;
        p.text(Rect { x, y: 14, w, h: HEADER_H - 16 }, &label, if on { p.f.bold } else { p.f.normal }, if on { p.pal.text } else { p.pal.dim }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        if on {
            p.fill(Rect { x: x + 12, y: HEADER_H - 3, w: w - 24, h: 3 }, p.pal.active);
        }
        win.hot(r, Rect { x: 0, y: 0, w: WIN_W, h: HEADER_H }, Act::Tab(tab));
        x += w;
    }
    // the short message at the right ("Saved")
    if !win.status.is_empty() {
        let s = win.status.clone();
        p.text(Rect { x: WIN_W - 420, y: 14, w: 400, h: HEADER_H - 16 }, &s, p.f.small, p.pal.active, DT_RIGHT_SINGLE);
    }
}

const DT_RIGHT_SINGLE: u32 = DT_SINGLELINE | DT_VCENTER | 0x0002 | DT_END_ELLIPSIS; // DT_RIGHT = 2

/// The mark: two cut-corner planes shifted against each other, and the empty centre.
unsafe fn draw_mark(p: &P, x: i32, y: i32) {
    let s = |v: i32| v * 36 / 256;
    let poly = |pts: &[(i32, i32)], c: u32| {
        let (b, pen) = (CreateSolidBrush(cr(c)), CreatePen(PS_SOLID, 1, cr(c)));
        let (ob, op) = (SelectObject(p.dc, b), SelectObject(p.dc, pen));
        let v: Vec<POINT> = pts.iter().map(|&(px, py)| POINT { x: x + s(px), y: y + s(py) }).collect();
        Polygon(p.dc, v.as_ptr(), v.len() as i32);
        SelectObject(p.dc, ob);
        SelectObject(p.dc, op);
        DeleteObject(b);
        DeleteObject(pen);
    };
    poly(&[(83, 51), (175, 51), (175, 143), (143, 175), (51, 175), (51, 83)], 0x5F6B77);
    poly(&[(113, 81), (205, 81), (205, 173), (173, 205), (81, 205), (113, 113)], 0x6078FE);
    poly(&[(113, 81), (175, 81), (175, 143), (143, 175), (81, 175), (81, 113)], p.pal.bg);
}

/// One row of the list: name, version, and (label, colour, strong) marks.
type ListRow = (String, String, Vec<(String, u32, bool)>);
/// The top of the detail pane: name, version, text, main button (label, secondary), chips.
type Head = (String, String, String, Option<(String, u32)>, Vec<(String, u32)>);

/// The list of plugins (or of catalog entries) at the left.
unsafe fn draw_list(win: &mut Win, p: &P) {
    let view = Rect { x: MARGIN - 4, y: HEADER_H + 12, w: LIST_W + 8, h: WIN_H - HEADER_H - 24 };
    let old = SaveDC(p.dc);
    IntersectClipRect(p.dc, view.x, view.y, view.right(), view.bottom());
    let mut y = view.y - win.list_scroll;
    let rows: Vec<ListRow> = if win.tab == Tab::Browse {
        match &win.online {
            None => Vec::new(),
            Some(entries) => entries
                .iter()
                .map(|e| {
                    let installed = win.items.iter().find_map(|i| i.manifest().filter(|m| m.id == e.id));
                    let state = match installed {
                        None => (t("mgr.online.not_installed"), p.pal.dim, false),
                        Some(m) if catalog::is_newer(&m.version, &e.version) => (oxelis_i18n::tf("mgr.online.update", &[&m.version]), 0xFFB454, true),
                        Some(_) => (t("mgr.online.installed"), 0x3DDC97, false),
                    };
                    let tier = (t(if e.tier == Tier::Official { "mgr.trust.official" } else { "mgr.trust.community" }), p.pal.dim, false);
                    (e.name.clone(), e.version.clone(), vec![tier, state])
                })
                .collect(),
        }
    } else {
        win.items
            .iter()
            .map(|it| match it.manifest() {
                Some(m) => {
                    let state = match it.activation {
                        Some(Activation::Active) => (state_label(&it.activation), 0x3DDC97, false),
                        Some(Activation::PermissionsChanged) => (state_label(&it.activation), 0xFFB454, true),
                        _ => (state_label(&it.activation), p.pal.dim, false),
                    };
                    (m.name.clone(), m.version.clone(), vec![(trust_label(it.found.trust), p.pal.dim, false), state])
                }
                None => (oxelis_i18n::tf("mgr.list.invalid", &[&it.found.dir.file_name().and_then(|n| n.to_str()).unwrap_or("?")]), String::new(), vec![]),
            })
            .collect()
    };
    let selected = if win.tab == Tab::Browse { win.sel_online } else { win.sel };
    let total = rows.len();
    for (i, (name, version, chips)) in rows.iter().enumerate() {
        let r = Rect { x: MARGIN, y, w: LIST_W - 4, h: 62 };
        let on = i == selected;
        let hovered = win.hover.is_some_and(|h| win.hots.get(h).is_some_and(|hot| matches!(hot.act, Act::Pick(k) if k == i)));
        if r.bottom() > view.y && r.y < view.bottom() {
            if on {
                p.cut(r, p.pal.hover, p.pal.active, 6);
            } else if hovered {
                p.cut(r, p.pal.hover, p.pal.line, 6);
            }
            p.text(Rect { x: r.x + 14, y: r.y + 9, w: r.w - 80, h: 22 }, name, p.f.bold, p.pal.text, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
            p.text(Rect { x: r.right() - 66, y: r.y + 9, w: 56, h: 22 }, version, p.f.small, p.pal.dim, DT_SINGLELINE | DT_VCENTER | 0x0002);
            let mut cx = r.x + 14;
            for (label, color, strong) in chips {
                let w = p.text_w(label, p.f.small);
                // plain text with a small dot for the state, so the list stays quiet
                p.disc(cx + 3, r.y + 43, 3, *color);
                p.text(Rect { x: cx + 12, y: r.y + 33, w: w + 4, h: 20 }, label, p.f.small, if *strong { *color } else { p.pal.dim }, DT_SINGLELINE | DT_VCENTER);
                cx += w + 28;
            }
        }
        win.hot(r, view, Act::Pick(i));
        y += 66;
    }
    if total == 0 {
        let msg = if win.tab == Tab::Browse {
            if win.busy { t("mgr.title_fetching") } else { t("mgr.catalog_empty") }
        } else {
            oxelis_i18n::tf("mgr.none_installed", &[&win.root.display()])
        };
        p.text(Rect { x: MARGIN, y: view.y + 8, w: LIST_W - 8, h: 120 }, &msg, p.f.small, p.pal.dim, DT_WORDBREAK);
    }
    win.list_h = total as i32 * 66;
    RestoreDC(p.dc, old);
    draw_scrollbar(p, view, win.list_h, win.list_scroll);
}

/// The right-hand side: title, text, the main button, then the form.
unsafe fn draw_detail(win: &mut Win, p: &P) {
    let view = Rect { x: LIST_W + 2 * MARGIN, y: HEADER_H + 1, w: WIN_W - LIST_W - 2 * MARGIN - 8, h: WIN_H - HEADER_H - 1 };
    let (x, width) = (view.x + 8, view.w - 32);
    let old = SaveDC(p.dc);
    IntersectClipRect(p.dc, view.x, view.y, view.right(), view.bottom());
    let mut y = view.y + 16 - win.doc_scroll;
    let browse = win.tab == Tab::Browse;
    // what is shown: name, version, author, description, and the main button
    let head: Option<Head> = if browse {
        win.online.as_ref().and_then(|o| o.get(win.sel_online)).map(|e| {
            let installed = win.items.iter().find_map(|i| i.manifest().filter(|m| m.id == e.id));
            let action = match installed {
                None => Some((t("mgr.install"), 0)),
                Some(m) if catalog::is_newer(&m.version, &e.version) => Some((t("mgr.update"), 0)),
                Some(_) => None,
            };
            let author = if e.author.is_empty() { t("mgr.unknown_author") } else { e.author.clone() };
            (e.name.clone(), e.version.clone(), format!("{author}\n{}", e.description), action, vec![(t(if e.tier == Tier::Official { "mgr.trust.official" } else { "mgr.trust.community" }), p.pal.active)])
        })
    } else {
        win.items.get(win.sel).and_then(|it| {
            it.manifest().map(|m| {
                let author = if m.author.is_empty() { t("mgr.unknown_author") } else { m.author.clone() };
                let label = match (&it.activation, it.found.trust) {
                    (Some(Activation::Active), _) => t("mgr.disable"),
                    (Some(Activation::Off), Trust::Official) => t("mgr.enable"),
                    _ => t("mgr.review_enable"),
                };
                let active = matches!(it.activation, Some(Activation::Active));
                let state_color = if active { 0x3DDC97 } else { p.pal.dim };
                (m.name.clone(), m.version.clone(), format!("{author}\n{}", m.description), Some((label, active as u32)), vec![(trust_label(it.found.trust), p.pal.active), (state_label(&it.activation), state_color)])
            })
        })
    };
    match head {
        None => {
            let empty = match win.tab {
                Tab::Browse => t("mgr.catalog_empty"),
                _ => String::new(),
            };
            if !empty.is_empty() {
                p.text(Rect { x, y: y + 20, w: width, h: 60 }, &empty, p.f.normal, p.pal.dim, DT_WORDBREAK);
            }
            win.doc_h = 0;
        }
        Some((name, version, body, action, chips)) => {
            p.text(Rect { x, y, w: width - 120, h: 32 }, &name, p.f.big, p.pal.text, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
            p.text(Rect { x: x + width - 110, y, w: 110, h: 32 }, &version, p.f.normal, p.pal.dim, DT_SINGLELINE | DT_VCENTER | 0x0002);
            y += 38;
            let mut cx = x;
            for (label, color) in &chips {
                cx += chip(p, cx, y, label, *color, false) + 8;
            }
            y += 34;
            let bh = p.text_h(&body, width, p.f.normal);
            p.text(Rect { x, y, w: width, h: bh }, &body, p.f.normal, p.pal.text, DT_WORDBREAK);
            y += bh + 16;
            if let Some((label, secondary)) = action {
                let bw = (p.text_w(&label, p.f.bold) + 48).max(140);
                let r = Rect { x, y, w: bw, h: 36 };
                let hovered = win.hover.is_some_and(|h| win.hots.get(h).is_some_and(|hot| matches!(hot.act, Act::Primary)));
                if secondary == 1 {
                    p.cut(r, if hovered { p.pal.hover } else { input_bg(&p.pal) }, p.pal.line, 6);
                    p.text(r, &label, p.f.bold, p.pal.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                } else {
                    p.cut(r, p.pal.active, p.pal.active, 6);
                    p.text(r, &label, p.f.bold, p.pal.on_active, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }
                win.hot(r, view, Act::Primary);
                y += 36 + 12;
            }
            let used = y - (view.y + 16 - win.doc_scroll);
            let h = draw_form(win, p, x, y, width, view);
            win.doc_h = used + h + 32;
        }
    }
    RestoreDC(p.dc, old);
    draw_scrollbar(p, view, win.doc_h + 16, win.doc_scroll);
}

unsafe fn draw_general(win: &mut Win, p: &P) {
    let view = Rect { x: 0, y: HEADER_H + 1, w: WIN_W, h: WIN_H - HEADER_H - 1 };
    let width = 720;
    let x = (WIN_W - width) / 2;
    let old = SaveDC(p.dc);
    IntersectClipRect(p.dc, view.x, view.y, view.right(), view.bottom());
    let h = draw_form(win, p, x, view.y + 16 - win.doc_scroll, width, view);
    win.doc_h = h + 48;
    RestoreDC(p.dc, old);
    draw_scrollbar(p, view, win.doc_h, win.doc_scroll);
}

unsafe fn draw_status(win: &mut Win, p: &P) {
    let width = 720;
    let x = (WIN_W - width) / 2;
    let mut y = HEADER_H + 28;
    p.text(Rect { x, y, w: width, h: 24 }, &t("mgr.s.title"), p.f.bold, p.pal.text, DT_SINGLELINE | DT_VCENTER);
    y += 28;
    p.text(Rect { x, y, w: width, h: 40 }, &t("mgr.s.desc"), p.f.small, p.pal.dim, DT_WORDBREAK);
    y += 54;
    // a header row, then a row per process
    for (i, label) in [t("mgr.s.process"), t("mgr.s.working"), t("mgr.s.private")].iter().enumerate() {
        let col = [0, 360, 540][i];
        p.text(Rect { x: x + col, y, w: 180, h: 22 }, label, p.f.small, p.pal.dim, DT_SINGLELINE | DT_VCENTER);
    }
    y += 24;
    p.fill(Rect { x, y, w: width, h: 1 }, p.pal.line);
    y += 6;
    let rows = win.mem.clone();
    for (name, m) in rows {
        p.text(Rect { x, y, w: 350, h: 32 }, &name, p.f.normal, p.pal.text, DT_SINGLELINE | DT_VCENTER);
        match m {
            Some((ws, private)) => {
                p.text(Rect { x: x + 360, y, w: 170, h: 32 }, &mb(ws), p.f.normal, p.pal.text, DT_SINGLELINE | DT_VCENTER);
                p.text(Rect { x: x + 540, y, w: 170, h: 32 }, &mb(private), p.f.normal, p.pal.text, DT_SINGLELINE | DT_VCENTER);
            }
            None => {
                p.text(Rect { x: x + 360, y, w: 340, h: 32 }, &t("mgr.s.not_running"), p.f.normal, p.pal.dim, DT_SINGLELINE | DT_VCENTER);
            }
        }
        y += 34;
        p.fill(Rect { x, y: y - 1, w: width, h: 1 }, p.pal.line);
    }
    y += 12;
    p.text(Rect { x, y, w: width, h: 60 }, &t("mgr.s.worker_note"), p.f.small, p.pal.dim, DT_WORDBREAK);
    y += 70;
    let r = Rect { x, y, w: 150, h: 34 };
    let hovered = win.hover.is_some_and(|h| win.hots.get(h).is_some_and(|hot| matches!(hot.act, Act::Refresh)));
    p.cut(r, if hovered { p.pal.hover } else { input_bg(&p.pal) }, if hovered { p.pal.active } else { p.pal.line }, 6);
    p.text(r, &t("mgr.s.refresh"), p.f.normal, p.pal.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    win.hot(r, Rect { x: 0, y: 0, w: WIN_W, h: WIN_H }, Act::Refresh);
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    WINDOW.with(|w| {
        let mut b = w.borrow_mut();
        let Some(win) = b.as_mut() else { return };
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let (cw, ch) = (rc.right.max(1), rc.bottom.max(1));
        let mem = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, cw, ch);
        let old = SelectObject(mem, bmp);
        SetMapMode(mem, MM_ISOTROPIC);
        SetWindowExtEx(mem, 96, 96, null_mut());
        SetViewportExtEx(mem, win.dpi, win.dpi, null_mut());
        let p = P { dc: mem, pal: win.pal, f: Fonts { normal: win.fonts.normal, small: win.fonts.small, bold: win.fonts.bold, big: win.fonts.big } };
        p.fill(Rect { x: 0, y: 0, w: WIN_W + 40, h: WIN_H + 40 }, p.pal.bg);
        win.hots.clear();
        match win.tab {
            Tab::Installed | Tab::Browse => {
                draw_list(win, &p);
                p.fill(Rect { x: LIST_W + MARGIN + 8, y: HEADER_H + 12, w: 1, h: WIN_H - HEADER_H - 24 }, p.pal.line);
                draw_detail(win, &p);
            }
            Tab::General => draw_general(win, &p),
            Tab::Status => draw_status(win, &p),
        }
        draw_header(win, &p);
        SetMapMode(mem, MM_TEXT);
        BitBlt(hdc, 0, 0, cw, ch, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
    });
    EndPaint(hwnd, &ps);
}

// ---- editing a text field ----------------------------------------------------------------------------

unsafe fn get_text(h: HWND) -> String {
    let n = GetWindowTextLengthW(h);
    if n <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; n as usize + 1];
    let got = GetWindowTextW(h, buf.as_mut_ptr(), n + 1);
    String::from_utf16_lossy(&buf[..got.max(0) as usize])
}

/// Finishes an input-method composition in the box: text that is still being composed is not in
/// the box yet, so reading the box would find it empty.
unsafe fn commit_ime(edit: HWND) {
    use windows_sys::Win32::UI::Input::Ime::{ImmGetContext, ImmNotifyIME, ImmReleaseContext, CPS_COMPLETE, NI_COMPOSITIONSTR};
    let himc = ImmGetContext(edit);
    if !himc.is_null() {
        ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_COMPLETE, 0);
        ImmReleaseContext(edit, himc);
    }
}

unsafe extern "system" fn edit_proc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    if msg == WM_KEYDOWN {
        let multi = windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongW(h, windows_sys::Win32::UI::WindowsAndMessaging::GWL_STYLE) as u32 & ES_MULTILINE as u32 != 0;
        let ctrl = windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x11) < 0;
        if wparam as u16 == VK_RETURN && (!multi || ctrl) {
            PostMessageW(windows_sys::Win32::UI::WindowsAndMessaging::GetParent(h), WM_EDIT_ENTER, 0, 0);
            return 0;
        }
        if wparam as u16 == VK_ESCAPE {
            PostMessageW(windows_sys::Win32::UI::WindowsAndMessaging::GetParent(h), WM_EDIT_ESC, 0, 0);
            return 0;
        }
    }
    DefSubclassProc(h, msg, wparam, lparam)
}

/// Puts a text box over field `i` (rectangle `r` in window logical coordinates).
unsafe fn begin_edit(win: &mut Win, i: usize, r: Rect) {
    end_edit(win, true);
    let def = &win.form.defs[i];
    let value = def.effective(win.form.values.get(&def.key));
    let k = |v: i32| v * win.dpi / 96;
    let mut style = WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32;
    match def.kind {
        SettingKind::Secret => style |= ES_PASSWORD as u32,
        SettingKind::Textarea => style = WS_CHILD | WS_VISIBLE | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32,
        _ => {}
    }
    let edit = CreateWindowExW(0, wide("EDIT").as_ptr(), wide(&oxelis_i18n::crlf(&value)).as_ptr(), style, k(r.x + 10), k(r.y + if def.kind == SettingKind::Textarea { 6 } else { 7 }), k(r.w - 20), k(r.h - if def.kind == SettingKind::Textarea { 12 } else { 14 }), win.hwnd, ID_EDIT as _, GetModuleHandleW(null()), null());
    if edit.is_null() {
        return;
    }
    SendMessageW(edit, WM_SETFONT, win.fonts.normal as WPARAM, 1);
    SetWindowSubclass(edit, Some(edit_proc), 1, 0);
    SetFocus(edit);
    SendMessageW(edit, 0x00B1, 0, -1); // EM_SETSEL: everything selected
    win.editing = Some(Editing { hwnd: edit, field: i });
    InvalidateRect(win.hwnd, null(), 0);
}

/// Ends editing; with `save`, the text becomes the field's value (a number or colour that is not
/// valid is refused and the old value stays).
unsafe fn end_edit(win: &mut Win, save: bool) {
    let Some(e) = win.editing.take() else { return };
    if save {
        commit_ime(e.hwnd);
    }
    let text = get_text(e.hwnd).replace("\r\n", "\n");
    windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(e.hwnd);
    InvalidateRect(win.hwnd, null(), 0);
    if !save || e.field >= win.form.defs.len() {
        return;
    }
    let def = win.form.defs[e.field].clone();
    let old = def.effective(win.form.values.get(&def.key));
    let cleaned = match def.kind {
        SettingKind::Number => form::clean_number(&def, &text),
        SettingKind::Color => form::clean_color(&text),
        _ => Some(text.trim().to_string()),
    };
    match cleaned {
        Some(v) if v != old => set_value(win, e.field, v),
        Some(_) => {}
        None => say(win, t("mgr.invalid_value")),
    }
}

// ---- input ---------------------------------------------------------------------------------------------

fn lparam_xy(l: LPARAM) -> (i32, i32) {
    ((l & 0xFFFF) as i16 as i32, ((l >> 16) & 0xFFFF) as i16 as i32)
}

unsafe fn pick_option(win: &Win, def: &SettingDef, r: Rect) -> Option<String> {
    let menu = CreatePopupMenu();
    let current = def.effective(win.form.values.get(&def.key));
    for (i, (value, label)) in def.options.iter().enumerate() {
        AppendMenuW(menu, MF_STRING | if *value == current { MF_CHECKED } else { 0 }, 5000 + i, wide(label).as_ptr());
    }
    let mut pt = POINT { x: r.x * win.dpi / 96, y: r.bottom() * win.dpi / 96 };
    ClientToScreen(win.hwnd, &mut pt);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, win.hwnd, null());
    DestroyMenu(menu);
    (cmd >= 5000).then(|| def.options.get(cmd as usize - 5000).map(|(v, _)| v.clone())).flatten()
}

unsafe fn pick_color(win: &Win, def: &SettingDef) -> Option<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::{ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW};
    let current = def.effective(win.form.values.get(&def.key));
    let rgb = form::color_rgb(&current);
    let mut custom = [0u32; 16];
    let mut cc: CHOOSECOLORW = std::mem::zeroed();
    cc.lStructSize = std::mem::size_of::<CHOOSECOLORW>() as u32;
    cc.hwndOwner = win.hwnd;
    cc.rgbResult = cr(rgb);
    cc.lpCustColors = custom.as_mut_ptr();
    cc.Flags = CC_RGBINIT | CC_FULLOPEN;
    (ChooseColorW(&mut cc) != 0).then(|| format!("#{:06X}", cr(cc.rgbResult)))
}

unsafe fn field_clicked(hwnd: HWND, i: usize, r: Rect) {
    enum Next {
        None,
        Edit(Rect),
        Folder,
        Reset,
    }
    let next = WINDOW.with(|w| {
        let mut b = w.borrow_mut();
        let Some(win) = b.as_mut() else { return Next::None };
        end_edit(win, true);
        let Some(def) = win.form.defs.get(i).cloned() else { return Next::None };
        let current = def.effective(win.form.values.get(&def.key));
        match def.kind {
            SettingKind::Toggle => set_value(win, i, form::toggled(&current)),
            SettingKind::Select => {
                if let Some(v) = pick_option(win, &def, r) {
                    if v != current {
                        set_value(win, i, v);
                        // the form's rows may appear or go with this value
                    }
                }
            }
            SettingKind::Color => {
                if let Some(v) = pick_color(win, &def) {
                    set_value(win, i, v);
                }
            }
            SettingKind::Button => {
                return match def.action.as_str() {
                    "folder" => Next::Folder,
                    "reset" => Next::Reset,
                    _ => Next::None,
                };
            }
            SettingKind::Text | SettingKind::Secret | SettingKind::Number | SettingKind::Textarea => return Next::Edit(r),
            _ => {}
        }
        InvalidateRect(win.hwnd, null(), 0);
        Next::None
    });
    match next {
        Next::Edit(r) => WINDOW.with(|w| {
            if let Some(win) = w.borrow_mut().as_mut() {
                begin_edit(win, i, r);
            }
        }),
        Next::Folder => {
            let root = WINDOW.with(|w| w.borrow().as_ref().map(|win| win.root.clone()));
            if let Some(root) = root {
                let _ = std::fs::create_dir_all(root.join("official"));
                ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(&root.to_string_lossy()).as_ptr(), null(), null(), SW_SHOWNORMAL);
            }
        }
        Next::Reset => {
            if confirm(hwnd, &t("mgr.reset_confirm")) {
                WINDOW.with(|w| {
                    if let Some(win) = w.borrow_mut().as_mut() {
                        reset_plugin(win);
                        InvalidateRect(win.hwnd, null(), 0);
                    }
                });
            }
        }
        Next::None => {}
    }
}

unsafe fn switch_tab(win: &mut Win, tab: Tab) {
    end_edit(win, true);
    win.tab = tab;
    win.hover = None;
    win.list_scroll = 0;
    win.config = appconfig::load(&win.root);
    if tab == Tab::Status {
        read_memory(win);
    }
    if tab == Tab::Installed {
        win.items = load_items(&win.root);
        win.sel = win.sel.min(win.items.len().saturating_sub(1));
    }
    if tab == Tab::Browse && win.online.is_none() {
        start_fetch(win);
    }
    rebuild_form(win);
    InvalidateRect(win.hwnd, null(), 0);
}

unsafe fn clicked(hwnd: HWND, act: Act, hot_r: Rect, track: Option<(i32, i32)>, x: i32) {
    match act {
        Act::Tab(tab) => WINDOW.with(|w| {
            if let Some(win) = w.borrow_mut().as_mut() {
                switch_tab(win, tab);
            }
        }),
        Act::Pick(i) => WINDOW.with(|w| {
            if let Some(win) = w.borrow_mut().as_mut() {
                end_edit(win, true);
                if win.tab == Tab::Browse {
                    win.sel_online = i;
                } else {
                    win.sel = i;
                }
                rebuild_form(win);
                InvalidateRect(win.hwnd, null(), 0);
            }
        }),
        Act::Primary => {
            if WINDOW.with(|w| w.borrow().as_ref().is_some_and(|win| win.tab == Tab::Browse)) {
                install_selected(hwnd);
            } else {
                toggle_selected(hwnd);
            }
        }
        Act::Refresh => WINDOW.with(|w| {
            if let Some(win) = w.borrow_mut().as_mut() {
                read_memory(win);
                InvalidateRect(win.hwnd, null(), 0);
            }
        }),
        Act::Field(i) => {
            // a slider starts a drag; the other controls act at once
            let slider = WINDOW.with(|w| {
                let mut b = w.borrow_mut();
                let win = b.as_mut()?;
                let def = win.form.defs.get(i)?.clone();
                if def.kind != SettingKind::Slider {
                    return None;
                }
                let (tx, tw) = track?;
                win.drag = Some((i, tx, tw));
                let v = form::slider_value(&def, tx, tw, x);
                win.form.values.insert(def.key.clone(), v);
                InvalidateRect(win.hwnd, null(), 0);
                Some(())
            });
            if slider.is_some() {
                SetCapture(hwnd);
            } else {
                // the control's own rectangle, in window coordinates, for the list and the text box
                let r = WINDOW.with(|w| w.borrow().as_ref().and_then(|win| win.hots.iter().find(|h| matches!(h.act, Act::Field(f) if f == i)).map(|h| h.r)));
                field_clicked(hwnd, i, r.unwrap_or(hot_r));
            }
        }
    }
}

fn window_palette(config: &AppConfig) -> Palette {
    match config.theme.as_str() {
        "light" => chrome::LIGHT,
        "dark" => chrome::DARK,
        _ => {
            // Windows' own choice: "apps use light theme"
            use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
            let mut data: u32 = 0;
            let mut size: u32 = 4;
            // SAFETY: reads one DWORD into a local
            let ok = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize").as_ptr(),
                    wide("AppsUseLightTheme").as_ptr(),
                    RRF_RT_REG_DWORD,
                    null_mut(),
                    &mut data as *mut u32 as *mut _,
                    &mut size,
                )
            };
            if ok == 0 && data == 0 { chrome::DARK } else if ok == 0 { chrome::LIGHT } else { chrome::DARK }
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_LBUTTONDOWN => {
            let (px, py) = lparam_xy(lparam);
            let hit = WINDOW.with(|w| {
                let mut b = w.borrow_mut();
                let win = b.as_mut()?;
                let (x, y) = (px * 96 / win.dpi, py * 96 / win.dpi);
                // a click outside the text box finishes the edit (the box also does it when it loses focus)
                let found = win.hots.iter().rev().find(|h| x >= h.r.x && x < h.r.right() && y >= h.r.y && y < h.r.bottom()).map(|h| (h.act.clone(), h.r, h.track, x));
                if found.is_none() {
                    end_edit(win, true);
                }
                found
            });
            if let Some((act, r, track, x)) = hit {
                clicked(hwnd, act, r, track, x);
            }
            0
        }
        WM_MOUSEMOVE => {
            let (px, py) = lparam_xy(lparam);
            WINDOW.with(|w| {
                let mut b = w.borrow_mut();
                let Some(win) = b.as_mut() else { return };
                let (x, y) = (px * 96 / win.dpi, py * 96 / win.dpi);
                if let Some((i, tx, tw)) = win.drag {
                    if let Some(def) = win.form.defs.get(i).cloned() {
                        let v = form::slider_value(&def, tx, tw, x);
                        win.form.values.insert(def.key.clone(), v);
                        InvalidateRect(hwnd, null(), 0);
                    }
                    return;
                }
                let now = win.hots.iter().rposition(|h| x >= h.r.x && x < h.r.right() && y >= h.r.y && y < h.r.bottom());
                if now != win.hover {
                    win.hover = now;
                    InvalidateRect(hwnd, null(), 0);
                }
            });
            0
        }
        WM_LBUTTONUP => {
            WINDOW.with(|w| {
                let mut b = w.borrow_mut();
                let Some(win) = b.as_mut() else { return };
                if let Some((i, _, _)) = win.drag.take() {
                    ReleaseCapture();
                    let key = win.form.defs[i].key.clone();
                    let v = win.form.values.get(&key).cloned().unwrap_or_default();
                    set_value(win, i, v);
                }
            });
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xFFFF) as i16 as i32;
            WINDOW.with(|w| {
                let mut b = w.borrow_mut();
                let Some(win) = b.as_mut() else { return };
                end_edit(win, true);
                let mut pt = POINT { x: (lparam & 0xFFFF) as i16 as i32, y: ((lparam >> 16) & 0xFFFF) as i16 as i32 };
                windows_sys::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
                let x = pt.x * 96 / win.dpi;
                let on_list = matches!(win.tab, Tab::Installed | Tab::Browse) && x < LIST_W + MARGIN + 8;
                let step = -delta * 60 / 120;
                if on_list {
                    let max = (win.list_h - (WIN_H - HEADER_H - 24)).max(0);
                    win.list_scroll = (win.list_scroll + step).clamp(0, max);
                } else {
                    let max = (win.doc_h - (WIN_H - HEADER_H)).max(0);
                    win.doc_scroll = (win.doc_scroll + step).clamp(0, max);
                }
                InvalidateRect(hwnd, null(), 0);
            });
            0
        }
        WM_COMMAND => {
            // the text box lost the focus: what is typed counts
            if (wparam & 0xFFFF) == ID_EDIT && ((wparam >> 16) & 0xFFFF) as u32 == EN_KILLFOCUS {
                WINDOW.with(|w| {
                    if let Some(win) = w.borrow_mut().as_mut() {
                        end_edit(win, true);
                    }
                });
            }
            0
        }
        WM_CTLCOLOREDIT => WINDOW.with(|w| {
            let b = w.borrow();
            let Some(win) = b.as_ref() else { return 0 };
            SetTextColor(wparam as HDC, cr(win.pal.text));
            SetBkColor(wparam as HDC, cr(input_bg(&win.pal)));
            win.input_brush as LRESULT
        }),
        WM_EDIT_ENTER => {
            WINDOW.with(|w| {
                if let Some(win) = w.borrow_mut().as_mut() {
                    end_edit(win, true);
                }
            });
            0
        }
        WM_EDIT_ESC => {
            WINDOW.with(|w| {
                if let Some(win) = w.borrow_mut().as_mut() {
                    end_edit(win, false);
                }
            });
            0
        }
        WM_TIMER => {
            KillTimer(hwnd, wparam);
            WINDOW.with(|w| {
                let mut b = w.borrow_mut();
                let Some(win) = b.as_mut() else { return };
                if wparam == TIMER_STATUS {
                    win.status.clear();
                } else if wparam == TIMER_HOTKEY {
                    // the daemon has had time to answer: say which hotkey it holds now
                    let active = std::fs::read_to_string(win.root.join("hotkey-active.txt")).unwrap_or_default();
                    let wanted = win.config.hotkey.replace(' ', "");
                    let msg = if active.trim().is_empty() {
                        t("mgr.g.hotkey_none")
                    } else if wanted.is_empty() || active.trim().eq_ignore_ascii_case(&wanted) {
                        oxelis_i18n::tf("mgr.g.hotkey_active", &[&active.trim()])
                    } else {
                        oxelis_i18n::tf("mgr.g.hotkey_other", &[&wanted, &active.trim()])
                    };
                    win.status = msg;
                    SetTimer(hwnd, TIMER_STATUS, 6000, None);
                    if win.tab == Tab::General {
                        let scroll = win.doc_scroll;
                        rebuild_form(win);
                        win.doc_scroll = scroll;
                    }
                }
                InvalidateRect(hwnd, null(), 0);
            });
            0
        }
        WM_INDEX_DONE => {
            // SAFETY: the pointer was leaked by `post` for this message and is delivered once
            let result = *Box::from_raw(lparam as *mut Result<Vec<Entry>, String>);
            WINDOW.with(|w| {
                let mut b = w.borrow_mut();
                let Some(win) = b.as_mut() else { return };
                win.busy = false;
                match result {
                    Ok(entries) => {
                        win.online = Some(entries);
                        win.status.clear();
                        win.sel_online = 0;
                        rebuild_form(win);
                    }
                    Err(e) => {
                        win.online = Some(Vec::new());
                        say(win, e);
                    }
                }
                InvalidateRect(hwnd, null(), 0);
            });
            0
        }
        WM_INSTALL_DONE => {
            // SAFETY: as above
            let (entry, outcome) = *Box::from_raw(lparam as *mut (Entry, Result<(), String>));
            WINDOW.with(|w| {
                let mut b = w.borrow_mut();
                let Some(win) = b.as_mut() else { return };
                win.busy = false;
                match outcome {
                    Ok(()) => {
                        win.items = load_items(&win.root);
                        rebuild_form(win);
                        say(win, oxelis_i18n::tf("mgr.installed_msg", &[&entry.name, &entry.version, &t(if entry.tier == Tier::Official { "mgr.installed_official" } else { "mgr.installed_community" })]));
                    }
                    Err(e) => say(win, oxelis_i18n::tf("mgr.install_failed", &[&e])),
                }
                InvalidateRect(hwnd, null(), 0);
            });
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Opens the manager on `page` (`installed`, `browse`, `general`, `status`) and returns when it is
/// closed.
pub fn run(page: &str) -> Result<(), String> {
    let root = plugins_root();
    // SAFETY: plain Win32 window creation on this thread; every handle is used on this thread only
    unsafe {
        let hinst = GetModuleHandleW(null());
        let dpi = GetDpiForSystem().max(96) as i32;
        let class = wide("OxelisPluginManager");
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        wc.hIcon = windows_sys::Win32::UI::WindowsAndMessaging::LoadIconW(hinst, std::ptr::without_provenance::<u16>(1));
        RegisterClassW(&wc);
        let face = wide("Microsoft YaHei UI");
        let font = |h: i32, weight: i32| CreateFontW(-h, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr());
        let fonts = Fonts { normal: font(15, 400), small: font(13, 400), bold: font(15, 700), big: font(22, 700) };
        let config = appconfig::load(&root);
        let pal = window_palette(&config);
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut outer = RECT { left: 0, top: 0, right: WIN_W * dpi / 96, bottom: WIN_H * dpi / 96 };
        AdjustWindowRectEx(&mut outer, style, 0, 0);
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide(&window_title()).as_ptr(), style, CW_USEDEFAULT, CW_USEDEFAULT, outer.right - outer.left, outer.bottom - outer.top, null_mut(), null_mut(), hinst, null());
        if hwnd.is_null() {
            return Err("cannot create the manager window".into());
        }
        let tab = match page {
            "browse" => Tab::Browse,
            "general" => Tab::General,
            "status" => Tab::Status,
            _ => Tab::Installed,
        };
        let input_brush = CreateSolidBrush(cr(input_bg(&pal))) as HGDIOBJ;
        let mut win = Win {
            root: root.clone(),
            hwnd,
            dpi,
            fonts,
            pal,
            tab,
            items: load_items(&root),
            online: None,
            sel: 0,
            sel_online: 0,
            list_scroll: 0,
            doc_scroll: 0,
            list_h: 0,
            doc_h: 0,
            form: Form { defs: Vec::new(), values: HashMap::new(), target: Target::None },
            hots: Vec::new(),
            hover: None,
            editing: None,
            drag: None,
            status: String::new(),
            busy: false,
            config,
            mem: Vec::new(),
            input_brush,
        };
        if tab == Tab::Status {
            read_memory(&mut win);
        }
        if tab == Tab::Browse {
            start_fetch(&mut win);
        }
        rebuild_form(&mut win);
        WINDOW.with(|w| *w.borrow_mut() = Some(win));
        ShowWindow(hwnd, SW_SHOW);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        WINDOW.with(|w| {
            if let Some(win) = w.borrow_mut().take() {
                for f in [win.fonts.normal, win.fonts.small, win.fonts.bold, win.fonts.big] {
                    DeleteObject(f);
                }
                DeleteObject(win.input_brush);
            }
        });
    }
    Ok(())
}
