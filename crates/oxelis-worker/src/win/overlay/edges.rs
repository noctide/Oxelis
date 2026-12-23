//! Snapshot desktop edges once, before the selection window covers the screen.
use crate::select::{self, Rect};
use std::mem::{size_of, zeroed};
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowLongW, IsIconic, IsWindowVisible, GWL_EXSTYLE, WS_EX_TRANSPARENT,
};

pub(super) unsafe fn collect(origin: (i32, i32), w: i32, h: i32) -> Vec<Rect> {
    unsafe extern "system" fn window(hwnd: HWND, data: LPARAM) -> i32 {
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 { return 1; }
        // A click-through desktop overlay must not hide the windows beneath it.
        if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0 { return 1; }
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, (&mut cloaked as *mut u32).cast(), 4);
        if cloaked != 0 { return 1; }
        let mut r: RECT = zeroed();
        if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut r as *mut RECT).cast(), size_of::<RECT>() as u32) == 0 {
            let bounds = &mut *(data as *mut Vec<RECT>);
            // EnumWindows walks front to back. Ignore completely covered windows.
            if !bounds.iter().any(|b| b.left <= r.left && b.top <= r.top && b.right >= r.right && b.bottom >= r.bottom) {
                bounds.push(r);
            }
        }
        1
    }

    unsafe extern "system" fn monitor(_: HMONITOR, _: HDC, r: *mut RECT, data: LPARAM) -> i32 {
        (*(data as *mut Vec<RECT>)).push(*r);
        1
    }

    let mut bounds = Vec::<RECT>::new();
    let data = (&mut bounds as *mut Vec<RECT>) as LPARAM;
    EnumWindows(Some(window), data);
    EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(monitor), data);
    bounds.into_iter().filter_map(|r| select::clamp(Rect {
        x: r.left - origin.0, y: r.top - origin.1, w: r.right - r.left, h: r.bottom - r.top,
    }, w, h)).collect()
}
