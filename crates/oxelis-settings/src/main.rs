//! The settings window of the core: UI language, capture hotkey, start with Windows.
//! Started on demand by the daemon's tray; it exits when closed, so it costs nothing while idle.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod acc;
#[cfg(any(windows, test))]
mod install;
#[cfg(any(windows, test))]
mod pages;
#[cfg(any(windows, test))]
mod theme;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    win::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("oxelis-settings: this platform has no settings window yet");
}
