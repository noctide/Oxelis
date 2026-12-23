//! The toolbar under the selection (docs/design.md 31.3). The items
//! are data; only the placement and the hit
//! test are code, and they are tested without a screen.

use crate::select::Rect;

/// One button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: &'static str,
    /// What the tooltip says.
    pub tip: &'static str,
    /// What is drawn on the button (replaced by real icons later).
    pub glyph: &'static str,
    pub group: usize,
    /// False: drawn grey and does nothing yet.
    pub enabled: bool,
    /// The one highlighted button (the recognize button).
    pub primary: bool,
}

const fn item(id: &'static str, tip: &'static str, glyph: &'static str, group: usize, enabled: bool, primary: bool) -> Item {
    Item { id, tip, glyph, group, enabled, primary }
}

/// Marks where the plugin buttons go in `items`.
pub(crate) const PLUGINS_HERE: Item = item("ext:", "", "", 2, false, false);

/// One button per installed plugin. The strings live as long as the process: the worker is short-lived
/// and there are few plugins.
fn plugin_items() -> &'static [Item] {
    static ITEMS: std::sync::OnceLock<Vec<Item>> = std::sync::OnceLock::new();
    ITEMS.get_or_init(|| crate::ext::installed()
        .iter()
        .map(|p| {
            let id: &'static str = Box::leak(format!("ext:{}", p.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).into_boxed_str());
            let tip: &'static str = Box::leak(p.name.clone().into_boxed_str());
            let glyph: &'static str = Box::leak(p.name.chars().next().map(String::from).unwrap_or_else(|| "+".into()).into_boxed_str());
            item(id, tip, glyph, PLUGINS_HERE.group, true, false)
        })
        .collect())
}

/// Drawing, local effects, recognition and plugins, output, history, shortcuts.
pub fn items() -> Vec<Item> {
    let mut all = Vec::new();
    for it in base_items() {
        if it == PLUGINS_HERE {
            all.extend_from_slice(plugin_items());
        } else {
            all.push(it);
        }
    }
    all
}

pub(crate) fn base_items() -> Vec<Item> {
    vec![
        item("shape", "tb.shape", "□", 0, true, false),
        item("text", "tb.text", "T", 0, true, false),
        item("number", "tb.number", "①", 0, true, false),
        item("line", "tb.line", "╱", 0, true, false),
        item("pen", "tb.pen", "✎", 0, true, false),
        item("eraser", "tb.eraser", "⌫", 0, true, false),
        item("local", "tb.local", "▦", 1, true, false),
        item("pick", "tb.pick", "⌖", 1, true, false),
        item("ocr", "tb.ocr", "tb.glyph.ocr", 2, true, true),
        // installed plugins (src/ext.rs) sit beside the recognize button; the core ships none
        PLUGINS_HERE,
        item("rotate", "tb.rotate", "⟳", 3, true, false),
        item("pin", "tb.pin", "tb.glyph.pin", 3, true, false),
        item("copy", "tb.copy", "⧉", 3, true, false),
        item("save", "tb.save", "tb.glyph.save", 3, true, false),
        item("cancel", "tb.cancel", "✕", 3, true, false),
        item("undo", "tb.undo", "↶", 4, true, false),
        item("redo", "tb.redo", "↷", 4, true, false),
        item("clear", "tb.clear", "⌧", 4, true, false),
        item("help", "tb.help", "?", 5, true, false),
    ]
}

