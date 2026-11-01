//! The plugin manager window (tray menu, "插件"): the installed plugins, switching them on and
//! off, confirming the permissions of community plugins, and their settings (API keys and so on).
//! Plain Win32 controls: nothing is drawn by hand, so the window costs next to nothing and looks
//! like the rest of Windows.

use super::translate::plugins_root;
use oxelis_plugins::catalog::{self, Entry, Tier};
use oxelis_plugins::{scan, write_settings, read_settings, Activation, Found, Manifest, State, Trust};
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

fn trust_label(t: Trust) -> &'static str {
    match t {
        Trust::Official => "官方",
        Trust::Community => "社区",
        Trust::Dev => "开发",
    }
}

fn state_label(a: &Option<Activation>) -> &'static str {
    match a {
        Some(Activation::Active) => "已启用",
        Some(Activation::Off) => "未启用",
        Some(Activation::PermissionsChanged) => "权限变了，需重新确认",
        None => "无效",
    }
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
        None => format!("{}   [无效]", it.found.dir.file_name().and_then(|n| n.to_str()).unwrap_or("?")),
    }
}

fn permissions_text(m: &Manifest) -> String {
    let mut lines: Vec<String> = Vec::new();
    if !m.permissions.net.is_empty() {
        lines.push(format!("  · 联网（仅 https），只访问：{}", m.permissions.net.join("、")));
    }
    for key in &m.permissions.net_from_settings {
        let label = m.settings.iter().find(|s| &s.key == key).map_or(key.as_str(), |s| s.label.as_str());
        lines.push(format!("  · 联网（仅 https），访问你在「{label}」里填写的地址"));
    }
    if m.permissions.clipboard {
        lines.push("  · 读写剪贴板".to_string());
    }
    if m.permissions.ml {
        lines.push("  · 运行它自带的 ONNX 模型（占用 CPU 和内存；模型文件只能在它自己的文件夹里）".to_string());
    }
    if lines.is_empty() {
        lines.push("  · 不需要任何权限（不能联网）".to_string());
    }
    lines.join("\r\n")
}

/// "Uses the work of others" lines, with the owners' own names.
fn credits_text(credits: &[oxelis_plugins::Credit]) -> String {
    if credits.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = credits.iter().map(|c| format!("  · {} — {}（{}）{}", c.name, c.by, c.license, c.url)).collect();
    format!("\r\n\r\n使用了他人的成果（名称、作者和许可都按原样写出）：\r\n{}", lines.join("\r\n"))
}

fn details(it: &Item) -> String {
    match (&it.found.manifest, it.manifest()) {
        (Err(e), _) => format!("这个文件夹里的插件无法加载：\r\n{e}\r\n\r\n{}", it.found.dir.display()),
        (_, Some(m)) => {
            let trust = match it.found.trust {
                Trust::Official => "官方插件，由 Oxelis 项目维护。",
                Trust::Community => "社区插件，来自第三方：只在你确认下面的权限后才会运行。",
                Trust::Dev => "开发中的插件：和社区插件一样，需要你确认权限。",
            };
            format!(
                "{}  {}\r\n作者：{}\r\n{}\r\n\r\n{trust}\r\n\r\n权限：\r\n{}{}\r\n\r\n每次调用最多运行 60 秒，内存上限 48 MB。\r\n{}",
                m.name,
                m.version,
                if m.author.is_empty() { "（未写）" } else { &m.author },
                m.description,
                permissions_text(m),
                credits_text(&m.credits),
                it.found.dir.display()
            )
        }
        _ => String::new(),
    }
}

unsafe fn set_text(h: HWND, s: &str) {
    SetWindowTextW(h, wide(s).as_ptr());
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
    let tier = if e.tier == Tier::Official { "官方" } else { "社区" };
    let installed = items.iter().find_map(|i| i.manifest().filter(|m| m.id == e.id));
    let state = match installed {
        None => "未安装".to_string(),
        Some(m) if catalog::is_newer(&m.version, &e.version) => format!("可更新（已装 {}）", m.version),
        Some(_) => "已安装".to_string(),
    };
    format!("{}  {}   [{tier}]   {state}", e.name, e.version)
}

