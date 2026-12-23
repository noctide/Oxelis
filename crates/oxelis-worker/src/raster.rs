//! Drawing annotations into a pixel buffer by hand: anti-aliased strokes (with round joins and
//! caps, dashes) and filled polygons. No graphics library: the same code draws on the screen copy of
//! the selection and into the image that is copied or saved, and it is tested on plain arrays.

/// A BGRA buffer, top-down, `w * h * 4` bytes. Alpha is ignored (a screen capture is opaque).
pub struct Surface<'a> {
    pub data: &'a mut [u8],
    pub w: i32,
    pub h: i32,
}

/// A colour as 0x00RRGGBB.
pub type Rgb = u32;

impl Surface<'_> {
    fn blend(&mut self, x: i32, y: i32, color: Rgb, coverage: f32) {
        if coverage <= 0.0 || x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        let i = (y as usize * self.w as usize + x as usize) * 4;
        let (r, g, b) = (((color >> 16) & 0xFF) as f32, ((color >> 8) & 0xFF) as f32, (color & 0xFF) as f32);
        let a = coverage.min(1.0);
        let px = &mut self.data[i..i + 4];
        px[0] = (px[0] as f32 + (b - px[0] as f32) * a).round() as u8;
        px[1] = (px[1] as f32 + (g - px[1] as f32) * a).round() as u8;
        px[2] = (px[2] as f32 + (r - px[2] as f32) * a).round() as u8;
        px[3] = 255;
    }
}

fn dist_to_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 <= f32::EPSILON { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) };
    let (cx, cy) = (a.0 + t * dx, a.1 + t * dy);
    ((p.0 - cx).powi(2) + (p.1 - cy).powi(2)).sqrt()
}

/// Cuts a polyline into the pieces a dashed line is made of: `dash` long, then `gap` empty.
pub fn dashes(points: &[(f32, f32)], closed: bool, dash: f32, gap: f32) -> Vec<Vec<(f32, f32)>> {
    let mut pts: Vec<(f32, f32)> = points.to_vec();
    if closed && pts.len() > 2 {
        pts.push(pts[0]);
    }
    let mut out: Vec<Vec<(f32, f32)>> = Vec::new();
    let (mut drawing, mut left) = (true, dash.max(0.5));
    let mut cur: Vec<(f32, f32)> = Vec::new();
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let seg = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        if seg <= f32::EPSILON {
            continue;
        }
        let mut at = 0.0;
        if drawing && cur.is_empty() {
            cur.push(a);
        }
        while seg - at > left {
            at += left;
            let p = (a.0 + (b.0 - a.0) * at / seg, a.1 + (b.1 - a.1) * at / seg);
            if drawing {
                cur.push(p);
                out.push(std::mem::take(&mut cur));
            } else {
                cur.push(p);
            }
            drawing = !drawing;
            left = if drawing { dash.max(0.5) } else { gap.max(0.5) };
        }
        left -= seg - at;
        if drawing {
            cur.push(b);
        }
    }
    if drawing && cur.len() > 1 {
        out.push(cur);
    }
    out
}

/// Draws a line through `points` (closed: back to the first point), `width` pixels wide, round at
/// the corners and ends, anti-aliased. Overlapping pieces do not darken each other.
pub fn stroke(s: &mut Surface, points: &[(f32, f32)], closed: bool, width: f32, color: Rgb, dash: Option<(f32, f32)>) {
    stroke_alpha(s, points, closed, width, color, dash, 1.0);
}

