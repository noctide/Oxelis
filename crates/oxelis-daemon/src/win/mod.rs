mod autostart;
mod capture;
mod triggers;
mod mem;
mod shm;
mod wide;

use crate::hotkey;
use oxelis_ipc::{frame_mapping_name, FrameHeader, PixelFormat};
use shm::SharedFrame;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use wide::{fill, wide};
use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW,
    AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    GetCursorPos, GetMessageW, LoadIconW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu,
    TranslateMessage, IDI_APPLICATION, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, MSG, TPM_RIGHTBUTTON, WM_APP, WM_COMMAND, WM_DESTROY, WM_HOTKEY, WM_NULL,
    WM_LBUTTONDBLCLK, WM_RBUTTONUP, WNDCLASSW,
};

const WM_TRAY: u32 = WM_APP + 1;
// Alternate IDs so a rejected replacement never releases the working shortcut.
static CAPTURE_ID: AtomicI32 = AtomicI32::new(1);
const TRAY_ID: u32 = 1;

const CMD_DELAYED: usize = 1001;
const CMD_AUTOSTART: usize = 1002;
const CMD_QUIT: usize = 1003;

const DELAY_MS: u64 = 3000;

static FRAME_SEQ: AtomicU32 = AtomicU32::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static HOTKEY_SPEC: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
/// The manager changed the settings: read the hotkey again.
const CMD_SETTINGS: usize = 1005;
const WM_RELOAD: u32 = WM_APP + 5;
/// Options the daemon forwards to every worker it starts (OCR language, OCR off).
static WORKER_ARGS: OnceLock<Vec<String>> = OnceLock::new();

/// The hotkey that actually registered ("" = none). Used for the tray tooltip and settings.
fn registered_hotkey() -> Option<String> {
    HOTKEY_SPEC.lock().ok().map(|s| s.clone()).filter(|s| !s.is_empty())
}

/// Tells the settings window which hotkey is really registered (it shows it, and warns when it
/// differs from the one that was asked for).
fn write_active_hotkey(spec: &str) {
    let _ = std::fs::write(oxelis_ipc::config::dir().join("hotkey-active.txt"), spec);
}

/// Registers the first candidate that works. A failure is reported on the console and never
/// blocks start-up: the tray menu stays usable.
unsafe fn register_hotkey(hwnd: HWND, reload: bool) -> Option<String> {
    let mut explicit = None;
    let mut allow_alt = false;
    let mut worker_args: Vec<String> = Vec::new();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--hotkey" => explicit = it.next(),
            "--allow-alt" => allow_alt = true,
            "--no-ocr" => worker_args.push(a),
            // options with a value that the worker understands
            "--ocr-lang" => {
                if let Some(value) = it.next() {
                    worker_args.push(a);
                    worker_args.push(value);
                }
            }
            other => eprintln!("ignoring unknown argument: {other}"),
        }
    }
    WORKER_ARGS.set(worker_args).ok();
    if reload {
        explicit = None; // the command line was for the start; the settings file is the latest word
    }
    if explicit.is_none() {
        explicit = oxelis_ipc::config::get("hotkey");
    }
    let plan = hotkey::plan(explicit.as_deref(), allow_alt);
    for note in &plan.notes {
        eprintln!("note: {note}");
    }
    let current = registered_hotkey();
    let old_id = CAPTURE_ID.load(Ordering::Relaxed);
    let next_id = if current.is_some() { 3 - old_id } else { old_id };
    for (spec, hk) in &plan.candidates {
        if current.as_deref().and_then(|s| hotkey::parse(s).ok()).as_ref() == Some(hk) {
            return Some(spec.clone());
        }
        if RegisterHotKey(hwnd, next_id, hk.modifiers | MOD_NOREPEAT, hk.vk) != 0 {
            if current.is_some() {
                CAPTURE_ID.store(next_id, Ordering::Relaxed);
                UnregisterHotKey(hwnd, old_id);
            }
            if hk.modifiers & hotkey::MOD_ALT != 0 {
                println!("note: Alt in the hotkey makes browsers close their open menus BEFORE the capture runs.");
            }
            return Some(spec.clone());
        }
        eprintln!("hotkey {spec} is unavailable (error {}); another program probably owns it", GetLastError());
    }
    if reload && explicit.is_some() && oxelis_ipc::config::get("hotkey") == explicit {
        if let Err(e) = oxelis_ipc::config::set("hotkey", current.as_deref().unwrap_or("")) {
            eprintln!("cannot restore the previous shortcut: {e}");
        }
    }
    current
}

