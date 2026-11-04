//! Oxelis's own settings (the "General" page of the manager): the look, the language, motion and
//! the hotkey. One small JSON file next to the plugins folder's contents, read by the resident
//! daemon and by the workers; a missing or damaged file means "all automatic".

use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// `auto`, `light` or `dark`.
pub const THEMES: [&str; 3] = ["auto", "light", "dark"];
/// `auto` (follow the system), `reduce` (no motion) or `full`.
pub const MOTIONS: [&str; 3] = ["auto", "reduce", "full"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppConfig {
    pub theme: String,
    /// `auto` (follow Windows) or a language code such as `zh-CN`.
    pub language: String,
    pub motion: String,
    /// The capture hotkey as typed (`Ctrl+Shift+Y`); empty: the default.
    pub hotkey: String,
    /// Written by the daemon: the hotkey that is really registered (empty when none could be).
    pub hotkey_active: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        AppConfig { theme: "auto".into(), language: "auto".into(), motion: "auto".into(), hotkey: String::new(), hotkey_active: String::new() }
    }
}

pub fn path(root: &Path) -> PathBuf {
    root.join("oxelis-config.json")
}

fn pick(map: &Map<String, Value>, key: &str, allowed: &[&str]) -> String {
    map.get(key).and_then(Value::as_str).filter(|v| allowed.contains(v)).unwrap_or(allowed[0]).to_string()
}

pub fn load(root: &Path) -> AppConfig {
    let Some(Value::Object(map)) = std::fs::read_to_string(path(root)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return AppConfig::default() };
    let text = |k: &str, d: &str| map.get(k).and_then(Value::as_str).unwrap_or(d).trim().to_string();
    AppConfig { theme: pick(&map, "theme", &THEMES), language: text("language", "auto"), motion: pick(&map, "motion", &MOTIONS), hotkey: text("hotkey", ""), hotkey_active: text("hotkey_active", "") }
}

pub fn save(root: &Path, c: &AppConfig) -> Result<(), String> {
    let mut map = Map::new();
    for (k, v) in [("theme", &c.theme), ("language", &c.language), ("motion", &c.motion), ("hotkey", &c.hotkey), ("hotkey_active", &c.hotkey_active)] {
        map.insert(k.into(), Value::String(v.clone()));
    }
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let text = serde_json::to_string_pretty(&Value::Object(map)).map_err(|e| e.to_string())?;
    // written beside, then moved over, so that a reader never sees half a file
    let tmp = path(root).with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path(root)).map_err(|e| format!("{}: {e}", path(root).display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oxelis-cfg-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_missing_or_damaged_file_means_everything_automatic() {
        let d = temp("missing");
        assert_eq!(load(&d), AppConfig::default());
        std::fs::write(path(&d), "{ not json").unwrap();
        assert_eq!(load(&d), AppConfig::default());
        std::fs::write(path(&d), r#"{"theme":"purple","motion":"reduce"}"#).unwrap();
        let c = load(&d);
        assert_eq!((c.theme.as_str(), c.motion.as_str()), ("auto", "reduce"), "an unknown theme falls back, a known motion stays");
    }

    #[test]
    fn what_is_saved_is_read_back() {
        let d = temp("roundtrip");
        let c = AppConfig { theme: "dark".into(), language: "zh-CN".into(), motion: "full".into(), hotkey: "Ctrl+Shift+A".into(), hotkey_active: "Ctrl+Shift+A".into() };
        save(&d, &c).unwrap();
        assert_eq!(load(&d), c);
    }
}
