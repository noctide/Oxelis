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
fn background(bgra: &[u8], w: usize, h: usize) -> [u8; 3] {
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

fn is_ink(bgra: &[u8], i: usize, bg: [u8; 3]) -> bool {
    (0..3).any(|c| (bgra[i * 4 + c] as i32 - bg[c] as i32).abs() > INK_THRESHOLD)
}

/// Regions with ink that no detected box covers vertically, near the detected text.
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

    let mut covered = vec![false; h];
    for b in boxes {
        for c in covered.iter_mut().take((b.y1.ceil() as usize + 1).min(h)).skip(b.y0.floor().max(0.0) as usize) {
            *c = true;
        }
    }
    let bg = background(bgra, w, h);
    let row_has_ink = |y: usize| (0..w).any(|x| is_ink(bgra, y * w + x, bg));

    let mut groups: Vec<(usize, usize)> = Vec::new();
    for (y, &is_covered) in covered.iter().enumerate().take(bottom).skip(top) {
        if is_covered || !row_has_ink(y) {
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
        let cols: Vec<usize> = (0..w).filter(|&x| (y0..=y1).any(|y| is_ink(bgra, y * w + x, bg))).collect();
        let (Some(&xa), Some(&xb)) = (cols.first(), cols.last()) else { continue };
        if xb - xa < 2 {
            continue;
        }
        out.push(Region {
            x0: xa.saturating_sub(MARGIN),
            y0: y0.saturating_sub(MARGIN / 2),
            x1: (xb + 1 + MARGIN).min(w),
            y1: (y1 + 1 + MARGIN / 2).min(h),
        });
    }
    out
}

#[cfg(test)]
mod tests {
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
}
