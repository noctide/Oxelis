//! Finding text the detector missed: rows that have ink but lie outside every detected box.
//!
//! A lone `{` or `}` on its own line gives the detector too little to react to. Such a line sits
//! between (or right after) detected lines, so the rows it occupies are not covered by any box.
//! The recognizer, which does not need the detector, can still read the crop.

use crate::det::DetBox;

/// A region to hand to the recognizer, in pixels: `[x0, x1) x [y0, y1)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
}

const INK_THRESHOLD: i32 = 60;
const MARGIN: usize = 6;

/// Typical background color: the per-channel median of a sparse sample of the image.
pub fn background(bgra: &[u8], w: usize, h: usize) -> [u8; 3] {
    let mut ch: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for y in (0..h).step_by(5) {
        for x in (0..w).step_by(5) {
            let p = (y * w + x) * 4;
            for (c, v) in ch.iter_mut().enumerate() {
                v.push(bgra[p + c]);
            }
        }
    }
    let mut out = [0u8; 3];
    for (c, v) in ch.iter_mut().enumerate() {
        v.sort_unstable();
        out[c] = v.get(v.len() / 2).copied().unwrap_or(0);
    }
    out
}

pub fn is_ink(bgra: &[u8], i: usize, bg: [u8; 3]) -> bool {
    (0..3).any(|c| (bgra[i * 4 + c] as i32 - bg[c] as i32).abs() > INK_THRESHOLD)
}

/// Does `r` cover a good part of `b`? A region found as "ink outside every box" can still enclose a
/// detected box when the ink is the background of a widget (a green "Signed in" pill around a text
/// the detector did find); reading it again would only duplicate that text.
pub fn encloses(r: &Region, b: &DetBox) -> bool {
    let w = (r.x1 as f32).min(b.x1) - (r.x0 as f32).max(b.x0);
    let h = (r.y1 as f32).min(b.y1) - (r.y0 as f32).max(b.y0);
    if w <= 0.0 || h <= 0.0 {
        return false;
    }
    let area = ((b.x1 - b.x0) * (b.y1 - b.y0)).max(1.0);
    w * h / area > 0.5
}

/// Blank stretch, in text heights, that separates two independent pieces of uncovered ink on the same
/// rows (a line of text in one column, something else far to its right).
const CLUSTER_GAP: f32 = 2.5;

/// How far, in text heights, a detected box also counts as covering the ink around it.
const COVER_SLOP: f32 = 0.12;