/// The active tool's variants, styles and colour/size controls (docs/design.md 31.4).
pub fn options(tool: &str, sub: &str) -> Vec<Item> {
    let mut v = Vec::new();
    match tool {
        "shape" => {
            v.push(item("shape:rect", "opt.rect", "□", 0, true, false));
            v.push(item("shape:ellipse", "opt.ellipse", "○", 0, true, false));
            v.push(item("shape:triangle", "opt.triangle", "△", 0, true, false));
            v.push(item("shape:star", "opt.star", "☆", 0, true, false));
            v.push(item("shape:polygon", "opt.polygon", "⬠", 0, true, false));
            v.push(item("shape:free", "opt.free", "〰", 0, true, false));
            v.push(item("style:outline", "opt.outline", "□", 1, true, false));
            v.push(item("style:dashed", "opt.dashed_outline", "╌", 1, true, false));
            v.push(item("style:fill", "opt.fill", "■", 1, true, false));
        }
        "line" => {
            v.push(item("line:plain", "opt.line_plain", "╱", 0, true, false));
            v.push(item("line:arrow", "opt.arrow", "↗", 0, true, false));
            v.push(item("line:double", "opt.double", "⤢", 0, true, false));
            v.push(item("bend", "opt.bend", "⌒", 0, true, false));
            v.push(item("line:s", "opt.s_curve", "S", 0, true, false));
            if sub == "selected" {
                v.push(item("line:add", "opt.add_point", "+", 0, true, false));
                v.push(item("line:remove", "opt.remove_point", "−", 0, true, false));
            }
        }
        "text" => {
            v.push(item("border", "opt.border", "▭", 0, true, false));
            v.push(item("color", "opt.color", "", 1, true, false));
            v.push(item("size", "opt.font_size", "", 1, true, false));
            return v;
        }
        "number" => {
            v.push(item("number:disc", "opt.disc", "❶", 0, true, false));
            v.push(item("number:ring", "opt.ring", "①", 0, true, false));
            v.push(item("number:square", "opt.square", "■", 0, true, false));
            v.push(item("number:frame", "opt.frame", "□", 0, true, false));
            v.push(item("color", "opt.color", "", 1, true, false));
            v.push(item("size", "opt.size", "", 1, true, false));
            return v;
        }
        "eraser" => {
            v.push(item("size", "opt.erase_range", "", 1, true, false));
            return v;
        }
        "local" => {
            v.push(item("local:mosaic", "opt.mosaic", "▦", 0, true, false));
            v.push(item("local:lens", "opt.lens", "◎", 0, true, false));
            v.push(item("local:focus", "opt.focus", "◩", 0, true, false));
            v.push(item("local:marker", "opt.marker", "▬", 0, true, false));
            if sub != "focus" {
                v.push(item("size", "opt.size_wheel", "", 1, true, false));
            }
            if sub == "marker" {
                v.push(item("color", "opt.color", "", 1, true, false));
            }
            return v;
        }
        "pick" => {
            v.push(item("pick:format", "opt.pick_format", "", 0, true, false));
            v.push(item("pick:sample", "opt.pick_sample", "", 0, true, false));
            return v;
        }
        _ => {}
    }
    if tool != "shape" {
        v.push(item("dash", "opt.solid", "—", 1, true, false));
        v.push(item("dash:dashed", "opt.dashed", "╌", 1, true, false));
    }
    v.push(item("color", "opt.color", "", 2, true, false));
    v.push(item("width", "opt.width", "", 2, true, false));
    v
}

/// The ready-made colours under the colour square.
pub const PALETTE: [u32; 12] = [
    0xE53935, 0xFB8C00, 0xFDD835, 0x43A047, 0x00ACC1, 0x1E88E5, 0x8E24AA, 0xD81B60, 0x000000, 0x757575, 0xFFFFFF, 0x6D4C41,
];

pub const BUTTON: i32 = 32;
pub const GAP: i32 = 2;
pub const GROUP_GAP: i32 = 12;
pub const PAD: i32 = 6;

/// The width of a button: the cells that show a number or a short word are wider than an icon.
pub fn width_of(id: &str) -> i32 {
    match id {
        "size" | "width" | "pick:format" | "pick:sample" => 52,
        _ => BUTTON,
    }
}

/// Where each item is, relative to the top-left corner of the bar, and the size of the bar.
pub fn layout(items: &[Item]) -> (Vec<Rect>, i32, i32) {
    let mut x = PAD;
    let mut rects = Vec::with_capacity(items.len());
    let mut last_group = None;
    for it in items {
        if let Some(g) = last_group {
            x += if g == it.group { GAP } else { GROUP_GAP };
        }
        let w = width_of(it.id);
        rects.push(Rect { x, y: PAD, w, h: BUTTON });
        x += w;
        last_group = Some(it.group);
    }
    (rects, x + PAD, BUTTON + 2 * PAD)
}

/// Where the bar goes: under the selection, left edges aligned; above it when there is no room
/// below; inside the selection's bottom when there is none above either. Always inside the frame.
pub fn place(sel: Rect, bar_w: i32, bar_h: i32, width: i32, height: i32) -> (i32, i32) {
    let margin = 10;
    let fits_below = sel.bottom() + margin + bar_h <= height;
    let fits_above = sel.y - margin - bar_h >= 0;
    let y = if fits_above && (crate::chrome::bar_above() || !fits_below) {
        sel.y - margin - bar_h
    } else if fits_below {
        sel.bottom() + margin
    } else {
        (sel.bottom() - bar_h - margin).max(0)
    };
    // right edge of the bar with the right edge of the selection when the bar is wider than the room
    let x = sel.x.min(width - bar_w).max(0);
    (x, y)
}

