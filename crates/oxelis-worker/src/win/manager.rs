//! The plugin manager window (tray menu, "插件"): the installed plugins, switching them on and
//! off, confirming the permissions of community plugins, and their settings (API keys and so on).
//! Plain Win32 controls: nothing is drawn by hand, so the window costs next to nothing and looks
//! like the rest of Windows.

use super::translate::plugins_root;
use oxelis_plugins::catalog::{self, Entry, Tier};
use oxelis_plugins::{scan, unsaved_keys, write_settings, read_settings, Activation, Found, Manifest, State, Trust};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateFontW, DeleteObject, GetSysColorBrush, CLEARTYPE_QUALITY, COLOR_BTNFACE, DEFAULT_CHARSET, HFONT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetWindowTextLengthW, GetWindowTextW,
    LoadCursorW, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW, SetWindowTextW, ShowWindow, TranslateMessage,
    BS_PUSHBUTTON, CW_USEDEFAULT, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY, IDC_ARROW, IDYES, LBN_SELCHANGE,
    LB_ADDSTRING, LB_GETCURSEL, LB_RESETCONTENT, LB_SETCURSEL, MB_ICONQUESTION, MB_YESNO, MSG, SW_HIDE, SW_SHOW, SW_SHOWNORMAL, WM_CLOSE,
    WM_APP, WM_COMMAND, WM_DESTROY, WM_SETFONT, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL, LBS_NOTIFY,
};

const ID_LIST: usize = 100;
const ID_TOGGLE: usize = 101;
const ID_SAVE: usize = 102;
const ID_OPEN: usize = 103;
const ID_CLOSE: usize = 104;
const ID_BROWSE: usize = 106;
/// Posted by the download threads: the catalog arrived / an install finished.
const WM_INDEX_DONE: u32 = WM_APP + 1;
const WM_INSTALL_DONE: u32 = WM_APP + 2;
/// Setting rows the window has room for.
const ROWS: usize = 6;
/// Message to a text box: show every character as this one (0 = show them as they are).
const EM_SETPASSWORDCHAR: u32 = 0x00CC;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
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

struct Window {
    root: PathBuf,
    main: HWND,
    list: HWND,
    info: HWND,
    toggle: HWND,
    save: HWND,
    labels: [HWND; ROWS],
    edits: [HWND; ROWS],
    font: HFONT,
    items: Vec<Item>,
    /// Browsing the signed catalog instead of the installed plugins.
    online: Option<Vec<Entry>>,
    browse: HWND,
}

thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
}

/// The window title, with the build that is running.
fn window_title() -> String {
    format!("{}  [{}]", oxelis_i18n::t("mgr.title"), env!("OXELIS_BUILD"))
}

fn trust_label(t: Trust) -> String {
    oxelis_i18n::t(match t {
        Trust::Official => "mgr.trust.official",
        Trust::Community => "mgr.trust.community",
        Trust::Dev => "mgr.trust.dev",
    })
}