/// Like `stroke`, with the whole line at `alpha` (0..1) opacity: a marker pen.
pub fn stroke_alpha(s: &mut Surface, points: &[(f32, f32)], closed: bool, width: f32, color: Rgb, dash: Option<(f32, f32)>, alpha: f32) {
    if points.is_empty() {
        return;
    }
    let pieces: Vec<Vec<(f32, f32)>> = match dash {
        Some((d, g)) => dashes(points, closed, d, g),
        None => {
            let mut p = points.to_vec();
            if closed && p.len() > 2 {
                p.push(p[0]);
            }
            vec![p]
        }
    };
    let half = (width / 2.0).max(0.5);
    // one coverage mask for the whole stroke, so that crossings and joins are not drawn twice
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in pieces.iter().flatten() {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    if x0 > x1 {
        return;
    }
    let pad = half + 1.5;
    let (bx0, by0) = (((x0 - pad).floor() as i32).max(0), ((y0 - pad).floor() as i32).max(0));
    let (bx1, by1) = (((x1 + pad).ceil() as i32).min(s.w), ((y1 + pad).ceil() as i32).min(s.h));
    if bx1 <= bx0 || by1 <= by0 {
        return;
    }
    let mw = (bx1 - bx0) as usize;
    let mut mask = vec![0f32; mw * (by1 - by0) as usize];
    for piece in &pieces {
        let segs: Vec<((f32, f32), (f32, f32))> = if piece.len() == 1 { vec![(piece[0], piece[0])] } else { piece.windows(2).map(|w| (w[0], w[1])).collect() };
        for (a, b) in segs {
            let (sx0, sy0) = (((a.0.min(b.0) - pad).floor() as i32).max(bx0), ((a.1.min(b.1) - pad).floor() as i32).max(by0));
            let (sx1, sy1) = (((a.0.max(b.0) + pad).ceil() as i32).min(bx1), ((a.1.max(b.1) + pad).ceil() as i32).min(by1));
            for y in sy0..sy1 {
                for x in sx0..sx1 {
                    let d = dist_to_segment((x as f32 + 0.5, y as f32 + 0.5), a, b);
                    let cov = (half + 0.5 - d).clamp(0.0, 1.0);
                    let m = &mut mask[(y - by0) as usize * mw + (x - bx0) as usize];
                    if cov > *m {
                        *m = cov;
                    }
                }
            }
        }
    }
    for y in by0..by1 {
        for x in bx0..bx1 {
            s.blend(x, y, color, mask[(y - by0) as usize * mw + (x - bx0) as usize] * alpha);
        }
    }
}

/// The same half-open edges decide both pixel coverage and hits inside a filled shape.
fn crossings(poly: &[(f32, f32)], y: f32) -> impl Iterator<Item = f32> + '_ {
    poly.iter().zip(poly.iter().cycle().skip(1)).filter_map(move |(b, a)| {
        ((a.1 > y) != (b.1 > y)).then(|| (b.0 - a.0) * (y - a.1) / (b.1 - a.1) + a.0)
    })
}

pub(crate) fn inside(poly: &[(f32, f32)], p: (f32, f32)) -> bool {
    crossings(poly, p.1).filter(|&x| p.0 < x).count() % 2 != 0
}