/// Regions with ink that no detected box covers, near the detected text.
///
/// Coverage is two-dimensional: a pixel is covered only if it lies inside some box. (An earlier
/// version looked at rows only, so a line of text beside a box of another column was taken for
/// covered: a Chrome menu on the right hid the first line of a bullet list on the left.)
pub fn uncovered_ink(bgra: &[u8], w: usize, h: usize, boxes: &[DetBox]) -> Vec<Region> {
    if boxes.is_empty() || w == 0 || h == 0 {
        return Vec::new();
    }
    let mut heights: Vec<f32> = boxes.iter().map(|b| b.y1 - b.y0).collect();
    heights.sort_by(|a, b| a.total_cmp(b));
    let typ = heights[heights.len() / 2].max(8.0);

    // only look near the detected text: a gap line belongs to a block of lines
    let top = (boxes.iter().map(|b| b.y0).fold(f32::INFINITY, f32::min) - 2.0 * typ).max(0.0) as usize;
    let bottom = ((boxes.iter().map(|b| b.y1).fold(0.0, f32::max) + 2.0 * typ) as usize).min(h);

    let mut covered = vec![false; w * h];
    for b in boxes {
        // a little more than the box: anti-aliased edges and descenders poke out of a tight box and
        // would otherwise tie the lines of a paragraph to an icon column beside it
        let slop = (COVER_SLOP * typ).max(1.0) as i64;
        let (x0, x1) = ((b.x0.floor() as i64 - slop).max(0) as usize, ((b.x1.ceil() as usize) + slop as usize).min(w));
        let (y0, y1) = ((b.y0.floor() as i64 - slop).max(0) as usize, ((b.y1.ceil() as usize) + slop as usize).min(h));
        for y in y0..y1 {
            covered[y * w + x0..y * w + x1].fill(true);
        }
    }
    let bg = background(bgra, w, h);
    // Long vertical lines (the frame of the selection, an indent guide, a scroll bar) are not text,
    // and one that runs along the whole block would tie every row of ink into one tall group.
    let mut vertical = vec![false; w];
    for (x, v) in vertical.iter_mut().enumerate() {
        let (mut run, mut best) = (0usize, 0usize);
        for y in 0..h {
            if is_ink(bgra, y * w + x, bg) {
                run += 1;
                best = best.max(run);
            } else {
                run = 0;
            }
        }
        *v = best as f32 >= 2.5 * typ;
    }
    let free_ink = |x: usize, y: usize| !vertical[x] && !covered[y * w + x] && is_ink(bgra, y * w + x, bg);

    // rows that carry uncovered ink (a couple of stray pixels do not count), grouped
    let mut groups: Vec<(usize, usize)> = Vec::new();
    for y in top..bottom {
        if (0..w).filter(|&x| free_ink(x, y)).take(2).count() < 2 {
            continue;
        }
        match groups.last_mut() {
            Some(g) if y - g.1 <= 2 => g.1 = y,
            _ => groups.push((y, y)),
        }
    }

    let mut out = Vec::new();
    for (y0, y1) in groups {
        let rows = y1 - y0 + 1;
        if rows < 5 || rows as f32 > 3.0 * typ {
            continue; // a speck, or something much too tall to be one line of text
        }
        let cols: Vec<usize> = (0..w).filter(|&x| (y0..=y1).any(|y| free_ink(x, y))).collect();
        // independent pieces: split where the blank stretch is wide
        let mut clusters: Vec<(usize, usize)> = Vec::new();
        for &x in &cols {
            match clusters.last_mut() {
                Some(c) if (x - c.1) as f32 <= CLUSTER_GAP * typ => c.1 = x,
                _ => clusters.push((x, x)),
            }
        }
        for (xa, xb) in clusters {
            if xb - xa < 1 {
                continue;
            }
            // a margin of background helps the recognizer, but must not take in a neighbouring box
            let blocked = |x: usize| (y0..=y1).any(|y| covered[y * w + x]);
            let left = (xa.saturating_sub(MARGIN)..xa).rev().find(|&x| blocked(x)).map_or(xa.saturating_sub(MARGIN), |x| x + 1);
            let right = (xb + 1..(xb + 1 + MARGIN).min(w)).find(|&x| blocked(x)).unwrap_or((xb + 1 + MARGIN).min(w));
            out.push(Region { x0: left, y0: y0.saturating_sub(MARGIN / 2), x1: right, y1: (y1 + 1 + MARGIN / 2).min(h) });
        }
    }
    out
}

/// Longest blank stretch, in text heights, that is still "the same word or symbol run" when growing
/// a box sideways. Glyphs of a run are 1-2 px apart; menu icons are 10+ px from their label.
const EXTEND_GAP: f32 = 0.15;

/// The same toward the right, where a line that the detector cut short continues after a word
/// space (a monospace space is about half a text height wide). To the left a gap that wide would
/// swallow the icon of a menu row.
const EXTEND_GAP_RIGHT: f32 = 0.65;

/// Grows `b` left and right over ink that sits right next to it and is covered by no other box.
///
/// The detector decides where a line starts and ends from a blurry probability map, so a box can
/// begin a pixel too far right and leave the first characters outside. A dim `///` at the start of
/// a comment was left out of its line in about half the runs, depending on where the selection
/// started. Only the middle of the box's height is looked at, so ink of the lines above and below
/// does not count. The growth stops at a blank stretch wider than `EXTEND_GAP` text heights, at
/// another box on the same row, and after at most four text heights per side.
pub fn extend_over_ink(bgra: &[u8], w: usize, h: usize, b: &DetBox, others: &[DetBox], bg: [u8; 3]) -> DetBox {
    let bh = b.y1 - b.y0;
    if bh < 4.0 || w == 0 || h == 0 {
        return *b;
    }
    let band_top = ((b.y0 + 0.2 * bh).floor().max(0.0) as usize).min(h - 1);
    let band_bottom = ((b.y1 - 0.2 * bh).ceil().max(0.0) as usize).clamp(band_top + 1, h);
    let col_has_ink = |x: usize| (band_top..band_bottom).any(|y| is_ink(bgra, y * w + x, bg));
    let max_gap = (EXTEND_GAP * bh).max(2.0) as usize;
    let max_gap_right = (EXTEND_GAP_RIGHT * bh).max(2.0) as usize;
    let reach = (4.0 * bh) as usize;

    // never grow into columns that another box on this row already covers (boxes may overlap: the
    // lone `{` of a JSON line and the text after it)
    let same_row = |o: &DetBox| o.y1.min(b.y1) - o.y0.max(b.y0) > 0.5 * bh.min(o.y1 - o.y0);
    let covered = |x: usize| others.iter().any(|o| same_row(o) && (x as f32) >= o.x0 && (x as f32) < o.x1);

    let start = b.x0.floor().max(0.0) as usize;
    let mut x0 = start;
    let mut gap = 0;
    let mut x = start;
    while x > 0 && start - x < reach {
        x -= 1;
        if covered(x) {
            break;
        }
        if col_has_ink(x) {
            x0 = x;
            gap = 0;
        } else {
            gap += 1;
            if gap > max_gap {
                break;
            }
        }
    }
    let mut x1 = (b.x1.ceil() as usize).min(w);
    gap = 0;
    x = x1;
    let right_end = w.min(x1 + reach);
    while x < right_end {
        if covered(x) {
            break;
        }
        if col_has_ink(x) {
            x1 = x + 1;
            gap = 0;
        } else {
            gap += 1;
            if gap > max_gap_right {
                break;
            }
        }
        x += 1;
    }
    // one pixel of margin, as the unclipped detector boxes have
    DetBox { x0: (x0.saturating_sub(1)) as f32, x1: ((x1 + 1).min(w)) as f32, ..*b }
}

