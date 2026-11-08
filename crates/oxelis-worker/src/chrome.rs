//! The look of Oxelis's own chrome (toolbars, panels, tooltips): two palettes, light "paper" and dark
//! "ink", chosen by how bright the screen under them is, and the cut-corner outline. The selection
//! frame and a pinned picture are plain rectangles and do not come from here.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// Colours as 0xRRGGBB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub bg: u32,
    pub line: u32,
    pub text: u32,
    /// Secondary text, disabled buttons.
    pub dim: u32,
    pub hover: u32,
    /// A selected button, the filled part of a slider.
    pub active: u32,
    /// Text on an active button.
    pub on_active: u32,
    pub grid: u32,
    pub amber: u32,
    pub red: u32,
}

/// The one accent: the translation, the selected tool, the primary button.
pub const ACCENT: u32 = 0x6078FE;

// What the enabled plugins chose (`plugins/runtime.txt`, written by the plugin host): 0x1000000 = nothing.
static ACCENT_NOW: AtomicU32 = AtomicU32::new(ACCENT);
static BAR_NOW: AtomicU32 = AtomicU32::new(NONE);
static BAR_ABOVE: AtomicBool = AtomicBool::new(false);
const NONE: u32 = 0x100_0000;

/// The accent in use.
pub fn accent() -> u32 {
    ACCENT_NOW.load(Relaxed)
}

/// Whether the bar prefers the place above the selection.
pub fn bar_above() -> bool {
    BAR_ABOVE.load(Relaxed)
}

fn colour(v: &str) -> Option<u32> {
    let h = v.strip_prefix('#')?;
    (h.len() == 6).then(|| u32::from_str_radix(h, 16).ok()).flatten()
}

/// Reads `plugins/runtime.txt`: `accent=#rrggbb`, `bar=#rrggbb`, `bar_position=top`. A missing or odd
/// file changes nothing.
pub fn load_runtime() {
    let text = std::fs::read_to_string(oxelis_ipc::config::dir().join("plugins").join("runtime.txt")).unwrap_or_default();
    let (mut a, mut b, mut top) = (ACCENT, NONE, false);
    for (k, v) in oxelis_ipc::config::parse(&text) {
        match k.as_str() {
            "accent" => a = colour(&v).unwrap_or(a),
            "bar" => b = colour(&v).unwrap_or(b),
            "bar_position" => top = v == "top",
            _ => {}
        }
    }
    ACCENT_NOW.store(a, Relaxed);
    BAR_NOW.store(b, Relaxed);
    BAR_ABOVE.store(top, Relaxed);
}

pub const DARK: Palette = Palette {
    bg: 0x1C2229,
    line: 0x2F3842,
    text: 0xE8ECF2,
    dim: 0x8B97A5,
    hover: 0x2B343E,
    active: ACCENT,
    on_active: 0xFFFFFF,
    grid: 0x2B343E,
    amber: 0x5C4610,
    red: 0x6E222A,
};

pub const LIGHT: Palette = Palette {
    bg: 0xF1F3F6,
    line: 0xC7CED6,
    text: 0x13171B,
    dim: 0x7C8896,
    hover: 0xE0E4EA,
    active: ACCENT,
    on_active: 0xFFFFFF,
    grid: 0xDDE2E8,
    amber: 0xFFE7B8,
    red: 0xFFD0D0,
};

/// Which palette suits a screen of this mean brightness (0..1): bright content gets paper, dark
/// content gets ink.
pub fn for_luma(luma: f32) -> Palette {
    let mut p = if luma >= 0.5 { LIGHT } else { DARK };
    if p.active == ACCENT {
        p.active = accent();
    }
    let bar = BAR_NOW.load(Relaxed);
    if bar != NONE {
        p.bg = bar;
    }
    p
}