#[test]
fn occupied_replacement_preserves_registration_and_saved_shortcut() {
    use oxelis_ipc::config;
    let dir = std::env::temp_dir().join(format!("oxelis-hotkey-{}", std::process::id()));
    let previous = std::env::var_os("OXELIS_CONFIG");
    std::env::set_var("OXELIS_CONFIG", &dir);
    let old = "ctrl+shift+f23";
    let new = "ctrl+shift+f24";
    let flags = hotkey::MOD_CONTROL | hotkey::MOD_SHIFT;
    unsafe {
        // NULL binds the test shortcuts to this thread, independent of the tray window.
        let hwnd = null_mut();
        config::set("hotkey", old).unwrap();
        assert_eq!(register_hotkey(hwnd, true).as_deref(), Some(old));
        *HOTKEY_SPEC.lock().unwrap() = old.into();
        assert_ne!(RegisterHotKey(hwnd, 3, flags, 0x87), 0);
        config::set("hotkey", new).unwrap();
        assert_eq!(register_hotkey(hwnd, true).as_deref(), Some(old));
        assert_eq!(config::get("hotkey").as_deref(), Some(old));
        assert_eq!(RegisterHotKey(hwnd, 4, flags, 0x86), 0);
        UnregisterHotKey(hwnd, 3);
        config::set("hotkey", new).unwrap();
        assert_eq!(register_hotkey(hwnd, true).as_deref(), Some(new));
        assert_ne!(RegisterHotKey(hwnd, 4, flags, 0x86), 0);
        UnregisterHotKey(hwnd, 4);
        UnregisterHotKey(hwnd, CAPTURE_ID.swap(1, Ordering::Relaxed));
        HOTKEY_SPEC.lock().unwrap().clear();
    }
    if let Some(path) = previous { std::env::set_var("OXELIS_CONFIG", path); } else { std::env::remove_var("OXELIS_CONFIG"); }
    std::fs::remove_file(dir.join("oxelis-config.json")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

/// A daemon that is already running (an older build that was never quit) would keep the hotkey and
/// start its own, older, worker, so the new files would never be used. The newest daemon wins: the
/// old one is asked to close, and the new one waits (up to three seconds) until it is gone.
unsafe fn replace_running_daemon(class: &[u16]) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};
    let mut asked = false;
    for _ in 0..30 {
        let old = FindWindowW(class.as_ptr(), null());
        if old.is_null() {
            return;
        }
        if !asked {
            eprintln!("note: another oxelis-daemon is running; asking it to quit so that this build takes over");
            PostMessageW(old, WM_CLOSE, 0, 0);
            asked = true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    eprintln!("note: the other oxelis-daemon did not quit; end it in the task manager");
}

pub fn run() -> i32 {
    // the language of the tray menu: the settings file, else the Windows language
    if let Some(l) = oxelis_ipc::config::get("language") {
        oxelis_i18n::init(&l);
    }
    unsafe {
        // Physical pixels everywhere, so frame coordinates match what is really on screen.
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let hinst = GetModuleHandleW(null());
        let class_name = wide("OxelisDaemonWindow");
        replace_running_daemon(&class_name);
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.lpszClassName = class_name.as_ptr();
        if RegisterClassW(&wc) == 0 {
            eprintln!("RegisterClassW failed");
            return 1;
        }

        // A normal (never shown) top-level window, not message-only: message-only windows do
        // not get the TaskbarCreated broadcast we need to restore the tray icon after Explorer
        // restarts.
        let title = wide("Oxelis");
        let hwnd = CreateWindowExW(
            0, class_name.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0, null_mut(), null_mut(), hinst,
            null(),
        );
        if hwnd.is_null() {
            eprintln!("CreateWindowExW failed");
            return 1;
        }

        TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Ordering::Relaxed);

        let registered = register_hotkey(hwnd, false);
        triggers::configure(hwnd, registered.as_deref());
        if let Ok(mut spec) = HOTKEY_SPEC.lock() {
            *spec = registered.clone().unwrap_or_default();
        }
        write_active_hotkey(registered.as_deref().unwrap_or(""));
        add_tray_icon(hwnd);
        match &registered {
            Some(spec) => println!("oxelis-daemon ready. Hotkey: {spec}  (tray icon: right-click for menu)"),
            None => eprintln!(
                "oxelis-daemon running WITHOUT a hotkey. Use the tray menu (delayed capture), \
                 or restart with --hotkey <spec>, e.g. --hotkey f8"
            ),
        }
        mem::report("startup");
        mem::trim();
        mem::report("startup, after trim");

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        triggers::stop(hwnd);
        UnregisterHotKey(hwnd, CAPTURE_ID.load(Ordering::Relaxed));
        0
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        triggers::WM_SIDE => {
            capture_and_dispatch();
            0
        }
        WM_HOTKEY if wparam as i32 == CAPTURE_ID.load(Ordering::Relaxed) || triggers::is_f1(wparam) => {
            // Logged first, so "the hotkey never reached us" is distinguishable from "capture failed".
            let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            println!("[hotkey] fired at {ms}");
            capture_and_dispatch();
            0
        }
        WM_TRAY => {
            match lparam as u32 {
                WM_RBUTTONUP => show_menu(hwnd),
                WM_LBUTTONDBLCLK => open_settings(),
                _ => {}
            }
            0
        }
        WM_RELOAD => {
            triggers::release_f1(hwnd);
            let registered = register_hotkey(hwnd, true);
            triggers::configure(hwnd, registered.as_deref());
            if let Ok(mut spec) = HOTKEY_SPEC.lock() {
                *spec = registered.clone().unwrap_or_default();
            }
            write_active_hotkey(registered.as_deref().unwrap_or(""));
            // the settings window asks for the start-with-Windows choice through the file too
            if let Some(want) = oxelis_ipc::config::get("autostart").map(|v| v == "1") {
                if want != autostart::is_enabled() {
                    if let Err(e) = autostart::set_enabled(want) {
                        eprintln!("autostart: {e}");
                    }
                }
            }
            // the tooltip shows the hotkey
            let nid = tray_data(hwnd);
            Shell_NotifyIconW(NIM_MODIFY, &nid);
            0
        }
        WM_COMMAND => {
            match wparam & 0xFFFF {
                CMD_DELAYED => {
                    // Capture from a worker thread after a delay: lets the user open a menu or
                    // hover a tooltip first. Clicking the tray itself would close such UI.
                    std::thread::spawn(|| {
                        std::thread::sleep(std::time::Duration::from_millis(DELAY_MS));
                        capture_and_dispatch();
                    });
                }
                CMD_SETTINGS => open_settings(),
                CMD_AUTOSTART => {
                    let want = !autostart::is_enabled();
                    if let Err(e) = autostart::set_enabled(want) {
                        eprintln!("autostart: {e}");
                    } else {
                        let _ = oxelis_ipc::config::set("autostart", if want { "1" } else { "0" });
                    }
                }
                CMD_QUIT => {
                    remove_tray_icon(hwnd);
                    PostQuitMessage(0);
                }
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            remove_tray_icon(hwnd);
            PostQuitMessage(0);
            0
        }
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            add_tray_icon(hwnd); // Explorer restarted
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// The settings page is a program of its own, started on demand: the resident process stays as
/// small as it is. A second click while it is open just starts a second window; the page itself
/// brings the first one forward and quits.
fn open_settings() {
    match std::env::current_exe() {
        Ok(exe) => {
            if let Err(e) = std::process::Command::new(&exe).arg("--settings").spawn() {
                eprintln!("cannot start {}: {e}", exe.display());
            }
        }
        Err(e) => eprintln!("cannot locate the settings program: {e}"),
    }
}

/// A worker has been started and its overlay is not on screen yet. A hotkey press in that window
/// is ignored (a first-run antivirus scan can take seconds, and every extra press would capture
/// the previous, half-started overlay too). Once an overlay is up, pressing the hotkey again
/// deliberately captures the screen *with* it: a capture inside a capture.
static WORKER_STARTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Clears the flag on every early return of `capture_and_dispatch`.
struct StartingGuard;
impl Drop for StartingGuard {
    fn drop(&mut self) {
        WORKER_STARTING.store(false, Ordering::Release);
    }
}

/// How many selection overlays (of any worker) exist right now.
fn overlay_count() -> usize {
    let class: Vec<u16> = "OxelisSelectionOverlay\0".encode_utf16().collect();
    let (mut n, mut prev) = (0, null_mut());
    loop {
        // SAFETY: plain window enumeration by class name
        let next = unsafe { FindWindowExW(null_mut(), prev, class.as_ptr(), null()) };
        if next.is_null() {
            return n;
        }
        n += 1;
        prev = next;
    }
}

/// The critical path. Nothing visible may be created before the screen has been copied.
fn capture_and_dispatch() {
    // One worker at a time. A freshly started worker can take seconds to appear (first-run
    // antivirus scan); without this every extra hotkey press captured the previous overlay too.
    if WORKER_STARTING.swap(true, Ordering::AcqRel) {
        println!("hotkey ignored: the previous capture is still starting");
        return;
    }
    let starting = StartingGuard;
    let overlays_before = overlay_count();
    let started = Instant::now();
    let frame = match capture::capture_virtual_screen() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("capture failed: {e}");
            return;
        }
    };
    let capture_ms = started.elapsed().as_millis();

    let header = FrameHeader {
        format: PixelFormat::Bgra8TopDown,
        width: frame.width,
        height: frame.height,
        stride: frame.width * 4,
        origin_x: frame.x,
        origin_y: frame.y,
        captured_at_unix_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        pixel_len: frame.bgra.len() as u64,
    };
    let seq = FRAME_SEQ.fetch_add(1, Ordering::Relaxed);
    let name = frame_mapping_name(std::process::id(), seq);
    let shared = match SharedFrame::create(&name, &header.encode(), &frame.bgra) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("shared memory failed: {e}");
            return;
        }
    };
    let (w, h) = (frame.width, frame.height);
    drop(frame); // free the 8-32 MB buffer now; the section holds the only copy

    let worker = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("cannot locate worker: {e}");
            return;
        }
    };
    let extra = WORKER_ARGS.get().map(Vec::as_slice).unwrap_or(&[]);
    match std::process::Command::new(&worker).arg("--worker").arg("--frame").arg(&name).args(extra).spawn() {
        Ok(mut child) => {
            println!("captured {w}x{h} in {capture_ms} ms -> worker pid {}", child.id());
            // We just handled the hotkey, so we hold the foreground right; pass it on, otherwise
            // the overlay could not take keyboard focus and Esc would do nothing.
            unsafe { AllowSetForegroundWindow(child.id()) };
            // Hold the section until the worker is done with it, then release it.
            std::mem::forget(starting); // released below, once the overlay is up or the worker is gone
            std::thread::spawn(move || {
                let begun = Instant::now();
                loop {
                    if matches!(child.try_wait(), Ok(Some(_))) || begun.elapsed().as_secs() >= 30 {
                        break;
                    }
                    if overlay_count() > overlays_before {
                        WORKER_STARTING.store(false, Ordering::Release);
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
                WORKER_STARTING.store(false, Ordering::Release);
                let _ = child.wait();
                drop(shared);
            });
            mem::report("after capture");
            mem::trim();
            mem::report("after capture + trim");
        }
        Err(e) => eprintln!("cannot start {}: {e}", worker.display()),
    }
}

/// The mark, from the program's own resources (small-icon size); the stock icon if it is missing.
unsafe fn mark_icon() -> windows_sys::Win32::UI::WindowsAndMessaging::HICON {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, LoadImageW, IMAGE_ICON, SM_CXSMICON, SM_CYSMICON};
    let h = LoadImageW(GetModuleHandleW(null()), std::ptr::without_provenance::<u16>(1), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), 0);
    if h.is_null() { LoadIconW(null_mut(), IDI_APPLICATION) } else { h as _ }
}

