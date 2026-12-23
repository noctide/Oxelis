//! The declarative contributions published by the optional plugin host.

use crate::toolbar::Item;

#[derive(Default)]
pub struct Extensions {
    pub guide_dark: Option<u32>,
    pub guide_light: Option<u32>,
    pub guide_mode: GuideMode,
    pub has_guide_mode: bool,
    pub ocr: Option<(String, String)>,
    icons: Vec<(String, Icon)>,
    toolbar: Option<Vec<String>>,
}

pub enum Icon {
    Glyph(String),
    Mask([u8; 32]),
}

impl Icon {
    fn parse(value: &str) -> Option<Self> {
        if let Some(hex) = value.strip_prefix("mask16:") {
            if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let mut mask = [0; 32];
            for (i, cell) in mask.iter_mut().enumerate() {
                *cell = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
            }
            Some(Self::Mask(mask))
        } else if (1..=4).contains(&value.chars().count()) && !value.chars().any(char::is_control) {
            Some(Self::Glyph(value.into()))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum GuideMode {
    #[default]
    Full,
    Short,
    Hidden,
}

impl Extensions {
    pub fn parse(text: &str) -> Self {
        let mut result = Self::default();
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            match key {
                "guide_dark" => result.guide_dark = crate::chrome::colour(value),
                "guide_light" => result.guide_light = crate::chrome::colour(value),
                "guide_mode" => { result.has_guide_mode = true; result.guide_mode = match value {
                    "short" => GuideMode::Short,
                    "hidden" => GuideMode::Hidden,
                    _ => GuideMode::Full,
                }; },
                "toolbar" => result.toolbar = Some(value.split(',').take(64).map(str::to_owned).collect()),
                "icon" => {
                    if let Some((id, value)) = value.split_once('\t') {
                        if let Some(icon) = Icon::parse(value) {
                            result.icons.push((id.into(), icon));
                        }
                    }
                }
                "ocr_provider" => {
                    if let Some((plugin, id)) = value.split_once('\t').filter(|(p, id)| !p.is_empty() && !id.is_empty()) {
                        result.ocr = Some((plugin.to_owned(), id.to_owned()));
                    }
                }
                _ => {}
            }
        }
        result
    }

    pub fn icon(&self, id: &str) -> Option<&Icon> {
        self.icons.iter().rev().find(|(key, _)| key == id).map(|(_, icon)| icon)
    }

    pub fn clear_toolbar(&mut self) { self.toolbar = None; }

    pub fn toolbar(&self, items: Vec<Item>) -> Vec<Item> {
        let Some(ids) = &self.toolbar else { return items };
        let mut out = Vec::new();
        for id in ids.iter().map(String::as_str).chain(["cancel"]) {
            if out.iter().any(|item: &Item| item.id == id) {
                continue;
            }
            if let Some(item) = items.iter().find(|item| item.id == id) {
                out.push(*item);
            }
        }
        // An empty or incompatible layout must leave the editor usable.
        if out.len() <= 1 { items } else { out }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contributions_are_replaceable_and_default_is_usable() {
        let supplied = Extensions::parse("guide_mode=short\nicon=ocr\tA\nicon=ocr\t字\ntoolbar=ocr,save,ocr\n");
        assert!(supplied.guide_mode == GuideMode::Short);
        assert!(matches!(supplied.icon("ocr"), Some(Icon::Glyph(glyph)) if glyph == "字"));
        let ids = |ext: &Extensions| ext.toolbar(crate::toolbar::items()).iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(&supplied), ["ocr", "save", "cancel"]);
        assert_eq!(ids(&Extensions::parse("toolbar=unknown")), ids(&Extensions::default()));
        assert!(Extensions::default().icon("ocr").is_none());
        assert!(matches!(Icon::parse(&format!("mask16:80{}", "00".repeat(31))), Some(Icon::Mask(mask)) if mask[0] == 0x80));
        assert!(Icon::parse("mask16:broken").is_none());
    }
}
