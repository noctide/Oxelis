//! Capture preferences shared by the settings window and the on-demand editor.
use crate::toolbar::{self, Item};
use oxelis_ipc::config;

pub use crate::icons::render as render_icon;
pub use crate::chrome::{GRAPHITE as PREVIEW, ICON_PX as ICON_SIZE};
pub const LAYOUT: &str = "capture_toolbar";
pub const GUIDE: &str = "capture_guide";
pub const OPTIONS: &str = "capture_tools";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Flag { Hints, Tips, Coordinates, Dimensions, Windows, Align, Remember }

impl Flag {
    pub const ALL: [Self; 7] = [Self::Hints, Self::Tips, Self::Coordinates, Self::Dimensions,
        Self::Windows, Self::Align, Self::Remember];

    pub fn key(self) -> &'static str {
        match self {
            Self::Hints => "capture_hints",
            Self::Tips => "capture_tips",
            Self::Coordinates => "capture_coordinates",
            Self::Dimensions => "capture_dimensions",
            Self::Windows => "capture_windows",
            Self::Align => "capture_align",
            Self::Remember => "capture_remember",
        }
    }
}

#[derive(Clone)]
pub struct Preferences {
    flags: [bool; 7],
    pub guide: usize,
    pub layout: Vec<(&'static str, bool)>,
}

impl Preferences {
    pub fn load() -> Self { Self::parse(&config::read_all()) }

    pub fn parse(values: &[(String, String)]) -> Self {
        let get = |key: &str| values.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        let flags = Flag::ALL.map(|flag| match get(flag.key()) {
            Some("1") => true,
            Some("0") => false,
            _ => !matches!(flag, Flag::Hints | Flag::Coordinates),
        });
        let guide = match get(GUIDE) { Some("0") => 0, Some("2") => 2, _ => 1 };
        let mut available = toolbar::base_items();
        available.retain(|i| *i != toolbar::PLUGINS_HERE);
        let mut layout = Vec::new();
        for entry in get(LAYOUT).unwrap_or("").split(',') {
            let id = entry.trim_start_matches('-');
            if let Some(i) = available.iter().position(|it| it.id == id) {
                layout.push((available.remove(i).id, id == "cancel" || !entry.starts_with('-')));
            }
        }
        layout.extend(available.into_iter().map(|it| (it.id, true)));
        Self { flags, guide, layout }
    }

    pub fn on(&self, flag: Flag) -> bool { self.flags[flag as usize] }

    pub fn toggle(&mut self, flag: Flag) -> std::io::Result<()> {
        let next = !self.on(flag);
        config::set(flag.key(), if next { "1" } else { "0" })?;
        self.flags[flag as usize] = next;
        Ok(())
    }

    pub fn layout_text(&self) -> String {
        self.layout.iter().map(|(id, show)| if *show { id.to_string() } else { format!("-{id}") })
            .collect::<Vec<_>>().join(",")
    }

    pub(crate) fn arrange(&self, items: Vec<Item>) -> Vec<Item> {
        let mut result = Vec::new();
        for &(id, show) in &self.layout {
            if show {
                if let Some(&item) = items.iter().find(|it| it.id == id) { result.push(item); }
            }
            if id == "ocr" { result.extend(items.iter().filter(|it| it.id.starts_with("ext:")).copied()); }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_round_trip_skips_unknown_and_duplicate_items_and_keeps_cancel() {
        let prefs = Preferences::parse(&[(LAYOUT.into(), "save,-pen,save,bad,-cancel,shape".into())]);
        let restored = Preferences::parse(&[(LAYOUT.into(), prefs.layout_text())]);
        assert_eq!(restored.layout, prefs.layout);
        let visible = restored.arrange(toolbar::base_items().into_iter().filter(|i| *i != toolbar::PLUGINS_HERE).collect());
        assert_eq!(visible[0].id, "save");
        assert_eq!(visible[1].id, "cancel");
        assert!(!visible.iter().any(|i| i.id == "pen"));
        assert_eq!(visible.len()+1, prefs.layout.len());
        assert!(!prefs.on(Flag::Hints) && prefs.on(Flag::Tips) && prefs.on(Flag::Remember));
    }
}
