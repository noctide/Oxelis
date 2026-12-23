//! Additional capture shortcuts live on the tray's message thread.
use super::*;
use oxelis_ipc::config;
use std::cell::Cell;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, MSLLHOOKSTRUCT,
    WH_MOUSE_LL, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

const F1_ID: i32 = 3;
pub(super) const WM_SIDE: u32 = WM_APP + 8;

thread_local! {
    static F1: Cell<bool> = const { Cell::new(false) };
    static SIDE: Cell<usize> = const { Cell::new(0) };
    static TRAY: Cell<HWND> = const { Cell::new(null_mut()) };
    static HOOK: Cell<HHOOK> = const { Cell::new(null_mut()) };
}

pub(super) fn is_f1(id: usize) -> bool {
    id == F1_ID as usize && F1.get()
}

pub(super) unsafe fn release_f1(hwnd: HWND) {
    if F1.replace(false) {
        UnregisterHotKey(hwnd, F1_ID);
    }
}

pub(super) unsafe fn configure(hwnd: HWND, primary: Option<&str>) {
    let primary_f1 = primary.is_some_and(|s| s.trim().eq_ignore_ascii_case("f1"));
    if config::capture_f1() && !primary_f1 {
        F1.set(RegisterHotKey(hwnd, F1_ID, MOD_NOREPEAT, 0x70) != 0);
    }
    let side = config::capture_mouse();
    if side == 0 {
        remove_hook();
    } else {
        TRAY.set(hwnd);
        if HOOK.get().is_null() {
            HOOK.set(SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), GetModuleHandleW(null()), 0));
        }
        SIDE.set(if HOOK.get().is_null() { 0 } else { side });
    }
    // Report registration failures separately from the user's saved preferences.
    let _ = std::fs::create_dir_all(config::dir());
    let _ = std::fs::write(config::dir().join("capture-active.txt"),
        format!("{} {}", u8::from(F1.get() || primary_f1), SIDE.get()));
}

pub(super) fn append_active(keys: &mut Vec<String>) {
    if F1.get() { keys.push("F1".into()); }
    if SIDE.get() != 0 { keys.push(format!("XButton{}", SIDE.get())); }
}

unsafe fn remove_hook() {
    SIDE.set(0);
    let hook = HOOK.replace(null_mut());
    if !hook.is_null() { UnhookWindowsHookEx(hook); }
}

pub(super) unsafe fn stop(hwnd: HWND) {
    release_f1(hwnd);
    remove_hook();
}

// The callback must return immediately. Only intercept the configured side button;
// queue the expensive capture and consume its release to avoid browser navigation.
unsafe extern "system" fn mouse(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    if code == 0 && matches!(msg as u32, WM_XBUTTONDOWN | WM_XBUTTONUP) {
        let button = (*(data as *const MSLLHOOKSTRUCT)).mouseData >> 16;
        if button != 0 && button as usize == SIDE.get() {
            if msg as u32 == WM_XBUTTONDOWN {
                PostMessageW(TRAY.get(), WM_SIDE, 0, 0);
            }
            return 1;
        }
    }
    CallNextHookEx(null_mut(), code, msg, data)
}
