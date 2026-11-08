//! Text detection (DBNet) pre- and post-processing.
//!
//! Screen text is horizontal, so each connected region of the probability map is turned into an
//! axis-aligned box instead of a rotated rectangle. The rest follows the DB post-processing of
//! PaddleOCR (Apache-2.0), itself based on Liao et al., "Real-time Scene Text Detection with
//! Differentiable Binarization" (AAAI 2020): threshold, 2x2 dilation, score filter, unclip. This is
//! an independent implementation; no PaddleOCR or OpenCV code is included.

#[derive(Clone, Debug)]
pub struct DetParams {
    /// Longest side the detector sees; larger images are shrunk, smaller ones are NOT enlarged
    /// (enlarging was measured to be slower and less accurate on screen text).
    pub limit_side: usize,
    pub thresh: f32,
    pub box_thresh: f32,
    pub unclip_ratio: f32,
    pub dilate: bool,
    pub max_candidates: usize,
    pub min_size: f32,
}

impl Default for DetParams {
    fn default() -> Self {
        Self { limit_side: 960, thresh: 0.3, box_thresh: 0.5, unclip_ratio: 1.6, dilate: true, max_candidates: 1000, min_size: 3.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DetBox {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub score: f32,
}

/// Network input size: shrink to `limit_side` if needed, then round each side to a multiple of 32
/// (at least 32), as the network requires.
pub fn target_size(w: usize, h: usize, limit_side: usize) -> (usize, usize) {
    let longest = w.max(h);
    let ratio = if longest > limit_side { limit_side as f32 / longest as f32 } else { 1.0 };
    let round32 = |v: usize| (((v as f32 / 32.0).round() as usize) * 32).max(32);
    (round32((w as f32 * ratio).floor() as usize), round32((h as f32 * ratio).floor() as usize))
}

/// 2x2 dilation as OpenCV does it with a 2x2 kernel: each pixel also takes the value of its
/// upper, left and upper-left neighbours.
fn dilate2(bitmap: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut out = bitmap.to_vec();
    for y in 0..h {
        for x in 0..w {
            if bitmap[y * w + x] {
                continue;
            }
            let up = y > 0 && bitmap[(y - 1) * w + x];
            let left = x > 0 && bitmap[y * w + x - 1];
            let diag = y > 0 && x > 0 && bitmap[(y - 1) * w + x - 1];
            out[y * w + x] = up || left || diag;
        }
    }
    out
}

struct Component {
    min_x: usize,
    max_x: usize,
    min_y: usize,
    max_y: usize,
}

/// 8-connected components of the foreground, in scan order.
fn components(bitmap: &[bool], w: usize, h: usize, limit: usize) -> Vec<Component> {
    let mut seen = vec![false; w * h];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        if !bitmap[start] || seen[start] {
            continue;
        }
        if out.len() >= limit {
            break;
        }
        let mut c = Component { min_x: usize::MAX, max_x: 0, min_y: usize::MAX, max_y: 0 };
        seen[start] = true;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            c.min_x = c.min_x.min(x);
            c.max_x = c.max_x.max(x);
            c.min_y = c.min_y.min(y);
            c.max_y = c.max_y.max(y);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = ny * w + nx;
                    if bitmap[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        out.push(c);
    }
    out
}

/// Boxes found in a probability map of `mw x mh`, scaled to an image of `dest_w x dest_h`.
pub fn boxes_from_prob(prob: &[f32], mw: usize, mh: usize, dest_w: usize, dest_h: usize, p: &DetParams) -> Vec<DetBox> {
    if mw == 0 || mh == 0 || prob.len() < mw * mh {
        return Vec::new();
    }
    let mut bitmap: Vec<bool> = prob[..mw * mh].iter().map(|v| *v > p.thresh).collect();
    if p.dilate {
        bitmap = dilate2(&bitmap, mw, mh);
    }
    let mut out = Vec::new();
    for c in components(&bitmap, mw, mh, p.max_candidates) {
        // contour points are pixel centers, so a region spanning pixels a..=b is (b - a) wide
        let (w, h) = ((c.max_x - c.min_x) as f32, (c.max_y - c.min_y) as f32);
        if w.min(h) < p.min_size {
            continue;
        }
        // "fast" score: mean probability over the box
        let mut sum = 0.0f32;
        let mut n = 0u32;
        for y in c.min_y..=c.max_y {
            for x in c.min_x..=c.max_x {
                sum += prob[y * mw + x];
                n += 1;
            }
        }
        let score = sum / n as f32;
        if score < p.box_thresh {
            continue;
        }
        // unclip: grow the box by area * ratio / perimeter on every side
        let d = (w * h) * p.unclip_ratio / (2.0 * (w + h));
        let (x0, y0) = (c.min_x as f32 - d, c.min_y as f32 - d);
        let (x1, y1) = (c.max_x as f32 + d, c.max_y as f32 + d);
        if (x1 - x0).min(y1 - y0) < p.min_size + 2.0 {
            continue;
        }
        let sx = dest_w as f32 / mw as f32;
        let sy = dest_h as f32 / mh as f32;
        let clampx = |v: f32| (v * sx).round().clamp(0.0, dest_w as f32);
        let clampy = |v: f32| (v * sy).round().clamp(0.0, dest_h as f32);
        let b = DetBox { x0: clampx(x0), y0: clampy(y0), x1: clampx(x1), y1: clampy(y1), score };
        if b.x1 - b.x0 <= 3.0 || b.y1 - b.y0 <= 3.0 {
            continue;
        }
        out.push(b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map_with(w: usize, h: usize, blocks: &[(usize, usize, usize, usize, f32)]) -> Vec<f32> {
        let mut m = vec![0.0f32; w * h];
        for &(x0, y0, x1, y1, v) in blocks {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    m[y * w + x] = v;
                }
            }
        }
        m
    }

    #[test]
    fn target_size_rounds_to_32_and_never_enlarges() {
        assert_eq!(target_size(820, 148, 960), (832, 160)); // 25.6 -> 26, 4.6 -> 5
        assert_eq!(target_size(3000, 1000, 960), (960, 320)); // shrunk to the limit
        assert_eq!(target_size(10, 10, 960), (32, 32)); // never below 32
        assert_eq!(target_size(960, 100, 960), (960, 96));
    }

    #[test]
    fn finds_separate_text_regions_and_grows_them() {
        let m = map_with(100, 40, &[(10, 10, 40, 20, 0.9), (60, 12, 90, 22, 0.8)]);
        let boxes = boxes_from_prob(&m, 100, 40, 100, 40, &DetParams::default());
        assert_eq!(boxes.len(), 2, "{boxes:?}");
        let a = boxes[0];
        assert!(a.x0 < 10.0 && a.y0 < 10.0 && a.x1 > 41.0 && a.y1 > 21.0, "unclip must grow the box: {a:?}");
        // 2x2 dilation adds a one-pixel rim of probability 0 to the box, as in the reference
        // implementation, so the mean is a little under the 0.9 of the block itself
        assert!(a.score > 0.75 && a.score < 0.9, "{}", a.score);
    }

    #[test]
    fn low_confidence_regions_are_dropped_even_when_above_the_binarization_threshold() {
        // 0.4 > thresh (0.3) so it forms a region, but its mean score is below box_thresh (0.5)
        let m = map_with(100, 40, &[(10, 10, 40, 20, 0.4)]);
        assert!(boxes_from_prob(&m, 100, 40, 100, 40, &DetParams::default()).is_empty());
    }

    #[test]
    fn tiny_specks_are_dropped() {
        let m = map_with(100, 40, &[(10, 10, 11, 11, 0.95)]);
        assert!(boxes_from_prob(&m, 100, 40, 100, 40, &DetParams::default()).is_empty());
    }

    #[test]
    fn dilation_bridges_a_one_pixel_gap() {
        // two blocks with a single empty column between them
        let m = map_with(60, 30, &[(5, 8, 19, 18, 0.9), (21, 8, 35, 18, 0.9)]);
        let joined = boxes_from_prob(&m, 60, 30, 60, 30, &DetParams::default());
        assert_eq!(joined.len(), 1, "{joined:?}");
        let apart = boxes_from_prob(&m, 60, 30, 60, 30, &DetParams { dilate: false, ..DetParams::default() });
        assert_eq!(apart.len(), 2, "{apart:?}");
    }

    #[test]
    fn boxes_are_scaled_to_the_destination_image() {
        let m = map_with(50, 20, &[(10, 5, 30, 12, 0.9)]);
        let a = boxes_from_prob(&m, 50, 20, 50, 20, &DetParams::default())[0];
        let b = boxes_from_prob(&m, 50, 20, 100, 40, &DetParams::default())[0];
        assert!((b.x0 - 2.0 * a.x0).abs() <= 1.0 && (b.y1 - 2.0 * a.y1).abs() <= 1.0, "{a:?} {b:?}");
    }

    #[test]
    fn boxes_never_leave_the_image() {
        let m = map_with(40, 20, &[(0, 0, 39, 19, 0.9)]);
        let b = boxes_from_prob(&m, 40, 20, 40, 20, &DetParams::default())[0];
        assert!(b.x0 >= 0.0 && b.y0 >= 0.0 && b.x1 <= 40.0 && b.y1 <= 20.0, "{b:?}");
    }

    #[test]
    fn an_empty_map_gives_no_boxes() {
        assert!(boxes_from_prob(&[], 0, 0, 10, 10, &DetParams::default()).is_empty());
        assert!(boxes_from_prob(&vec![0.0; 100], 10, 10, 10, 10, &DetParams::default()).is_empty());
    }
}