/// Mean brightness (0..1) of a BGRA frame, from a sparse grid of about 400 samples.
pub fn mean_luma(bgra: &[u8], w: i32, h: i32) -> f32 {
    if w <= 0 || h <= 0 || bgra.len() < (w as usize * h as usize * 4) {
        return 0.0;
    }
    let (nx, ny) = (24, 16);
    let mut sum = 0.0f32;
    for j in 0..ny {
        for i in 0..nx {
            let (x, y) = ((i * w + w / 2) / nx, (j * h + h / 2) / ny);
            let o = (y.min(h - 1) as usize * w as usize + x.min(w - 1) as usize) * 4;
            sum += (0.2126 * bgra[o + 2] as f32 + 0.7152 * bgra[o + 1] as f32 + 0.0722 * bgra[o] as f32) / 255.0;
        }
    }
    sum / (nx * ny) as f32
}

/// The outline of a box with its top-left and bottom-right corners cut off by `cut` pixels: the one
/// shape of Oxelis's own chrome. Points are in clockwise order; `right`/`bottom` are exclusive.
pub fn cut_outline(x: i32, y: i32, right: i32, bottom: i32, cut: i32) -> [(i32, i32); 6] {
    let c = cut.min((right - x) / 2).min((bottom - y) / 2).max(0);
    let (r, b) = (right - 1, bottom - 1);
    [(x + c, y), (r, y), (r, b - c), (r - c, b), (x, b), (x, y + c)]
}

/// A shortcut as keycaps: alternatives (separated by ", " or "、") each made of keys joined by "+".
pub fn key_caps(keys: &str) -> Vec<Vec<String>> {
    keys.split([',', '、'])
        .map(|alt| alt.split('+').map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).collect::<Vec<_>>())
        .filter(|a| !a.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bright_screens_get_paper_and_dark_ones_ink() {
        assert_eq!(for_luma(0.9), LIGHT);
        assert_eq!(for_luma(0.1), DARK);
        let white = vec![255u8; 100 * 100 * 4];
        let black = vec![0u8; 100 * 100 * 4];
        assert!(mean_luma(&white, 100, 100) > 0.99);
        assert!(mean_luma(&black, 100, 100) < 0.01);
        assert_eq!(mean_luma(&[], 10, 10), 0.0);
    }

    #[test]
    fn shortcuts_split_into_keycaps() {
        assert_eq!(key_caps("Ctrl+Z, Ctrl+Y"), vec![vec!["Ctrl", "Z"], vec!["Ctrl", "Y"]]);
        assert_eq!(key_caps("F1、?"), vec![vec!["F1"], vec!["?"]]);
        assert_eq!(key_caps("1–6"), vec![vec!["1–6"]]);
        assert_eq!(key_caps("Arrow keys"), vec![vec!["Arrow keys"]]);
    }

    #[test]
    fn the_cut_never_exceeds_half_of_a_small_box() {
        let o = cut_outline(10, 10, 30, 22, 6);
        assert_eq!(o[0], (16, 10));
        assert_eq!(o[5], (10, 16));
        let tiny = cut_outline(0, 0, 6, 6, 6);
        assert!(tiny.iter().all(|&(x, y)| (0..6).contains(&x) && (0..6).contains(&y)));
    }

    #[test]
    fn text_is_readable_on_its_background() {
        let lum = |c: u32| 0.2126 * ((c >> 16) & 0xFF) as f32 + 0.7152 * ((c >> 8) & 0xFF) as f32 + 0.0722 * (c & 0xFF) as f32;
        for p in [DARK, LIGHT] {
            assert!((lum(p.text) - lum(p.bg)).abs() > 120.0);
            assert!((lum(p.dim) - lum(p.bg)).abs() > 40.0);
        }
    }
}

#[cfg(test)]
mod runtime_tests {
    use super::colour;

    #[test]
    fn plugin_colours_are_six_hex_digits() {
        assert_eq!(colour("#ffb300"), Some(0xFFB300));
        assert_eq!(colour("ffb300"), None);
        assert_eq!(colour("#fb0"), None);
        assert_eq!(colour("#gggggg"), None);
    }
}