/// Two boxes of one row may overlap where the detector found the end of a line twice (a long line
/// whose last word got a box of its own as well). The word would be read twice, the first time as a
/// meaningless sliver at the end of the long line. A box that starts in the second half of another
/// box on the same row takes that box's tail over.
pub fn clip_overlaps(mut boxes: Vec<DetBox>) -> Vec<DetBox> {
    let starts: Vec<DetBox> = boxes.clone();
    for b in &mut boxes {
        let bh = b.y1 - b.y0;
        for o in &starts {
            let overlap_y = o.y1.min(b.y1) - o.y0.max(b.y0);
            if overlap_y > 0.5 * bh.min(o.y1 - o.y0) && o.x0 > b.x0 + 0.5 * (b.x1 - b.x0) && o.x0 < b.x1 {
                b.x1 = b.x1.min(o.x0 - 1.0);
            }
        }
    }
    boxes
}

/// Joins boxes of one line that the detector cut apart although nothing but a hair of space
/// separates them (`///` and `<summary>` came out as two boxes). The recognizer reads a whole
/// line far better than the stub of a few glyphs, which has no context. `joinable[i]` says whether
/// box `i` may be joined to the box on its right (only a stub that read as slashes may: a menu icon
/// next to its label is a box in touching distance too, and must stay apart). The joining distance
/// is well below a word space, so separate UI items and table cells stay apart.
pub fn merge_neighbours(boxes: Vec<DetBox>, joinable: &[bool], max_gap_ratio: f32) -> Vec<DetBox> {
    let mut items: Vec<(DetBox, bool)> = boxes.into_iter().zip(joinable.iter().copied().chain(std::iter::repeat(false))).collect();
    loop {
        let mut merged = false;
        'search: for i in 0..items.len() {
            if !items[i].1 {
                continue;
            }
            for j in 0..items.len() {
                if i == j {
                    continue;
                }
                let (a, b) = (items[i].0, items[j].0);
                let (ha, hb) = (a.y1 - a.y0, b.y1 - b.y0);
                let overlap = a.y1.min(b.y1) - a.y0.max(b.y0);
                if overlap < 0.6 * ha.min(hb) {
                    continue;
                }
                let gap = b.x0 - a.x1; // a is the left one
                if gap > max_gap_ratio * ha.min(hb) || gap < -0.5 * ha.min(hb) || b.x0 < a.x0 {
                    continue;
                }
                items[i] = (DetBox { x0: a.x0, y0: a.y0.min(b.y0), x1: a.x1.max(b.x1), y1: a.y1.max(b.y1), score: a.score.min(b.score) }, false);
                items.remove(j);
                merged = true;
                break 'search;
            }
        }
        if !merged {
            return items.into_iter().map(|(b, _)| b).collect();
        }
    }
}

#[cfg(test)]
mod tests {
    fn bx(x0: f32, x1: f32) -> DetBox {
        DetBox { x0, y0: 10.0, x1, y1: 30.0, score: 0.9 }
    }

