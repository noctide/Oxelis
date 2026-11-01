//! Resident Oxelis daemon.
//!
//! Its purpose is to keep a minimal resident footprint and to react immediately: own the tray icon and global hotkeys,
//! grab the screen the moment a hotkey fires (before any window of ours exists, so transient UI
//! such as browser menus is still open), then hand the frozen frame to an on-demand worker.

#[cfg_attr(not(windows), allow(dead_code))]
mod hotkey;

#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    std::process::exit(win::run());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("oxelis-daemon currently supports Windows only");
    std::process::exit(1);
}