/// Fills a polygon (even-odd), anti-aliased by 4x4 sampling per pixel.
pub fn fill(s: &mut Surface, poly: &[(f32, f32)], color: Rgb) {
    if poly.len() < 3 {
        return;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in poly {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    let (left, right) = ((x0.floor() as i32).max(0), (x1.ceil() as i32).min(s.w));
    if left >= right {
        return;
    }
    let mut coverage = vec![0u8; (right - left) as usize];
    let mut cuts = Vec::new();
    for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(s.h) {
        coverage.fill(0);
        for sy in 0..4 {
            // Each pair of crossings covers a run of samples. The first sample at or to the
            // right of a crossing x has index ceil(4x - 0.5), relative to the clipped row.
            cuts.clear();
            cuts.extend(crossings(poly, y as f32 + (sy as f32 + 0.5) / 4.0).map(|x| {
                ((x * 4.0 - 0.5).ceil() as i32).clamp(4 * left, 4 * right) - 4 * left
            }));
            cuts.sort_unstable();
            for pair in cuts.chunks_exact(2) {
                let (start, end) = (pair[0], pair[1]);
                for x in start / 4..(end + 3) / 4 {
                    coverage[x as usize] += (end.min(4 * x + 4) - start.max(4 * x)) as u8;
                }
            }
        }
        for (x, &n) in coverage.iter().enumerate() {
            s.blend(left + x as i32, y, color, n as f32 / 16.0);
        }
    }
}

/// Coverage of a glyph image: 0 = nothing, 255 = full.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mask {
    pub w: i32,
    pub h: i32,
    pub cov: Vec<u8>,
}

/// Blends `color` through `mask` with its top-left corner at (x, y).
pub fn blend_mask(s: &mut Surface, x: i32, y: i32, mask: &Mask, color: Rgb) {
    for my in 0..mask.h {
        for mx in 0..mask.w {
            let c = mask.cov[(my * mask.w + mx) as usize];
            if c > 0 {
                s.blend(x + mx, y + my, color, c as f32 / 255.0);
            }
        }
    }
}

fn clip(s: &Surface, r: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let (x0, y0, x1, y1) = (r.0.max(0), r.1.max(0), r.2.min(s.w), r.3.min(s.h));
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

/// Replaces every `block x block` square of the rectangle `(x0, y0, x1, y1)` by its average colour.
pub fn pixelate(s: &mut Surface, r: (i32, i32, i32, i32), block: i32) {
    let Some((x0, y0, x1, y1)) = clip(s, r) else { return };
    let block = block.max(2);
    // the squares are aligned to the rectangle, not to the picture: dragging it does not shimmer
    let (mut by, w) = (r.1, s.w as usize);
    while by < y1 {
        let mut bx = r.0;
        while bx < x1 {
            let (cx0, cy0, cx1, cy1) = (bx.max(x0), by.max(y0), (bx + block).min(x1), (by + block).min(y1));
            if cx1 > cx0 && cy1 > cy0 {
                let (mut sum, n) = ([0u32; 3], ((cx1 - cx0) * (cy1 - cy0)) as u32);
                for y in cy0..cy1 {
                    for x in cx0..cx1 {
                        let i = (y as usize * w + x as usize) * 4;
                        sum[0] += s.data[i] as u32;
                        sum[1] += s.data[i + 1] as u32;
                        sum[2] += s.data[i + 2] as u32;
                    }
                }
                let avg = [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8];
                for y in cy0..cy1 {
                    for x in cx0..cx1 {
                        let i = (y as usize * w + x as usize) * 4;
                        s.data[i..i + 3].copy_from_slice(&avg);
                    }
                }
            }
            bx += block;
        }
        by += block;
    }
}

/// Darkens everything outside the rectangle to `keep` (0..1) of its brightness: a spotlight.
pub fn dim_outside(s: &mut Surface, r: (i32, i32, i32, i32), keep: f32) {
    let k = (keep.clamp(0.0, 1.0) * 256.0) as u32;
    for y in 0..s.h {
        for x in 0..s.w {
            if x >= r.0 && x < r.2 && y >= r.1 && y < r.3 {
                continue;
            }
            let i = (y as usize * s.w as usize + x as usize) * 4;
            for c in 0..3 {
                s.data[i + c] = ((s.data[i + c] as u32 * k) >> 8) as u8;
            }
        }
    }
}

/// A round lens at `center` with `radius`, showing the picture below it `zoom` times larger, with a ring.
pub fn magnify(s: &mut Surface, center: (f32, f32), radius: f32, zoom: f32) {
    let source = s.data.to_vec();
    let (w, h) = (s.w, s.h);
    let (x0, y0, x1, y1) = ((center.0 - radius - 2.0).floor() as i32, (center.1 - radius - 2.0).floor() as i32, (center.0 + radius + 2.0).ceil() as i32, (center.1 + radius + 2.0).ceil() as i32);
    for y in y0.max(0)..y1.min(h) {
        for x in x0.max(0)..x1.min(w) {
            let (dx, dy) = (x as f32 + 0.5 - center.0, y as f32 + 0.5 - center.1);
            let d = (dx * dx + dy * dy).sqrt();
            if d <= radius - 1.0 {
                let (sx, sy) = (((center.0 + dx / zoom) as i32).clamp(0, w - 1), ((center.1 + dy / zoom) as i32).clamp(0, h - 1));
                let (i, j) = ((y as usize * w as usize + x as usize) * 4, (sy as usize * w as usize + sx as usize) * 4);
                s.data[i..i + 3].copy_from_slice(&source[j..j + 3]);
            }
        }
    }
    // a white ring with a dark edge, so the lens shows on any picture
    let ring = |s: &mut Surface, r: f32, width: f32, color: Rgb| {
        let n = (r * 6.0).clamp(48.0, 400.0) as usize;
        let pts: Vec<(f32, f32)> = (0..n).map(|i| (center.0 + r * (std::f32::consts::TAU * i as f32 / n as f32).cos(), center.1 + r * (std::f32::consts::TAU * i as f32 / n as f32).sin())).collect();
        stroke(s, &pts, true, width, color, None);
    };
    ring(s, radius + 1.0, 4.0, 0x202020);
    ring(s, radius, 2.5, 0xFFFFFF);
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = 0xFF0000;

    fn white(w: i32, h: i32) -> Vec<u8> {
        vec![255; (w * h * 4) as usize]
    }

    fn px(buf: &[u8], w: i32, x: i32, y: i32) -> (u8, u8, u8) {
        let i = ((y * w + x) * 4) as usize;
        (buf[i + 2], buf[i + 1], buf[i]) // r, g, b
    }

    #[test]
    fn a_horizontal_line_covers_its_width_and_fades_at_the_edge() {
        let mut buf = white(40, 20);
        stroke(&mut Surface { data: &mut buf, w: 40, h: 20 }, &[(5.0, 10.0), (35.0, 10.0)], false, 4.0, RED, None);
        // the middle of the line is solid red on rows 8 and 9 and 10 and 11 (y = 10 is its centre line)
        assert_eq!(px(&buf, 40, 20, 9), (255, 0, 0));
        assert_eq!(px(&buf, 40, 20, 10), (255, 0, 0));
        // two pixels away: untouched
        assert_eq!(px(&buf, 40, 20, 13), (255, 255, 255));
        assert_eq!(px(&buf, 40, 20, 6), (255, 255, 255));
        // an odd width puts half-covered pixels at the edge
        let mut b2 = white(40, 20);
        stroke(&mut Surface { data: &mut b2, w: 40, h: 20 }, &[(5.0, 10.0), (35.0, 10.0)], false, 3.0, RED, None);
        let edge = px(&b2, 40, 20, 11);
        assert!(edge.1 > 0 && edge.1 < 255, "{edge:?}");
    }

    #[test]
    fn line_ends_are_round_and_extend_by_half_the_width() {
        let mut buf = white(40, 20);
        stroke(&mut Surface { data: &mut buf, w: 40, h: 20 }, &[(10.0, 10.0), (30.0, 10.0)], false, 6.0, RED, None);
        assert_eq!(px(&buf, 40, 8, 10), (255, 0, 0)); // 2 px before the start point, inside the cap
        assert_eq!(px(&buf, 40, 5, 10), (255, 255, 255));
    }

    #[test]
    fn a_corner_is_not_drawn_twice() {
        // two segments meeting at an angle: the pixel at the corner has the colour of one layer
        let mut buf = white(30, 30);
        stroke(&mut Surface { data: &mut buf, w: 30, h: 30 }, &[(5.0, 5.0), (15.0, 15.0), (25.0, 5.0)], false, 8.0, 0x808080, None);
        assert_eq!(px(&buf, 30, 15, 15), (128, 128, 128));
    }

    #[test]
    fn dashes_leave_gaps() {
        let mut buf = white(100, 10);
        stroke(&mut Surface { data: &mut buf, w: 100, h: 10 }, &[(0.0, 5.0), (100.0, 5.0)], false, 2.0, RED, Some((10.0, 10.0)));
        let on: Vec<bool> = (0..100).map(|x| px(&buf, 100, x, 5) != (255, 255, 255)).collect();
        assert!(on[5] && !on[15] && on[25] && !on[35], "{on:?}");
        let painted = on.iter().filter(|&&b| b).count();
        assert!((40..70).contains(&painted), "{painted}");
    }

    #[test]
    fn a_closed_stroke_draws_the_last_side() {
        let mut buf = white(30, 30);
        stroke(&mut Surface { data: &mut buf, w: 30, h: 30 }, &[(5.0, 5.0), (25.0, 5.0), (25.0, 25.0), (5.0, 25.0)], true, 2.0, RED, None);
        assert_eq!(px(&buf, 30, 5, 15), (255, 0, 0)); // the left side
        assert_eq!(px(&buf, 30, 15, 15), (255, 255, 255)); // the inside stays empty
    }

    #[test]
    fn drawing_outside_the_surface_is_clipped_not_a_crash() {
        let mut buf = white(10, 10);
        stroke(&mut Surface { data: &mut buf, w: 10, h: 10 }, &[(-50.0, -50.0), (60.0, 60.0)], false, 3.0, RED, None);
        stroke(&mut Surface { data: &mut buf, w: 10, h: 10 }, &[(500.0, 500.0), (600.0, 600.0)], false, 3.0, RED, None);
        fill(&mut Surface { data: &mut buf, w: 10, h: 10 }, &[(-10.0, -10.0), (30.0, -10.0), (30.0, 30.0)], RED);
        assert_eq!(buf.len(), 400);
    }

    #[test]
    fn a_translucent_stroke_lets_the_picture_through() {
        let mut buf = white(30, 10);
        stroke_alpha(&mut Surface { data: &mut buf, w: 30, h: 10 }, &[(2.0, 5.0), (28.0, 5.0)], false, 6.0, 0x000000, None, 0.4);
        let p = px(&buf, 30, 15, 5);
        assert!((p.0 as i32 - 153).abs() <= 2, "{p:?}"); // 255 * (1 - 0.4)
    }

    #[test]
    fn a_mask_is_blended_by_its_coverage() {
        let mut buf = white(6, 6);
        let mask = Mask { w: 2, h: 2, cov: vec![255, 128, 0, 255] };
        blend_mask(&mut Surface { data: &mut buf, w: 6, h: 6 }, 1, 1, &mask, 0xFF0000);
        assert_eq!(px(&buf, 6, 1, 1), (255, 0, 0));
        let half = px(&buf, 6, 2, 1);
        assert!(half.1 > 100 && half.1 < 155, "{half:?}");
        assert_eq!(px(&buf, 6, 1, 2), (255, 255, 255));
        // a mask partly outside the surface is clipped
        blend_mask(&mut Surface { data: &mut buf, w: 6, h: 6 }, 5, 5, &mask, 0xFF0000);
        blend_mask(&mut Surface { data: &mut buf, w: 6, h: 6 }, -1, -1, &mask, 0xFF0000);
    }

    fn gradient(w: i32, h: i32) -> Vec<u8> {
        let mut b = Vec::new();
        for y in 0..h {
            for x in 0..w {
                b.extend_from_slice(&[(x * 255 / (w - 1)) as u8, (y * 255 / (h - 1)) as u8, 0, 255]);
            }
        }
        b
    }

    #[test]
    fn pixelate_makes_flat_blocks_of_the_average() {
        let mut buf = gradient(20, 20);
        pixelate(&mut Surface { data: &mut buf, w: 20, h: 20 }, (0, 0, 20, 20), 10);
        // inside one block all pixels are equal
        assert_eq!(px(&buf, 20, 1, 1), px(&buf, 20, 8, 8));
        assert_ne!(px(&buf, 20, 1, 1), px(&buf, 20, 15, 15));
        // outside the rectangle: untouched
        let mut b2 = gradient(20, 20);
        let before = b2.clone();
        pixelate(&mut Surface { data: &mut b2, w: 20, h: 20 }, (5, 5, 10, 10), 5);
        assert_eq!(&b2[..20 * 4], &before[..20 * 4]);
        // a rectangle outside the picture: nothing happens, no crash
        pixelate(&mut Surface { data: &mut b2, w: 20, h: 20 }, (100, 100, 200, 200), 5);
    }

    #[test]
    fn the_spotlight_darkens_only_the_outside() {
        let mut buf = white(20, 20);
        dim_outside(&mut Surface { data: &mut buf, w: 20, h: 20 }, (5, 5, 15, 15), 0.5);
        assert_eq!(px(&buf, 20, 10, 10), (255, 255, 255));
        let out = px(&buf, 20, 1, 1);
        assert!((out.0 as i32 - 127).abs() <= 2, "{out:?}");
    }

    #[test]
    fn the_lens_shows_the_middle_larger_and_leaves_the_outside_alone() {
        // left half black, right half white; the lens sits on the border
        let mut buf = white(60, 60);
        for y in 0..60 {
            for x in 0..30 {
                let i = (y * 60 + x) * 4;
                buf[i..i + 3].fill(0);
            }
        }
        let before = buf.clone();
        magnify(&mut Surface { data: &mut buf, w: 60, h: 60 }, (30.0, 30.0), 20.0, 2.0);
        // the border is still in the middle, but 10 px left of the centre is now what was 5 px away: black
        assert_eq!(px(&buf, 60, 25, 30), (0, 0, 0));
        assert_eq!(px(&buf, 60, 35, 30), (255, 255, 255));
        // far away: unchanged
        assert_eq!(&buf[..10 * 4], &before[..10 * 4]);
    }

    #[test]
    fn scanline_fill_matches_sixteen_point_samples_per_pixel() {
        // Clipped edges, a concave path, a self-intersection and vertices on sample centres.
        let cases: &[&[(f32, f32)]] = &[
            &[(-4.0, -2.0), (21.2, 11.3), (4.7, 18.1)],
            &[(2.0, 1.0), (14.0, 2.0), (8.0, 5.0), (12.0, 13.0), (7.0, 8.0), (3.0, 12.0)],
            &[(1.125, 1.875), (13.625, 14.375), (2.375, 13.625), (12.875, 1.125)],
            &[(4.125, 3.375), (9.625, 3.375), (9.625, 8.125), (4.125, 8.125), (4.125, 3.375)],
        ];
        for &poly in cases {
            let mut buf = white(16, 16);
            fill(&mut Surface { data: &mut buf, w: 16, h: 16 }, poly, RED);
            for y in 0..16 {
                for x in 0..16 {
                    let mut n = 0;
                    for sy in 0..4 {
                        for sx in 0..4 {
                            let p = (x as f32 + (sx as f32 + 0.5) / 4.0, y as f32 + (sy as f32 + 0.5) / 4.0);
                            n += inside(poly, p) as u8;
                        }
                    }
                    let expected = (255.0 * (1.0 - n as f32 / 16.0)).round() as u8;
                    assert_eq!(px(&buf, 16, x, y), (255, expected, expected), "{poly:?} at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn a_filled_triangle_has_its_area() {
        let mut buf = white(40, 40);
        fill(&mut Surface { data: &mut buf, w: 40, h: 40 }, &[(5.0, 5.0), (35.0, 5.0), (5.0, 35.0)], 0x000000);
        let dark: f32 = (0..40 * 40).map(|i| 1.0 - buf[i * 4] as f32 / 255.0).sum();
        assert!((dark - 450.0).abs() < 12.0, "{dark}"); // 30 * 30 / 2
        assert_eq!(px(&buf, 40, 10, 10), (0, 0, 0));
        assert_eq!(px(&buf, 40, 30, 30), (255, 255, 255));
    }
}