    /// Dark 80x120 image with a vertical line along the whole left side (a selection frame) and a
    /// thin glyph of two pixels' width and 13 rows between two detected lines.
    fn frame_and_thin_glyph() -> (Vec<u8>, Vec<DetBox>) {
        let (w, h) = (80usize, 120usize);
        let mut img = vec![18u8; w * h * 4];
        let mut paint = |x: usize, y: usize| img[(y * w + x) * 4..(y * w + x) * 4 + 3].fill(200);
        for y in 0..h {
            paint(3, y);
        }
        for y in 50..63 {
            paint(20, y);
            paint(21, y);
        }
        let boxes = vec![
            DetBox { x0: 15.0, y0: 20.0, x1: 70.0, y1: 40.0, score: 0.9 },
            DetBox { x0: 15.0, y0: 70.0, x1: 70.0, y1: 90.0, score: 0.9 },
        ];
        (img, boxes)
    }

    #[test]
    fn a_thin_glyph_between_lines_is_found_despite_a_frame_line_beside_it() {
        let (img, boxes) = frame_and_thin_glyph();
        let regions = uncovered_ink(&img, 80, 120, &boxes);
        assert_eq!(regions.len(), 1, "{regions:?}");
        assert!(regions[0].x0 <= 20 && regions[0].x1 >= 22 && regions[0].y0 <= 50 && regions[0].y1 >= 63);
    }

    #[test]
    fn a_box_that_starts_inside_the_tail_of_another_clips_it() {
        let long = DetBox { x0: 8.0, y0: 10.0, x1: 615.0, y1: 30.0, score: 0.9 };
        let last_word = DetBox { x0: 604.0, y0: 11.0, x1: 680.0, y1: 29.0, score: 0.9 };
        let out = clip_overlaps(vec![long, last_word]);
        assert_eq!(out[0].x1, 603.0);
        assert_eq!(out[1].x0, 604.0);
        // a lone brace inside the start of a long box is left alone
        let brace = DetBox { x0: 10.0, y0: 10.0, x1: 20.0, y1: 30.0, score: 0.9 };
        assert_eq!(clip_overlaps(vec![long, brace])[0].x1, 615.0);
    }

    #[test]
    fn merge_joins_touching_boxes_of_one_line() {
        // `///` and `<summary>` cut apart with a 1 px hair between them
        let m = merge_neighbours(vec![bx(17.0, 48.0), bx(49.0, 125.0)], &[true, false], 0.3);
        assert_eq!(m.len(), 1);
        assert_eq!((m[0].x0, m[0].x1), (17.0, 125.0));
    }

    #[test]
    fn merge_keeps_items_a_word_space_apart() {
        // 20 px text: a gap of 12 px (0.6 heights) is a real separation, e.g. two menu items
        assert_eq!(merge_neighbours(vec![bx(0.0, 40.0), bx(52.0, 90.0)], &[true, false], 0.3).len(), 2);
    }

    #[test]
    fn merge_leaves_a_stub_that_is_not_marked_joinable() {
        // a menu icon touching its label
        assert_eq!(merge_neighbours(vec![bx(17.0, 48.0), bx(49.0, 125.0)], &[false, false], 0.3).len(), 2);
    }

    #[test]
    fn merge_ignores_other_lines() {
        let below = DetBox { x0: 41.0, y0: 40.0, x1: 90.0, y1: 60.0, score: 0.9 };
        assert_eq!(merge_neighbours(vec![bx(0.0, 40.0), below], &[true, false], 0.3).len(), 2);
    }

    use super::*;

    const W: usize = 120;
    const H: usize = 100;

    fn blank() -> Vec<u8> {
        let mut px = vec![255u8; W * H * 4]; // white background, opaque
        for p in px.chunks_exact_mut(4) {
            p[3] = 255;
        }
        px
    }

