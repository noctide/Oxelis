//! The core's own settings file: one flat JSON object of text values (`oxelis-config.json`).
//!
//! The resident daemon reads it, the settings window writes it. It has no JSON library on purpose:
//! the daemon links this crate and must stay small, and the file is never nested.

use std::path::PathBuf;

/// Capture shortcut used by the daemon and settings when none has been chosen.
pub const DEFAULT_HOTKEY: &str = "ctrl+shift+a";

/// Independent capture triggers. XBUTTON2 leaves browser Back available.
pub fn capture_f1() -> bool {
    get("capture_f1").as_deref() != Some("0")
}

pub fn capture_mouse() -> usize {
    match get("capture_mouse").as_deref() {
        Some("0") => 0,
        Some("1") => 1,
        _ => 2,
    }
}

/// The folder of the settings file: `OXELIS_CONFIG`, else `%APPDATA%\Oxelis`.
pub fn dir() -> PathBuf {
    if let Some(p) = std::env::var_os("OXELIS_CONFIG") {
        return p.into();
    }
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Oxelis")).unwrap_or_else(|| ".".into())
}

fn file() -> PathBuf {
    dir().join("oxelis-config.json")
}

/// All `"key": "value"` pairs of `text`, in file order. Anything else is ignored.
pub fn parse(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    let read_string = |chars: &mut std::iter::Peekable<std::str::Chars>| -> Option<String> {
        let mut s = String::new();
        loop {
            match chars.next()? {
                '"' => return Some(s),
                '\\' => match chars.next()? {
                    'n' => s.push('\n'),
                    't' => s.push('\t'),
                    c => s.push(c),
                },
                c => s.push(c),
            }
        }
    };
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let Some(key) = read_string(&mut chars) else { break };
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        if chars.peek() != Some(&':') {
            continue; // a string that is not a key
        }
        chars.next();
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        if chars.peek() == Some(&'"') {
            chars.next();
            let Some(value) = read_string(&mut chars) else { break };
            out.push((key, value));
        }
    }
    out
}

/// The JSON text for `pairs`.
pub fn render(pairs: &[(String, String)]) -> String {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t");
    let body: Vec<String> = pairs.iter().map(|(k, v)| format!("  \"{}\": \"{}\"", esc(k), esc(v))).collect();
    format!("{{\n{}\n}}\n", body.join(",\n"))
}

/// A file of this name in a plugin folder switches that plugin off.
pub const DISABLED_MARK: &str = ".disabled";

pub fn plugin_enabled(dir: &std::path::Path) -> bool {
    !dir.join(DISABLED_MARK).exists()
}

/// Checks the shape of a relative Windows extension command even on other platforms.
pub fn extension_command(command: &str) -> Option<&std::path::Path> {
    if command.starts_with(['/', '\\']) || command.as_bytes().get(1) == Some(&b':')
        || command.split(['/', '\\']).any(|part| part == "..")
    {
        return None;
    }
    Some(std::path::Path::new(command))
}

/// Whether the user has switched extensions on (settings, "Extensions"). Off unless asked for:
/// no plugin, theme or plugin page is read or run before that.
pub fn extensions_enabled() -> bool {
    get("extensions").as_deref() == Some("1")
}

pub fn read_all() -> Vec<(String, String)> {
    std::fs::read_to_string(file()).map(|s| parse(&s)).unwrap_or_default()
}

/// One value of the settings file; empty values count as unset.
pub fn get(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(file()).ok()?;
    parse(&text).into_iter().find(|(k, _)| k == key).map(|(_, v)| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// Sets `key` (an empty value removes it) and keeps every other pair.
pub fn set(key: &str, value: &str) -> std::io::Result<()> {
    let mut pairs = read_all();
    pairs.retain(|(k, _)| k != key);
    if !value.is_empty() {
        pairs.push((key.to_string(), value.to_string()));
    }
    std::fs::create_dir_all(dir())?;
    std::fs::write(file(), render(&pairs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_a_round_trip_with_quotes_and_backslashes() {
        let pairs = vec![("hotkey".to_string(), DEFAULT_HOTKEY.to_string()), ("dir".to_string(), "C:\\a \"b\"".to_string())];
        assert_eq!(parse(&render(&pairs)), pairs);
    }

    #[test]
    fn foreign_text_is_ignored() {
        let got = parse("{ \"language\" : \"zh-CN\", \"n\": 5, \"x\": true, \"hotkey\":\"f8\" }");
        assert_eq!(got, vec![("language".into(), "zh-CN".into()), ("hotkey".into(), "f8".into())]);
    }
}
