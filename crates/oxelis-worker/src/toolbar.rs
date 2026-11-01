//! The toolbar under the selection (docs/design.md 31.3): five groups of icon buttons. The items
//! are data, so that core and plugins register theirs the same way; only the placement and the hit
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
    /// The one highlighted button (the translate button is purple).
    pub primary: bool,
}

const fn item(id: &'static str, tip: &'static str, glyph: &'static str, group: usize, enabled: bool, primary: bool) -> Item {
    Item { id, tip, glyph, group, enabled, primary }
}

/// The built-in buttons, in the order of the five groups: draw, history, local and colour, recognize, output.
pub fn items() -> Vec<Item> {
    vec![
        item("shape", "形状", "□", 0, false, false),
        item("text", "文字", "T", 0, false, false),
        item("number", "序号", "①", 0, false, false),
        item("line", "线条", "╱", 0, false, false),
        item("pen", "手写笔", "✎", 0, false, false),
        item("eraser", "擦除", "⌫", 0, false, false),
        item("undo", "撤回", "↶", 1, false, false),
        item("redo", "恢复", "↷", 1, false, false),
        item("clear", "清屏", "⌧", 1, false, false),
        item("local", "局部（马赛克、放大镜、聚焦、高亮）", "▦", 2, false, false),
        item("pick", "取色", "⌖", 2, false, false),
        item("translate", "翻译", "译", 3, true, true),
        item("ocr", "文字识别", "识", 3, true, false),
        item("pin", "钉图", "钉", 4, false, false),
        item("copy", "复制图片", "⧉", 4, true, false),
        item("save", "保存", "存", 4, true, false),
        item("cancel", "取消", "✕", 4, true, false),
    ]
}

pub const BUTTON: i32 = 32;
pub const GAP: i32 = 2;
pub const GROUP_GAP: i32 = 12;
pub const PAD: i32 = 6;

/// Where each item is, relative to the top-left corner of the bar, and the size of the bar.
pub fn layout(items: &[Item]) -> (Vec<Rect>, i32, i32) {
    let mut x = PAD;
    let mut rects = Vec::with_capacity(items.len());
    let mut last_group = None;
    for it in items {
        if let Some(g) = last_group {
            x += if g == it.group { GAP } else { GROUP_GAP };
        }
        rects.push(Rect { x, y: PAD, w: BUTTON, h: BUTTON });
        x += BUTTON;
        last_group = Some(it.group);
    }
    (rects, x + PAD, BUTTON + 2 * PAD)
}

/// Where the bar goes: under the selection, left edges aligned; above it when there is no room
/// below; inside the selection's bottom when there is none above either. Always inside the frame.
pub fn place(sel: Rect, bar_w: i32, bar_h: i32, width: i32, height: i32) -> (i32, i32) {
    let margin = 10;
    let y = if sel.bottom() + margin + bar_h <= height {
        sel.bottom() + margin
    } else if sel.y - margin - bar_h >= 0 {
        sel.y - margin - bar_h
    } else {
        (sel.bottom() - bar_h - margin).max(0)
    };
    // right edge of the bar with the right edge of the selection when the bar is wider than the room
    let x = sel.x.min(width - bar_w).max(0);
    (x, y)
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
    fn there_are_five_groups_in_the_order_of_the_design() {
        let it = items();
        let groups: Vec<usize> = it.iter().map(|i| i.group).collect();
        assert!(groups.windows(2).all(|w| w[0] <= w[1]), "{groups:?}");
        assert_eq!(*groups.last().unwrap(), 4);
        assert_eq!(it.iter().filter(|i| i.primary).count(), 1);
        assert!(it.iter().find(|i| i.primary).unwrap().id == "translate");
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
    fn a_click_finds_its_button_and_misses_the_gaps() {
        let it = items();
        let (rects, _, _) = layout(&it);
        let origin = (300, 400);
        let r = rects[3];
        assert_eq!(hit(&rects, origin, (origin.0 + r.x + 5, origin.1 + r.y + 5)), Some(3));
        assert_eq!(hit(&rects, origin, (origin.0 + r.right() + 1, origin.1 + r.y + 5)), None);
        assert_eq!(hit(&rects, origin, (origin.0 - 5, origin.1 + 10)), None);
    }
}