fn online_details(e: &Entry) -> String {
    let who = if e.tier == Tier::Official { "官方插件，由 Oxelis 项目维护；安装后直接启用。" } else { "社区插件，来自第三方；安装后需要你确认权限才会运行。" };
    let net = if e.net.is_empty() { "不联网".to_string() } else { format!("联网（仅 https），只访问：{}", e.net.join("、")) };
    format!(
        "{}  {}\r\n作者：{}\r\n{}\r\n\r\n{who}\r\n\r\n目录里写明的权限：{net}{credits}\r\n大小：{size} KB\r\nSHA-256：{}\r\n\r\n目录和文件都经过签名/校验和核对，不符合就不会安装。",
        e.name,
        e.version,
        if e.author.is_empty() { "（未写）" } else { &e.author },
        e.description,
        e.sha256,
        credits = credits_text(&e.credits),
        size = e.size / 1024 + 1
    )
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
    let bytes = super::http::WinHttp.request("GET", catalog::INDEX_URL, &[], None).map_err(|e| format!("无法获取在线目录：{e}"))?;
    let text = String::from_utf8(bytes).map_err(|_| "在线目录不是文本".to_string())?;
    catalog::parse_index(&text, catalog::MEADOW_KEY.trim())
}

unsafe fn browse(parent: HWND) {
    let online = WINDOW.with(|w| w.borrow().as_ref().map(|win| win.online.is_some()));
    if online == Some(true) {
        // back to the installed plugins
        WINDOW.with(|w| {
            if let Some(win) = w.borrow_mut().as_mut() {
                win.online = None;
                set_text(win.browse, "在线浏览…");
                refresh(win, None);
            }
        });
        return;
    }
    set_text(parent, "Oxelis 插件 — 正在获取在线目录…");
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
    set_text(parent, "Oxelis 插件");
    set_busy(false);
    match result {
        Ok(entries) => WINDOW.with(|w| {
            if let Some(win) = w.borrow_mut().as_mut() {
                win.online = Some(entries);
                set_text(win.browse, "返回已安装");
                fill_online(win, None);
            }
        }),
        Err(e) => {
            MessageBoxW(parent, wide(&e).as_ptr(), wide("Oxelis 插件").as_ptr(), 0);
        }
    }
}

unsafe fn install_arrived(parent: HWND, entry: Entry, outcome: Result<(), String>) {
    set_text(parent, "Oxelis 插件");
    set_busy(false);
    match outcome {
        Ok(()) => WINDOW.with(|w| {
            if let Some(win) = w.borrow_mut().as_mut() {
                win.items = load_items(&win.root);
                let keep = selected(win);
                fill_online(win, keep);
                set_text(win.info, &format!("已安装「{}」{}。\r\n\r\n点「返回已安装」查看{}", entry.name, entry.version, if entry.tier == Tier::Official { "；官方插件已启用。" } else { "，并确认权限后启用。" }));
            }
        }),
        Err(e) => {
            MessageBoxW(parent, wide(&format!("没有安装：{e}")).as_ptr(), wide("Oxelis 插件").as_ptr(), 0);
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
        let net = if entry.net.is_empty() { "不联网".to_string() } else { format!("联网：{}", entry.net.join("、")) };
        let text = format!("安装社区插件「{}」{}？\r\n作者：{}\r\n{net}\r\n\r\n安装后不会自动运行：你还要在「已安装」里查看权限并启用。", entry.name, entry.version, entry.author);
        if !confirm(parent, &text) {
            return;
        }
    }
    set_text(parent, "Oxelis 插件 — 正在下载…");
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
                    None => Some("安装"),
                    Some(m) if catalog::is_newer(&m.version, &e.version) => Some("更新"),
                    Some(_) => None,
                };
                match label {
                    Some(l) => {
                        set_text(win.toggle, l);
                        ShowWindow(win.toggle, SW_SHOW);
                    }
                    None => {
                        ShowWindow(win.toggle, SW_HIDE);
                    }
                }
            }
            None => {
                set_text(win.info, "目录里没有插件。");
                ShowWindow(win.toggle, SW_HIDE);
            }
        }
        return;
    }
    let Some(k) = selected(win) else {
        set_text(win.info, &format!("还没有插件。\r\n\r\n把插件文件夹放进：\r\n{}\r\n（官方插件放 official，第三方的放 community），再点这里的刷新。\r\n官方插件在 https://github.com/noctide/oxelis-meadow", win.root.display()));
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
            (Activation::Active, _) => "停用".to_string(),
            (Activation::Off, Trust::Official) => "启用".to_string(),
            (_, _) => "查看权限并启用…".to_string(),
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
    MessageBoxW(parent, wide(text).as_ptr(), wide("确认插件权限").as_ptr(), MB_YESNO | MB_ICONQUESTION) == IDYES
}