/// Keep both rows clickable when the main bar is inside a near-fullscreen selection.
pub fn options_y(bar: Rect, below: bool, row_h: i32, height: i32) -> i32 {
    let above = bar.y - 2 - row_h;
    let under = bar.bottom() + 2;
    let y = if above >= 0 && (!below || under + row_h > height) { above } else { under };
    y.clamp(0, (height - row_h).max(0))
}

/// Where the tooltip of a bar goes: on the side of `bar` that the other bar is not on; if that side
/// has no room, beyond the other bar.
pub fn tip_y(bar: Rect, other: Option<Rect>, lh: i32, height: i32) -> i32 {
    let above = bar.y - 6 - lh;
    let below = bar.bottom() + 6;
    match other {
        None => {
            if below + lh <= height {
                below
            } else {
                above.max(0)
            }
        }
        Some(o) if o.y >= bar.y => {
            // the other bar is below: prefer above, else under the other bar
            if above >= 0 {
                above
            } else {
                (o.bottom() + 6).min((height - lh).max(0))
            }
        }
        Some(o) => {
            // the other bar is above: prefer below, else over the other bar
            if below + lh <= height {
                below
            } else {
                (o.y - 6 - lh).max(0)
            }
        }
    }
}

/// The item under `p` (frame coordinates), given the bar's top-left corner.
pub fn hit(rects: &[Rect], origin: (i32, i32), p: (i32, i32)) -> Option<usize> {
    rects.iter().position(|r| {
        let (x, y) = (origin.0 + r.x, origin.1 + r.y);
        p.0 >= x && p.0 < x + r.w && p.1 >= y && p.1 < y + r.h
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_and_shortcuts_are_at_the_right_end() {
        let it = items();
        let groups: Vec<usize> = it.iter().map(|i| i.group).collect();
        assert!(groups.windows(2).all(|w| w[0] <= w[1]), "{groups:?}");
        assert!(it.iter().map(|i| i.id).collect::<Vec<_>>().ends_with(&["undo", "redo", "clear", "help"]));
        assert_eq!(it.iter().filter(|i| i.primary).count(), 1);
        assert!(it.iter().find(|i| i.primary).unwrap().id == "ocr");
        let mut ids: Vec<&str> = it.iter().map(|i| i.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), it.len(), "ids are unique");
    }

    #[test]
    fn groups_are_separated_by_a_wider_gap_than_buttons() {
        let it = items();
        let (rects, w, h) = layout(&it);
        assert_eq!(rects.len(), it.len());
        let first_gap = rects[1].x - rects[0].right();
        assert_eq!(first_gap, GAP);
        let k = it.iter().position(|i| i.group == 1).unwrap();
        assert_eq!(rects[k].x - rects[k - 1].right(), GROUP_GAP);
        assert_eq!(h, BUTTON + 2 * PAD);
        assert_eq!(w, rects.last().unwrap().right() + PAD);
    }

    #[test]
    fn the_bar_goes_below_the_selection_or_above_or_inside() {
        let (bw, bh) = (500, 44);
        let below = place(Rect { x: 100, y: 100, w: 200, h: 100 }, bw, bh, 1920, 1080);
        assert_eq!(below, (100, 210));
        let above = place(Rect { x: 100, y: 900, w: 200, h: 150 }, bw, bh, 1920, 1080);
        assert_eq!(above, (100, 900 - 10 - bh));
        let inside = place(Rect { x: 100, y: 5, w: 200, h: 1070 }, bw, bh, 1920, 1080);
        assert!(inside.1 > 5 && inside.1 + bh <= 1080, "{inside:?}");
        // near the right edge the bar moves left to stay in the frame
        let right = place(Rect { x: 1800, y: 100, w: 100, h: 100 }, bw, bh, 1920, 1080);
        assert_eq!(right.0, 1920 - bw);
    }

    #[test]
    fn options_flip_before_overlapping_the_main_bar() {
        let bar = Rect { x: 0, y: 1026, w: 640, h: 44 };
        assert_eq!(options_y(bar, true, 44, 1080), 980);
        assert_eq!(options_y(Rect { y: 10, ..bar }, false, 44, 1080), 56);
        assert_eq!(options_y(Rect { y: 400, ..bar }, true, 44, 1080), 446);
        assert_eq!(options_y(Rect { y: 400, ..bar }, false, 44, 1080), 354);
    }

    #[test]
    fn styles_are_explicit_and_grouped_before_colour_and_width() {
        for tool in ["line", "pen"] {
            let ids: Vec<&str> = options(tool, "rect").iter().map(|i| i.id).collect();
            assert!(ids.ends_with(&["dash", "dash:dashed", "color", "width"]), "{tool}");
        }
        let ids: Vec<_> = options("shape", "").iter().map(|i| i.id).collect();
        assert_eq!(ids, ["shape:rect", "shape:ellipse", "shape:triangle", "shape:star", "shape:polygon", "shape:free",
            "style:outline", "style:dashed", "style:fill", "color", "width"]);
    }

    #[test]
    fn every_tool_has_its_options_and_every_button_but_the_history_works() {
        assert_eq!(options("text", "").iter().map(|i| i.id).collect::<Vec<_>>(), ["border", "color", "size"]);
        assert_eq!(options("number", "").iter().map(|i| i.id).collect::<Vec<_>>(),
            ["number:disc", "number:ring", "number:square", "number:frame", "color", "size"]);
        assert_eq!(options("eraser", "").iter().map(|i| i.id).collect::<Vec<_>>(), ["size"]);
        let local = |sub: &str| options("local", sub).iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(local("mosaic"), ["local:mosaic", "local:lens", "local:focus", "local:marker", "size"]);
        assert_eq!(local("focus"), ["local:mosaic", "local:lens", "local:focus", "local:marker"]);
        assert_eq!(local("marker"), ["local:mosaic", "local:lens", "local:focus", "local:marker", "size", "color"]);
        assert_eq!(options("pick", "").iter().map(|i| i.id).collect::<Vec<_>>(), ["pick:format", "pick:sample"]);
        // nothing of the first row is left grey
        assert!(items().iter().all(|i| i.enabled), "{:?}", items().iter().filter(|i| !i.enabled).map(|i| i.id).collect::<Vec<_>>());
    }

    #[test]
    fn a_tooltip_never_lands_on_the_other_bar() {
        let bar = Rect { x: 100, y: 400, w: 500, h: 44 };
        let below_row = Rect { x: 100, y: 446, w: 400, h: 44 };
        let above_row = Rect { x: 100, y: 354, w: 400, h: 44 };
        // the options row is under the bar: the tip goes above it
        assert_eq!(tip_y(bar, Some(below_row), 24, 1080), 400 - 6 - 24);
        // the options row is above the bar: the tip goes below it
        assert_eq!(tip_y(bar, Some(above_row), 24, 1080), 444 + 6);
        // no options row: below, or above when there is no room below
        assert_eq!(tip_y(bar, None, 24, 1080), 450);
        assert_eq!(tip_y(Rect { x: 0, y: 1040, w: 500, h: 44 }, None, 24, 1080), 1040 - 6 - 24);
        // no room above the bar: beyond the options row, not on it
        let top_bar = Rect { x: 0, y: 10, w: 500, h: 44 };
        let row = Rect { x: 0, y: 56, w: 400, h: 44 };
        let y = tip_y(top_bar, Some(row), 24, 1080);
        assert!(y >= row.bottom(), "{y}");
    }

    #[test]
    fn a_click_finds_its_button_and_misses_the_gaps() {
        let it = items();
        let (rects, _, _) = layout(&it);
        let origin = (300, 400);
        let r = rects[3];
        assert_eq!(hit(&rects, origin, (origin.0 + r.x + 5, origin.1 + r.y + 5)), Some(3));
        assert_eq!(hit(&rects, origin, (origin.0 + r.right() + 1, origin.1 + r.y + 5)), None);
        assert_eq!(hit(&rects, origin, (origin.0 - 5, origin.1 + 10)), None);
    }

    #[test]
    fn number_cells_are_wide_enough_for_two_digits() {
        let row = options("pen", "");
        let (rects, w, _) = layout(&row);
        let size = row.iter().position(|i| i.id == "width").unwrap();
        assert!(rects[size].w >= 48);
        assert_eq!(w, rects.last().unwrap().right() + PAD);
    }
}