unsafe fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = zeroed();
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ID;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = mark_icon();
    let mut keys: Vec<_> = registered_hotkey().into_iter().collect();
    triggers::append_active(&mut keys);
    let tip = format!("Oxelis {}  ({})", env!("OXELIS_BUILD"), keys.join(" / "));
    fill(&mut nid.szTip, &tip);
    nid
}

unsafe fn add_tray_icon(hwnd: HWND) {
    let nid = tray_data(hwnd);
    if Shell_NotifyIconW(NIM_ADD, &nid) == 0 {
        eprintln!("Shell_NotifyIconW(NIM_ADD) failed");
    }
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let nid = tray_data(hwnd);
    Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn show_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    AppendMenuW(menu, MF_STRING, CMD_DELAYED, wide(&oxelis_i18n::t("tray.delayed")).as_ptr());
    let auto_flag = if autostart::is_enabled() { MF_CHECKED } else { MF_UNCHECKED };
    AppendMenuW(menu, MF_STRING | auto_flag, CMD_AUTOSTART, wide(&oxelis_i18n::t("tray.autostart")).as_ptr());
    AppendMenuW(menu, MF_STRING, CMD_SETTINGS, wide(&oxelis_i18n::t("tray.settings")).as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    AppendMenuW(menu, MF_STRING, CMD_QUIT, wide(&oxelis_i18n::t("tray.quit")).as_ptr());

    let mut pt = zeroed();
    GetCursorPos(&mut pt);
    // Required so the menu dismisses when the user clicks elsewhere.
    SetForegroundWindow(hwnd);
    TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null());
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);
}