    fn ink(px: &mut [u8], x0: usize, y0: usize, x1: usize, y1: usize) {
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * W + x) * 4;
                px[i..i + 3].fill(0);
            }
        }
    }

    fn det(y0: f32, y1: f32) -> DetBox {
        DetBox { x0: 5.0, y0, x1: 110.0, y1, score: 0.9 }
    }

    #[test]
    fn finds_a_lone_symbol_between_two_detected_lines() {
        let mut px = blank();
        ink(&mut px, 10, 10, 100, 25); // line 1 (detected)
        ink(&mut px, 10, 34, 14, 48); // a lone "{": ink, but not detected
        ink(&mut px, 10, 58, 100, 73); // line 2 (detected)
        let found = uncovered_ink(&px, W, H, &[det(8.0, 27.0), det(56.0, 75.0)]);
        assert_eq!(found.len(), 1, "{found:?}");
        let r = found[0];
        assert!(r.y0 <= 34 && r.y1 >= 48 && r.x0 <= 10 && r.x1 >= 14, "{r:?}");
        assert!(r.y0 > 27 && r.y1 < 56, "must stay between the two lines: {r:?}");
    }

    #[test]
    fn finds_a_lone_symbol_after_the_last_line() {
        let mut px = blank();
        ink(&mut px, 10, 10, 100, 25);
        ink(&mut px, 10, 36, 16, 50); // closing "}" below the last detected line
        let found = uncovered_ink(&px, W, H, &[det(8.0, 27.0)]);
        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn a_line_beside_a_box_of_another_column_is_found() {
        // a bullet line on the left (x 5..90, rows 10..24) with no box, and a box of a menu on the
        // right that covers the same rows (x 95..118): the rows alone would say "covered"
        let mut px = blank();
        ink(&mut px, 5, 10, 90, 24); // the missed line
        ink(&mut px, 98, 12, 116, 26); // the menu item, detected
        ink(&mut px, 5, 40, 90, 54); // a normal line, detected
        let menu = DetBox { x0: 96.0, y0: 10.0, x1: 118.0, y1: 28.0, score: 0.9 };
        let line = DetBox { x0: 3.0, y0: 38.0, x1: 92.0, y1: 56.0, score: 0.9 };
        let found = uncovered_ink(&px, W, H, &[menu, line]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].x0 <= 5 && found[0].x1 >= 90 && found[0].y0 <= 10 && found[0].y1 >= 24, "{:?}", found[0]);
        assert!(found[0].x1 < 96, "must not reach into the detected box: {:?}", found[0]);
    }

    #[test]
    fn two_independent_pieces_on_one_row_become_two_regions() {
        let mut px = blank();
        ink(&mut px, 5, 10, 25, 24);
        ink(&mut px, 100, 10, 115, 24); // far to the right of the first
        ink(&mut px, 5, 50, 60, 64); // anchor: a detected line below
        let anchor = DetBox { x0: 3.0, y0: 48.0, x1: 62.0, y1: 66.0, score: 0.9 };
        let found = uncovered_ink(&px, W, H, &[anchor]);
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn a_region_that_encloses_a_detected_box_is_a_duplicate() {
        let b = DetBox { x0: 30.0, y0: 10.0, x1: 80.0, y1: 28.0, score: 0.9 };
        // the pill around a detected text
        assert!(encloses(&Region { x0: 20, y0: 6, x1: 92, y1: 32 }, &b));
        // a neighbouring region that merely touches it
        assert!(!encloses(&Region { x0: 0, y0: 6, x1: 31, y1: 32 }, &b));
        // somewhere else
        assert!(!encloses(&Region { x0: 100, y0: 6, x1: 110, y1: 32 }, &b));
    }

    #[test]
    fn rows_already_covered_by_a_box_are_ignored() {
        let mut px = blank();
        ink(&mut px, 10, 10, 100, 25);
        assert!(uncovered_ink(&px, W, H, &[det(8.0, 27.0)]).is_empty());
    }

    #[test]
    fn specks_and_ink_far_from_the_text_are_ignored() {
        let mut px = blank();
        ink(&mut px, 10, 10, 100, 25);
        ink(&mut px, 50, 32, 52, 34); // 2 rows: a speck
        ink(&mut px, 10, 92, 60, 99); // far below the text block
        assert!(uncovered_ink(&px, W, H, &[det(8.0, 27.0)]).is_empty());
    }

    #[test]
    fn works_on_a_dark_background() {
        let mut px = blank();
        for p in px.chunks_exact_mut(4) {
            p[0] = 30;
            p[1] = 30;
            p[2] = 30;
        }
        for y in 10..25 {
            for x in 10..100 {
                let i = (y * W + x) * 4;
                px[i..i + 3].fill(220);
            }
        }
        for y in 38..52 {
            for x in 10..15 {
                let i = (y * W + x) * 4;
                px[i..i + 3].fill(220);
            }
        }
        assert_eq!(uncovered_ink(&px, W, H, &[det(8.0, 27.0)]).len(), 1);
    }

    #[test]
    fn no_boxes_means_nothing_to_anchor_to() {
        let mut px = blank();
        ink(&mut px, 10, 10, 100, 25);
        assert!(uncovered_ink(&px, W, H, &[]).is_empty());
    }

    // --- extend_over_ink ---------------------------------------------------------------------

    fn text_box(x0: f32, x1: f32) -> DetBox {
        DetBox { x0, y0: 10.0, x1, y1: 30.0, score: 0.9 }
    }

    #[test]
    fn a_box_that_starts_one_pixel_too_far_right_takes_in_the_missing_glyphs() {
        // the `///` case: three slashes at x 10..31, the box starts at 32
        let mut px = blank();
        ink(&mut px, 10, 14, 13, 26);
        ink(&mut px, 18, 14, 21, 26);
        ink(&mut px, 26, 14, 29, 26);
        ink(&mut px, 40, 14, 100, 26); // the rest of the line, inside the box
        let b = text_box(32.0, 102.0);
        let grown = extend_over_ink(&px, W, H, &b, &[], background(&px, W, H));
        assert!(grown.x0 <= 10.0, "{grown:?}");
        assert!(grown.x1 >= 100.0 && grown.y0 == b.y0 && grown.y1 == b.y1, "{grown:?}");
    }

    #[test]
    fn ink_a_label_gap_away_is_not_taken() {
        // a menu icon 12 px left of its label: more than 0.3 text heights, so it stays out
        let mut px = blank();
        ink(&mut px, 10, 12, 28, 28); // icon
        ink(&mut px, 40, 14, 100, 26); // label
        let b = text_box(38.0, 102.0);
        let grown = extend_over_ink(&px, W, H, &b, &[], background(&px, W, H));
        assert!(grown.x0 >= 36.0, "{grown:?}");
    }

    #[test]
    fn growth_stops_at_a_neighbouring_box_on_the_same_row() {
        let mut px = blank();
        ink(&mut px, 4, 14, 24, 26); // belongs to the box on its left
        ink(&mut px, 28, 14, 31, 26); // would be taken by the right box
        ink(&mut px, 40, 14, 100, 26);
        let neighbour = text_box(2.0, 26.0);
        let b = text_box(34.0, 102.0);
        let grown = extend_over_ink(&px, W, H, &b, &[neighbour], background(&px, W, H));
        assert!(grown.x0 >= 26.0 && grown.x0 <= 28.0, "{grown:?}");
    }

    #[test]
    fn overlapping_boxes_do_not_swallow_each_other() {
        // a JSON line: a lone "{" box (x 35..52) and the long box of the text (x 45..)
        let mut px = blank();
        ink(&mut px, 36, 14, 44, 26); // the "{"
        ink(&mut px, 46, 14, 110, 26); // the text
        let brace = text_box(35.0, 52.0);
        let line = text_box(45.0, 112.0);
        let bg = background(&px, W, H);
        let g1 = extend_over_ink(&px, W, H, &brace, &[line], bg);
        let g2 = extend_over_ink(&px, W, H, &line, &[brace], bg);
        assert!(g1.x1 <= 53.0, "the brace box must not run into the text: {g1:?}");
        assert!(g2.x0 >= 44.0, "the text box must not take the brace: {g2:?}");
    }

    #[test]
    fn ink_of_the_lines_above_and_below_does_not_pull_the_box_sideways() {
        let mut px = blank();
        ink(&mut px, 10, 11, 28, 14); // a descender of the line above, outside the middle band
        ink(&mut px, 40, 14, 100, 26);
        let b = text_box(38.0, 102.0);
        assert_eq!(extend_over_ink(&px, W, H, &b, &[], background(&px, W, H)).x0, 37.0);
    }

    #[test]
    fn a_box_that_already_fits_only_gains_the_one_pixel_margin() {
        let mut px = blank();
        ink(&mut px, 40, 14, 100, 26);
        let b = text_box(38.0, 102.0);
        let g = extend_over_ink(&px, W, H, &b, &[], background(&px, W, H));
        assert_eq!((g.x0, g.x1), (37.0, 103.0));
    }

    #[test]
    fn a_box_at_the_image_edge_stays_inside_the_image() {
        let mut px = blank();
        ink(&mut px, 0, 14, 60, 26);
        let g = extend_over_ink(&px, W, H, &text_box(0.0, 62.0), &[], background(&px, W, H));
        assert!(g.x0 >= 0.0 && g.x1 <= W as f32, "{g:?}");
    }
}