fn state_label(a: &Option<Activation>) -> String {
    oxelis_i18n::t(match a {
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

fn list_label(it: &Item) -> String {
    match it.manifest() {
        Some(m) => format!("{}   [{}]   {}", m.name, trust_label(it.found.trust), state_label(&it.activation)),
        None => oxelis_i18n::tf("mgr.list.invalid", &[&it.found.dir.file_name().and_then(|n| n.to_str()).unwrap_or("?")]),
    }
}

fn permissions_text(m: &Manifest) -> String {
    let mut lines: Vec<String> = Vec::new();
    if !m.permissions.net.is_empty() {
        lines.push(oxelis_i18n::tf("mgr.perm.net", &[&m.permissions.net.join(&oxelis_i18n::t("mgr.list_sep"))]));
    }
    for key in &m.permissions.net_from_settings {
        let label = m.settings.iter().find(|s| &s.key == key).map_or(key.as_str(), |s| s.label.as_str());
        lines.push(oxelis_i18n::tf("mgr.perm.net_setting", &[&label]));
    }
    if m.permissions.clipboard {
        lines.push(oxelis_i18n::t("mgr.perm.clipboard"));
    }
    if m.permissions.ml {
        lines.push(oxelis_i18n::t("mgr.perm.ml"));
    }
    if lines.is_empty() {
        lines.push(oxelis_i18n::t("mgr.perm.none"));
    }
    lines.join("\n")
}

/// "Uses the work of others" lines, with the owners' own names.
fn credits_text(credits: &[oxelis_plugins::Credit]) -> String {
    if credits.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = credits.iter().map(|c| format!("  · {} — {} ({}) {}", c.name, c.by, c.license, c.url)).collect();
    oxelis_i18n::tf("mgr.credits", &[&lines.join("\n")])
}

fn details(it: &Item) -> String {
    match (&it.found.manifest, it.manifest()) {
        (Err(e), _) => oxelis_i18n::tf("mgr.load_error", &[e, &it.found.dir.display()]),
        (_, Some(m)) => {
            let trust = match it.found.trust {
                Trust::Official => oxelis_i18n::t("mgr.about.official"),
                Trust::Community => oxelis_i18n::t("mgr.about.community"),
                Trust::Dev => oxelis_i18n::t("mgr.about.dev"),
            };
            let author = if m.author.is_empty() { oxelis_i18n::t("mgr.unknown_author") } else { m.author.clone() };
            oxelis_i18n::tf("mgr.details", &[&m.name, &m.version, &author, &m.description, &trust, &permissions_text(m), &credits_text(&m.credits), &it.found.dir.display()])
        }
        _ => String::new(),
    }
}

unsafe fn set_text(h: HWND, s: &str) {
    SetWindowTextW(h, wide(&oxelis_i18n::crlf(s)).as_ptr());
    // a long text starts at its top, whatever was scrolled before (EM_SETSEL 0,0 and EM_SCROLLCARET are
    // ignored by controls that are not edit boxes)
    SendMessageW(h, 0x00B1, 0, 0);
    SendMessageW(h, 0x00B7, 0, 0);
}

unsafe fn get_text(h: HWND) -> String {
    let n = GetWindowTextLengthW(h);
    if n <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; n as usize + 1];
    let got = GetWindowTextW(h, buf.as_mut_ptr(), n + 1);
    String::from_utf16_lossy(&buf[..got.max(0) as usize])
}

unsafe fn control(class: &str, text: &str, style: u32, (x, y, w, h): (i32, i32, i32, i32), parent: HWND, id: usize, font: HFONT) -> HWND {
    let hinst = GetModuleHandleW(null());
    let c = CreateWindowExW(0, wide(class).as_ptr(), wide(text).as_ptr(), WS_CHILD | WS_VISIBLE | style, x, y, w, h, parent, id as _, hinst, null());
    SendMessageW(c, WM_SETFONT, font as WPARAM, 1);
    c
}

unsafe fn refresh(win: &mut Window, keep: Option<usize>) {
    win.items = load_items(&win.root);
    SendMessageW(win.list, LB_RESETCONTENT, 0, 0);
    for it in &win.items {
        SendMessageW(win.list, LB_ADDSTRING, 0, wide(&list_label(it)).as_ptr() as LPARAM);
    }
    match keep.filter(|&k| k < win.items.len()).or(if win.items.is_empty() { None } else { Some(0) }) {
        Some(k) => {
            SendMessageW(win.list, LB_SETCURSEL, k, 0);
        }
        None => {
            SendMessageW(win.list, LB_SETCURSEL, usize::MAX, 0);
        }
    }
    show_selected(win);
}

fn selected(win: &Window) -> Option<usize> {
    // SAFETY: plain message to our own list box
    let k = unsafe { SendMessageW(win.list, LB_GETCURSEL, 0, 0) };
    let len = win.online.as_ref().map_or(win.items.len(), Vec::len);
    (k >= 0).then_some(k as usize).filter(|&k| k < len)
}

/// What the catalog says about an entry next to what is installed.
fn online_label(e: &Entry, items: &[Item]) -> String {
    let tier = oxelis_i18n::t(if e.tier == Tier::Official { "mgr.trust.official" } else { "mgr.trust.community" });
    let installed = items.iter().find_map(|i| i.manifest().filter(|m| m.id == e.id));
    let state = match installed {
        None => oxelis_i18n::t("mgr.online.not_installed"),
        Some(m) if catalog::is_newer(&m.version, &e.version) => oxelis_i18n::tf("mgr.online.update", &[&m.version]),
        Some(_) => oxelis_i18n::t("mgr.online.installed"),
    };
    format!("{}  {}   [{tier}]   {state}", e.name, e.version)
}

fn online_details(e: &Entry) -> String {
    let who = oxelis_i18n::t(if e.tier == Tier::Official { "mgr.online.official" } else { "mgr.online.community" });
    let net = if e.net.is_empty() { oxelis_i18n::t("mgr.online.no_net") } else { oxelis_i18n::tf("mgr.online.net", &[&e.net.join(&oxelis_i18n::t("mgr.list_sep"))]) };
    let author = if e.author.is_empty() { oxelis_i18n::t("mgr.unknown_author") } else { e.author.clone() };
    oxelis_i18n::tf("mgr.online.details", &[&e.name, &e.version, &author, &e.description, &who, &net, &credits_text(&e.credits), &(e.size / 1024 + 1), &e.sha256])
}

unsafe fn fill_online(win: &mut Window, keep: Option<usize>) {
    SendMessageW(win.list, LB_RESETCONTENT, 0, 0);
    if let Some(entries) = &win.online {
        for e in entries {
            SendMessageW(win.list, LB_ADDSTRING, 0, wide(&online_label(e, &win.items)).as_ptr() as LPARAM);
        }
        let k = keep.filter(|&k| k < entries.len()).or(if entries.is_empty() { None } else { Some(0) });
        SendMessageW(win.list, LB_SETCURSEL, k.unwrap_or(usize::MAX), 0);
    }
    show_selected(win);
}

/// Downloads and checks the signed index.
fn fetch_index() -> Result<Vec<Entry>, String> {
    use oxelis_translate::Http;
    let bytes = super::http::WinHttp.request("GET", catalog::INDEX_URL, &[], None).map_err(|e| oxelis_i18n::tf("mgr.catalog_error", &[&e]))?;
    let text = String::from_utf8(bytes).map_err(|_| oxelis_i18n::t("mgr.catalog_not_text"))?;
    catalog::parse_index(&text, catalog::MEADOW_KEY.trim())
}

unsafe fn browse(parent: HWND) {
    let online = WINDOW.with(|w| w.borrow().as_ref().map(|win| win.online.is_some()));
    if online == Some(true) {
        // back to the installed plugins
        WINDOW.with(|w| {
            if let Some(win) = w.borrow_mut().as_mut() {
                win.online = None;
                set_text(win.browse, &oxelis_i18n::t("mgr.browse"));
                refresh(win, None);
            }
        });
        return;
    }
    set_text(parent, &oxelis_i18n::t("mgr.title_fetching"));
    set_busy(true);
    let hwnd = parent as isize;
    std::thread::spawn(move || post(hwnd, WM_INDEX_DONE, fetch_index()));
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

/// Greys the buttons that start a download while one is running.
unsafe fn set_busy(busy: bool) {
    WINDOW.with(|w| {
        if let Some(win) = w.borrow().as_ref() {
            EnableWindow(win.browse, (!busy) as i32);
            EnableWindow(win.toggle, (!busy) as i32);
        }
    });
}

unsafe fn index_arrived(parent: HWND, result: Result<Vec<Entry>, String>) {
    set_text(parent, &window_title());
    set_busy(false);
    match result {
        Ok(entries) => WINDOW.with(|w| {
            if let Some(win) = w.borrow_mut().as_mut() {
                win.online = Some(entries);
                set_text(win.browse, &oxelis_i18n::t("mgr.back"));
                fill_online(win, None);
            }
        }),
        Err(e) => {
            MessageBoxW(parent, wide(&e).as_ptr(), wide(&oxelis_i18n::t("mgr.title")).as_ptr(), 0);
        }
    }
}

unsafe fn install_arrived(parent: HWND, entry: Entry, outcome: Result<(), String>) {
    set_text(parent, &window_title());
    set_busy(false);
    match outcome {
        Ok(()) => WINDOW.with(|w| {
            if let Some(win) = w.borrow_mut().as_mut() {
                win.items = load_items(&win.root);
                let keep = selected(win);
                fill_online(win, keep);
                set_text(win.info, &oxelis_i18n::tf("mgr.installed_msg", &[&entry.name, &entry.version, &oxelis_i18n::t(if entry.tier == Tier::Official { "mgr.installed_official" } else { "mgr.installed_community" })]));
            }
        }),
        Err(e) => {
            MessageBoxW(parent, wide(&oxelis_i18n::tf("mgr.install_failed", &[&e])).as_ptr(), wide(&oxelis_i18n::t("mgr.title")).as_ptr(), 0);
        }
    }
}

unsafe fn install_selected(parent: HWND) {
    use oxelis_translate::Http;
    let picked = WINDOW.with(|w| {
        let b = w.borrow();
        let win = b.as_ref()?;
        let e = win.online.as_ref()?.get(selected(win)?)?.clone();
        Some((e, win.root.clone()))
    });
    let Some((entry, root)) = picked else { return };
    if entry.tier == Tier::Community {
        let net = if entry.net.is_empty() { oxelis_i18n::t("mgr.online.no_net") } else { oxelis_i18n::tf("mgr.online.net", &[&entry.net.join(&oxelis_i18n::t("mgr.list_sep"))]) };
        let text = oxelis_i18n::tf("mgr.confirm_install", &[&entry.name, &entry.version, &entry.author, &net]);
        if !confirm(parent, &text) {
            return;
        }
    }
    set_text(parent, &oxelis_i18n::t("mgr.title_downloading"));
    set_busy(true);
    let hwnd = parent as isize;
    std::thread::spawn(move || {
        let outcome = super::http::WinHttp.request("GET", &entry.url, &[], None).and_then(|bytes| catalog::install(&root, &entry, &bytes)).map(|_| ());
        post(hwnd, WM_INSTALL_DONE, (entry, outcome));
    });
}

unsafe fn show_selected(win: &Window) {
    if let Some(entries) = &win.online {
        for i in 0..ROWS {
            ShowWindow(win.labels[i], SW_HIDE);
            ShowWindow(win.edits[i], SW_HIDE);
        }
        ShowWindow(win.save, SW_HIDE);
        match selected(win).and_then(|k| entries.get(k)) {
            Some(e) => {
                set_text(win.info, &online_details(e));
                let installed = win.items.iter().find_map(|i| i.manifest().filter(|m| m.id == e.id));
                let label = match installed {
                    None => Some(oxelis_i18n::t("mgr.install")),
                    Some(m) if catalog::is_newer(&m.version, &e.version) => Some(oxelis_i18n::t("mgr.update")),
                    Some(_) => None,
                };
                match label {
                    Some(l) => {
                        set_text(win.toggle, &l);
                        ShowWindow(win.toggle, SW_SHOW);
                    }
                    None => {
                        ShowWindow(win.toggle, SW_HIDE);
                    }
                }
            }
            None => {
                set_text(win.info, &oxelis_i18n::t("mgr.catalog_empty"));
                ShowWindow(win.toggle, SW_HIDE);
            }
        }
        return;
    }
    let Some(k) = selected(win) else {
        set_text(win.info, &oxelis_i18n::tf("mgr.none_installed", &[&win.root.display()]));
        for i in 0..ROWS {
            ShowWindow(win.labels[i], SW_HIDE);
            ShowWindow(win.edits[i], SW_HIDE);
        }
        ShowWindow(win.toggle, SW_HIDE);
        ShowWindow(win.save, SW_HIDE);
        return;
    };
    let it = &win.items[k];
    set_text(win.info, &details(it));
    let manifest = it.manifest();
    ShowWindow(win.toggle, if manifest.is_some() { SW_SHOW } else { SW_HIDE });
    if let (Some(m), Some(a)) = (manifest, &it.activation) {
        let text = match (a, it.found.trust) {
            (Activation::Active, _) => oxelis_i18n::t("mgr.disable"),
            (Activation::Off, Trust::Official) => oxelis_i18n::t("mgr.enable"),
            (_, _) => oxelis_i18n::t("mgr.review_enable"),
        };
        set_text(win.toggle, &text);
        let _ = m;
    }
    let values = manifest.map(|m| read_settings(&win.root, &m.id)).unwrap_or_default();
    let settings = manifest.map(|m| m.settings.as_slice()).unwrap_or(&[]);
    for i in 0..ROWS {
        match settings.get(i) {
            Some(s) => {
                set_text(win.labels[i], &s.label);
                set_text(win.edits[i], values.get(&s.key).map(String::as_str).unwrap_or(""));
                // a secret shows as dots
                SendMessageW(win.edits[i], EM_SETPASSWORDCHAR, if s.secret { 0x25CF } else { 0 }, 0);
                ShowWindow(win.labels[i], SW_SHOW);
                ShowWindow(win.edits[i], SW_SHOW);
            }
            None => {
                ShowWindow(win.labels[i], SW_HIDE);
                ShowWindow(win.edits[i], SW_HIDE);
            }
        }
    }
    ShowWindow(win.save, if settings.is_empty() { SW_HIDE } else { SW_SHOW });
}

/// Asks the user to confirm the permissions of the plugin described by `text`.
unsafe fn confirm(parent: HWND, text: &str) -> bool {
    MessageBoxW(parent, wide(&oxelis_i18n::crlf(text)).as_ptr(), wide(&oxelis_i18n::t("mgr.confirm_title")).as_ptr(), MB_YESNO | MB_ICONQUESTION) == IDYES
}

fn confirmation_text(m: &Manifest, trust: Trust) -> String {
    oxelis_i18n::tf("mgr.confirm_text", &[&m.name, &trust_label(trust), &permissions_text(m)])
}

unsafe fn toggle(parent: HWND) {
    // what is selected, read without keeping the window state borrowed: the question below runs a
    // message loop of its own
    let picked = WINDOW.with(|w| {
        let b = w.borrow();
        let win = b.as_ref()?;
        let k = selected(win)?;
        let it = &win.items[k];
        Some((k, it.manifest()?.clone(), it.found.trust, matches!(it.activation, Some(Activation::Active)), win.root.clone()))
    });
    let Some((k, manifest, trust, active, root)) = picked else { return };
    let mut state = State::load(&root);
    if active {
        state.disable(&manifest, trust);
    } else if trust == Trust::Official || confirm(parent, &confirmation_text(&manifest, trust)) {
        state.enable(&manifest, trust);
    } else {
        return; // the user said no
    }
    if let Err(e) = state.save(&root) {
        MessageBoxW(parent, wide(&oxelis_i18n::tf("mgr.save_failed", &[&e])).as_ptr(), wide(&oxelis_i18n::t("mgr.title")).as_ptr(), 0);
    }
    WINDOW.with(|w| {
        if let Some(win) = w.borrow_mut().as_mut() {
            refresh(win, Some(k));
        }
    });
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

unsafe fn save_settings(parent: HWND) {
    // what is in the boxes now, wherever the keyboard focus is
    WINDOW.with(|w| {
        if let Some(win) = w.borrow().as_ref() {
            for e in win.edits {
                commit_ime(e);
            }
        }
    });
    let outcome = WINDOW.with(|w| -> Option<Result<usize, String>> {
        let b = w.borrow();
        let win = b.as_ref()?;
        let m = win.items[selected(win)?].manifest()?.clone();
        let keys: Vec<String> = m.settings.iter().take(ROWS).map(|s| s.key.clone()).collect();
        let values: HashMap<String, String> = keys.iter().enumerate().map(|(i, k)| (k.clone(), get_text(win.edits[i]))).collect();
        let secret: Vec<String> = m.settings.iter().filter(|s| s.secret).map(|s| s.key.clone()).collect();
        Some(write_settings(&win.root, &m.id, &keys, &secret, &values).and_then(|_| {
            // read the file again: the window says "saved" only when the values are really there
            let lost = unsaved_keys(&keys, &values, &read_settings(&win.root, &m.id));
            if lost.is_empty() {
                Ok(values.values().filter(|v| !v.trim().is_empty()).count())
            } else {
                Err(oxelis_i18n::tf("mgr.save_mismatch", &[&lost.join(", ")]))
            }
        }))
    });
    match outcome {
        Some(Ok(n)) => set_text(parent, &oxelis_i18n::tf("mgr.title_saved_n", &[&n])),
        Some(Err(e)) => {
            MessageBoxW(parent, wide(&oxelis_i18n::tf("mgr.save_failed", &[&e])).as_ptr(), wide(&oxelis_i18n::t("mgr.title")).as_ptr(), 0);
        }
        None => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let (id, code) = (wparam & 0xFFFF, (wparam >> 16) & 0xFFFF);
            match id {
                ID_LIST if code as u32 == LBN_SELCHANGE => WINDOW.with(|w| {
                    if let Some(win) = w.borrow().as_ref() {
                        show_selected(win);
                    }
                }),
                ID_TOGGLE => {
                    if WINDOW.with(|w| w.borrow().as_ref().is_some_and(|win| win.online.is_some())) {
                        install_selected(hwnd)
                    } else {
                        toggle(hwnd)
                    }
                }
                ID_BROWSE => browse(hwnd),
                ID_SAVE => save_settings(hwnd),
                ID_OPEN => {
                    let root = WINDOW.with(|w| w.borrow().as_ref().map(|win| win.root.clone()));
                    if let Some(root) = root {
                        let _ = std::fs::create_dir_all(root.join("official"));
                        ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(&root.to_string_lossy()).as_ptr(), null(), null(), SW_SHOWNORMAL);
                    }
                }
                ID_CLOSE => {
                    DestroyWindow(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_INDEX_DONE => {
            // SAFETY: the pointer was leaked by `post` for this message and is delivered once
            let result = *Box::from_raw(lparam as *mut Result<Vec<Entry>, String>);
            index_arrived(hwnd, result);
            0
        }
        WM_INSTALL_DONE => {
            // SAFETY: as above
            let (entry, outcome) = *Box::from_raw(lparam as *mut (Entry, Result<(), String>));
            install_arrived(hwnd, entry, outcome);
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

/// Opens the manager and returns when it is closed.
pub fn run() -> Result<(), String> {
    let root = plugins_root();
    // SAFETY: plain Win32 window creation on this thread; every handle is used on this thread only
    unsafe {
        let hinst = GetModuleHandleW(null());
        let dpi = GetDpiForSystem().max(96) as i32;
        let sc = |v: i32| v * dpi / 96;
        let class = wide("OxelisPluginManager");
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        wc.hbrBackground = GetSysColorBrush(COLOR_BTNFACE);
        RegisterClassW(&wc);
        let font = CreateFontW(-sc(15), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, wide("Microsoft YaHei UI").as_ptr());
        let main = CreateWindowExW(
            0,
            class.as_ptr(),
            wide(&window_title()).as_ptr(),
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            sc(820),
            sc(660),
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        if main.is_null() {
            return Err("cannot create the plugin manager window".into());
        }
        let list = control("LISTBOX", "", LBS_NOTIFY as u32 | WS_BORDER | WS_VSCROLL | WS_TABSTOP, (sc(12), sc(12), sc(300), sc(520)), main, ID_LIST, font);
        let info = control("EDIT", "", (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32 | WS_BORDER | WS_VSCROLL, (sc(324), sc(12), sc(470), sc(300)), main, 105, font);
        let toggle_btn = control("BUTTON", &oxelis_i18n::t("mgr.enable"), BS_PUSHBUTTON as u32 | WS_TABSTOP, (sc(324), sc(320), sc(310), sc(30)), main, ID_TOGGLE, font);
        let mut labels = [null_mut(); ROWS];
        let mut edits = [null_mut(); ROWS];
        for i in 0..ROWS {
            let y = sc(362 + 28 * i as i32);
            labels[i] = control("STATIC", "", 0, (sc(324), y + sc(3), sc(170), sc(22)), main, 200 + 2 * i, font);
            edits[i] = control("EDIT", "", ES_AUTOHSCROLL as u32 | WS_BORDER | WS_TABSTOP, (sc(498), y, sc(296), sc(24)), main, 201 + 2 * i, font);
        }
        let save = control("BUTTON", &oxelis_i18n::t("mgr.save_settings"), BS_PUSHBUTTON as u32 | WS_TABSTOP, (sc(324), sc(548), sc(170), sc(30)), main, ID_SAVE, font);
        control("BUTTON", &oxelis_i18n::t("mgr.open_folder"), BS_PUSHBUTTON as u32 | WS_TABSTOP, (sc(12), sc(548), sc(170), sc(30)), main, ID_OPEN, font);
        control("BUTTON", &oxelis_i18n::t("mgr.close"), BS_PUSHBUTTON as u32 | WS_TABSTOP, (sc(694), sc(548), sc(100), sc(30)), main, ID_CLOSE, font);
        control("STATIC", &oxelis_i18n::t("mgr.note"), 0, (sc(12), sc(592), sc(790), sc(22)), main, 300, font);

        let browse = control("BUTTON", &oxelis_i18n::t("mgr.browse"), BS_PUSHBUTTON as u32 | WS_TABSTOP, (sc(186), sc(548), sc(126), sc(30)), main, ID_BROWSE, font);
        let mut win = Window { root, main, list, info, toggle: toggle_btn, save, labels, edits, font, items: Vec::new(), online: None, browse };
        refresh(&mut win, None);
        WINDOW.with(|w| *w.borrow_mut() = Some(win));
        ShowWindow(main, SW_SHOW);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        WINDOW.with(|w| {
            if let Some(win) = w.borrow_mut().take() {
                DeleteObject(win.font);
                let _ = win.main;
            }
        });
    }
    Ok(())
}