fn confirmation_text(m: &Manifest, trust: Trust) -> String {
    format!(
        "「{}」（{}插件）想要：\r\n{}\r\n\r\n它只能在自己的沙箱里运行，不能读写文件。\r\n允许它运行吗？",
        m.name,
        trust_label(trust),
        permissions_text(m)
    )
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
        MessageBoxW(parent, wide(&format!("没有保存：{e}")).as_ptr(), wide("Oxelis 插件").as_ptr(), 0);
    }
    WINDOW.with(|w| {
        if let Some(win) = w.borrow_mut().as_mut() {
            refresh(win, Some(k));
        }
    });
}

unsafe fn save_settings(parent: HWND) {
    let outcome = WINDOW.with(|w| -> Option<Result<(), String>> {
        let b = w.borrow();
        let win = b.as_ref()?;
        let m = win.items[selected(win)?].manifest()?.clone();
        let keys: Vec<String> = m.settings.iter().take(ROWS).map(|s| s.key.clone()).collect();
        let values: HashMap<String, String> = keys.iter().enumerate().map(|(i, k)| (k.clone(), get_text(win.edits[i]))).collect();
        let secret: Vec<String> = m.settings.iter().filter(|s| s.secret).map(|s| s.key.clone()).collect();
        Some(write_settings(&win.root, &m.id, &keys, &secret, &values))
    });
    match outcome {
        Some(Ok(())) => set_text(parent, "Oxelis 插件 — 已保存（下一次翻译起生效）"),
        Some(Err(e)) => {
            MessageBoxW(parent, wide(&format!("没有保存：{e}")).as_ptr(), wide("Oxelis 插件").as_ptr(), 0);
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
            wide("Oxelis 插件").as_ptr(),
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            sc(820),
            sc(560),
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        if main.is_null() {
            return Err("cannot create the plugin manager window".into());
        }
        let list = control("LISTBOX", "", LBS_NOTIFY as u32 | WS_BORDER | WS_VSCROLL | WS_TABSTOP, (sc(12), sc(12), sc(300), sc(430)), main, ID_LIST, font);
        let info = control("EDIT", "", (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32 | WS_BORDER | WS_VSCROLL, (sc(324), sc(12), sc(470), sc(210)), main, 105, font);
        let toggle_btn = control("BUTTON", "启用", BS_PUSHBUTTON as u32 | WS_TABSTOP, (sc(324), sc(230), sc(190), sc(30)), main, ID_TOGGLE, font);
        let mut labels = [null_mut(); ROWS];
        let mut edits = [null_mut(); ROWS];
        for i in 0..ROWS {
            let y = sc(272 + 28 * i as i32);
            labels[i] = control("STATIC", "", 0, (sc(324), y + sc(3), sc(170), sc(22)), main, 200 + 2 * i, font);
            edits[i] = control("EDIT", "", ES_AUTOHSCROLL as u32 | WS_BORDER | WS_TABSTOP, (sc(498), y, sc(296), sc(24)), main, 201 + 2 * i, font);
        }
        let save = control("BUTTON", "保存设置", BS_PUSHBUTTON as u32 | WS_TABSTOP, (sc(324), sc(448), sc(120), sc(30)), main, ID_SAVE, font);
        control("BUTTON", "打开插件文件夹", BS_PUSHBUTTON as u32 | WS_TABSTOP, (sc(12), sc(448), sc(150), sc(30)), main, ID_OPEN, font);
        control("BUTTON", "关闭", BS_PUSHBUTTON as u32 | WS_TABSTOP, (sc(694), sc(448), sc(100), sc(30)), main, ID_CLOSE, font);
        control("STATIC", "密钥用 Windows 数据保护加密保存，只有你这个 Windows 账户能读。在线目录由发布者签名，下载的文件会核对校验和。", 0, (sc(12), sc(490), sc(790), sc(22)), main, 300, font);

        let browse = control("BUTTON", "在线浏览…", BS_PUSHBUTTON as u32 | WS_TABSTOP, (sc(170), sc(448), sc(142), sc(30)), main, ID_BROWSE, font);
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
