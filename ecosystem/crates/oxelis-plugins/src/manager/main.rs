//! `oxelis-plugins.exe`: the plugin manager. Browse the signed catalog, install, switch plugins on
//! and off, remove them, look for updates. Started by the core settings window with no arguments.
//! Packages in the core app's own format are handed to `oxelis-settings.exe --install <file>`.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod net;
#[cfg(windows)]
mod secret;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("--set" | "--remove" | "--sync")) {
        std::process::exit(admin(&args));
    }
    if args.first().map(String::as_str) == Some("--get") {
        // headless: no window, no dialog; the exit code and one line on stderr say how it went
        let code = match args.get(1).map(|id| get(id)) {
            Some(Ok(())) => 0,
            Some(Err(e)) => {
                eprintln!("{}", e.replace('\n', " "));
                1
            }
            None => {
                eprintln!("usage: oxelis-plugins --get <id>");
                1
            }
        };
        std::process::exit(code);
    }
    if args.first().map(String::as_str) == Some("--show") {
        // the detail page of one plugin; a running manager is brought to it instead of opening another
        match args.get(1) {
            Some(id) => ui::show(id),
            None => ui::run(),
        }
        return;
    }
    ui::run();
}

/// `--get <id>`: fetch and verify the signed catalog, download the plugin, check it and install it
/// (an installed one is updated and keeps its switch).
#[cfg(windows)]
fn get(id: &str) -> Result<(), String> {
    use oxelis_plugins::{browse, catalog};
    let text = net::get(catalog::INDEX_URL, oxelis_plugins::source::MAX_INDEX).and_then(|b| String::from_utf8(b).map_err(|_| "the catalog is not text".to_string()))?;
    let entries = catalog::parse_index(&text, catalog::MEADOW_KEY.trim())?;
    let e = entries.into_iter().find(|e| e.id == id).ok_or_else(|| format!("the official catalog has no plugin \"{id}\""))?;
    if e.tier != catalog::Tier::Official {
        return Err(format!("\"{id}\" is not an official plugin"));
    }
    if !catalog::allowed_url(&e.url) {
        return Err("the download address is not allowed".into());
    }
    let bytes = net::get(&e.url, catalog::MAX_ARCHIVE)?;
    catalog::verify_archive(&e, &bytes)?;
    match browse::package_format(&bytes)? {
        browse::Format::Host => {
            let root = oxelis_ipc::config::dir().join("plugins");
            browse::install_host_plugin(&root, &e, &bytes).map(|_| ())
        }
        browse::Format::Core => net::hand_to_core(&bytes, &e.id),
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("oxelis-plugins is a Windows program");
}

/// `--set <id> on|off`, `--remove <id>`, `--sync`: no window. Exit 0 done, 2 the user must confirm
/// in the window (switching a community plugin on), 1 anything else (one line on stderr).
#[cfg(windows)]
fn admin(args: &[String]) -> i32 {
    use oxelis_plugins::browse::{self, SetError};
    let root = oxelis_ipc::config::dir().join("plugins");
    let result = match (args[0].as_str(), args.get(1), args.get(2).map(String::as_str)) {
        ("--sync", _, _) => browse::write_mirror(&root).map_err(SetError::Failed).and_then(|_| oxelis_plugins::apply::apply(&root).map_err(SetError::Failed)),
        ("--remove", Some(id), _) => browse::remove_id(&root, id).map_err(SetError::Failed),
        ("--set", Some(id), Some("on")) => browse::set_enabled(&root, id, true),
        ("--set", Some(id), Some("off")) => browse::set_enabled(&root, id, false),
        _ => Err(SetError::Failed("usage: --set <id> on|off | --remove <id> | --sync".into())),
    };
    match result {
        Ok(()) => 0,
        Err(SetError::NeedsConfirmation) => {
            eprintln!("this plugin must be switched on in the plugin manager window, after confirming its permissions");
            2
        }
        Err(SetError::Failed(e)) => {
            eprintln!("{}", e.replace('\n', " "));
            1
        }
    }
}
