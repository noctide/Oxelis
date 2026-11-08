//! `oxelis-plugind.exe --apply`: no window. Loads the enabled plugins and writes
//! `<config>/plugins/runtime.txt` for the core app (see `oxelis_plugins::apply`). Exit 0 done, 1 failed.

#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    if std::env::args().nth(1).as_deref() != Some("--apply") {
        // a windowless program has nowhere to print usage; it just does nothing
        std::process::exit(2);
    }
    let root = oxelis_ipc::config::dir().join("plugins");
    if oxelis_plugins::apply::apply(&root).is_err() {
        std::process::exit(1);
    }
}
