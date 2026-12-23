//! Themes for the settings window (docs/design.md, "Settings theme"). A plugin folder may hold a
//! `theme.txt` of `key = value` lines; the window reads them once when it opens. A theme is data
//! only: colours and a few measures, no code runs.
//!
//! Colours: `light.bg = #F3F3F3`, `dark.accent = #FF8800`, ... for the names in `COLORS`.
//! Measures: `side_width`, `nav_height`, `radius`, `content_pad`, `gap` (all in dips, clamped);
//! `side = left | right` puts the navigation on the other side.

use std::collections::HashMap;
use std::path::Path;

pub const COLORS: [&str; 11] = ["bg", "side", "card", "border", "text", "sec", "accent", "on_accent", "hover", "off", "warn"];
/// (name, default, min, max)
const MEASURES: [(&str, f32, f32, f32); 5] = [
    ("side_width", 180.0, 140.0, 320.0),
    ("nav_height", 38.0, 28.0, 56.0),
    ("radius", 10.0, 0.0, 20.0),
    ("content_pad", 28.0, 12.0, 80.0),
    ("gap", 12.0, 0.0, 24.0),
];

#[derive(Default, Debug, Clone, PartialEq)]
pub struct Theme {
    colors: HashMap<String, (u8, u8, u8)>,
    measures: HashMap<String, f32>,
    pub side_right: bool,
}

fn hex(v: &str) -> Option<(u8, u8, u8)> {
    let v = v.strip_prefix('#')?;
    if v.len() != 6 || !v.is_ascii() {
        return None;
    }
    let n = |i: usize| u8::from_str_radix(&v[i..i + 2], 16).ok();
    Some((n(0)?, n(2)?, n(4)?))
}

impl Theme {
    /// Adds the lines of one theme file on top of what is there; a bad line is skipped.
    pub fn read(&mut self, text: &str) {
        for raw in text.lines() {
            let line = raw.trim().trim_start_matches('\u{feff}');
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            if let Some((mode, name)) = k.split_once('.') {
                if matches!(mode, "light" | "dark") && COLORS.contains(&name) {
                    if let Some(c) = hex(v) {
                        self.colors.insert(k.to_string(), c);
                    }
                }
            } else if k == "side" {
                self.side_right = v.eq_ignore_ascii_case("right");
            } else if MEASURES.iter().any(|m| m.0 == k) {
                if let Ok(n) = v.parse::<u16>() {
                    self.measures.insert(k.to_string(), n as f32);
                }
            }
        }
    }

    /// The themes of the plugin folders under `root`, in folder order (a later one wins).
    pub fn load(root: &Path) -> Theme {
        let mut t = Theme::default();
        let Ok(read) = std::fs::read_dir(root) else { return t };
        let mut dirs: Vec<_> = read.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for d in dirs {
            if !oxelis_ipc::config::plugin_enabled(&d) {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(d.join("theme.txt")) {
                t.read(&text);
            }
        }
        t
    }

    pub fn color(&self, dark: bool, name: &str) -> Option<(u8, u8, u8)> {
        self.colors.get(&format!("{}.{name}", if dark { "dark" } else { "light" })).copied()
    }

    /// A measure in dips, kept inside its limits.
    pub fn measure(&self, name: &str) -> f32 {
        let Some(&(_, def, lo, hi)) = MEASURES.iter().find(|m| m.0 == name) else { return 0.0 };
        self.measures.get(name).map_or(def, |v| v.clamp(lo, hi))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_theme_changes_nothing() {
        let t = Theme::default();
        assert_eq!(t.color(false, "bg"), None);
        assert_eq!(t.measure("side_width"), 180.0);
        assert_eq!(t.measure("radius"), 10.0);
        assert!(!t.side_right);
    }

    #[test]
    fn colours_measures_and_side_are_read_and_bad_lines_skipped() {
        let mut t = Theme::default();
        t.read("# x\nlight.accent = #FF8800\ndark.bg=#101010\nlight.nope = #000000\nlight.text = red\nradius = 12\ngap = soon\nside = Right\nnonsense");
        assert_eq!(t.color(false, "accent"), Some((255, 136, 0)));
        assert_eq!(t.color(true, "bg"), Some((16, 16, 16)));
        assert_eq!(t.color(false, "text"), None);
        assert_eq!(t.color(true, "accent"), None);
        assert_eq!(t.measure("radius"), 12.0);
        assert_eq!(t.measure("gap"), 12.0);
        assert!(t.side_right);
    }

    #[test]
    fn measures_stay_inside_their_limits_and_a_later_theme_wins() {
        let mut t = Theme::default();
        t.read("side_width = 9999\nnav_height = 1\nradius = 4");
        assert_eq!(t.measure("side_width"), 320.0);
        assert_eq!(t.measure("nav_height"), 28.0);
        t.read("radius = 6");
        assert_eq!(t.measure("radius"), 6.0);
    }

    #[test]
    fn themes_come_from_the_plugin_folders_in_order() {
        let root = std::env::temp_dir().join(format!("oxelis-theme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (d, body) in [("a", "radius = 2\nlight.bg = #111111"), ("b", "radius = 5")] {
            std::fs::create_dir_all(root.join(d)).unwrap();
            std::fs::write(root.join(d).join("theme.txt"), body).unwrap();
        }
        std::fs::create_dir_all(root.join("c")).unwrap(); // a plugin without a theme
        let t = Theme::load(&root);
        assert_eq!(t.measure("radius"), 5.0);
        assert_eq!(t.color(false, "bg"), Some((17, 17, 17)));
        assert_eq!(Theme::load(&root.join("missing")), Theme::default());
        let _ = std::fs::remove_dir_all(&root);
    }
}
