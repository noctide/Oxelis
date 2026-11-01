//! The outlines of the annotation shapes as lists of points, and arrow heads. Pure geometry.

use std::f32::consts::PI;

pub type Pt = (f32, f32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Rect,
    Ellipse,
    Triangle,
    Star,
}

/// The box two corner points span (whichever way they were dragged): (left, top, right, bottom).
pub fn bounds(a: Pt, b: Pt) -> (f32, f32, f32, f32) {
    (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1))
}

/// The closed outline of `kind` inside the box spanned by `a` and `b`.
#[cfg(test)]
pub fn outline(kind: ShapeKind, a: Pt, b: Pt) -> Vec<Pt> {
    outline_with(kind, a, b, 0.0)
}

/// Like `outline`; `corner` (0..1) rounds the corners of a rectangle: 0 square, 1 as round as the
/// shorter side allows. Other shapes ignore it.
pub fn outline_with(kind: ShapeKind, a: Pt, b: Pt, corner: f32) -> Vec<Pt> {
    let (l, t, r, bt) = bounds(a, b);
    let (cx, cy, rx, ry) = ((l + r) / 2.0, (t + bt) / 2.0, (r - l) / 2.0, (bt - t) / 2.0);
    match kind {
        ShapeKind::Rect if corner <= 0.01 => vec![(l, t), (r, t), (r, bt), (l, bt)],
        ShapeKind::Rect => {
            let rad = (rx.min(ry) * corner.clamp(0.0, 1.0)).max(0.0);
            let corners = [(r - rad, t + rad, -PI / 2.0), (r - rad, bt - rad, 0.0), (l + rad, bt - rad, PI / 2.0), (l + rad, t + rad, PI)];
            let steps = ((rad * 0.5) as usize).clamp(4, 24);
            let mut pts = Vec::new();
            for (ccx, ccy, start) in corners {
                for k in 0..=steps {
                    let ang = start + (PI / 2.0) * k as f32 / steps as f32;
                    pts.push((ccx + rad * ang.cos(), ccy + rad * ang.sin()));
                }
            }
            pts
        }
        ShapeKind::Ellipse => {
            let n = ((rx + ry) * 0.9).clamp(24.0, 160.0) as usize;
            (0..n).map(|i| {
                let ang = 2.0 * PI * i as f32 / n as f32;
                (cx + rx * ang.cos(), cy + ry * ang.sin())
            })
            .collect()
        }
        ShapeKind::Triangle => vec![(cx, t), (r, bt), (l, bt)],
        ShapeKind::Star => (0..10)
            .map(|i| {
                let ang = -PI / 2.0 + PI * i as f32 / 5.0;
                let k = if i % 2 == 0 { 1.0 } else { 0.42 };
                (cx + rx * k * ang.cos(), cy + ry * k * ang.sin())
            })
            .collect(),
    }
}

/// The head of an arrow whose tip is at `tip`, coming from `from`: the three corners of the
/// triangle, and the point where the shaft should end so that it does not poke out of the head.
pub fn arrow_head(tip: Pt, from: Pt, width: f32) -> Option<([Pt; 3], Pt)> {
    let (dx, dy) = (tip.0 - from.0, tip.1 - from.1);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1.0 {
        return None;
    }
    let size = (width * 3.5).max(12.0).min(len * 0.6);
    let (ux, uy) = (dx / len, dy / len);
    let base = (tip.0 - ux * size, tip.1 - uy * size);
    let half = size * 0.5;
    let (px, py) = (-uy, ux);
    let shaft_end = (tip.0 - ux * size * 0.8, tip.1 - uy * size * 0.8);
    Some(([tip, (base.0 + px * half, base.1 + py * half), (base.0 - px * half, base.1 - py * half)], shaft_end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn within(pts: &[Pt], l: f32, t: f32, r: f32, b: f32) -> bool {
        pts.iter().all(|p| p.0 >= l - 0.01 && p.0 <= r + 0.01 && p.1 >= t - 0.01 && p.1 <= b + 0.01)
    }

    #[test]
    fn every_outline_stays_in_its_box_whichever_way_it_was_dragged() {
        for kind in [ShapeKind::Rect, ShapeKind::Ellipse, ShapeKind::Triangle, ShapeKind::Star] {
            let one = outline(kind, (10.0, 20.0), (110.0, 80.0));
            let other = outline(kind, (110.0, 80.0), (10.0, 20.0));
            assert_eq!(one, other, "{kind:?}");
            assert!(within(&one, 10.0, 20.0, 110.0, 80.0), "{kind:?}");
            assert!(one.len() >= 3);
        }
    }

    #[test]
    fn a_rounded_rectangle_is_the_same_shape_with_a_corner() {
        let square = outline_with(ShapeKind::Rect, (0.0, 0.0), (100.0, 60.0), 0.0);
        assert_eq!(square.len(), 4);
        let round = outline_with(ShapeKind::Rect, (0.0, 0.0), (100.0, 60.0), 0.5);
        assert!(round.len() > 16);
        assert!(within(&round, 0.0, 0.0, 100.0, 60.0));
        // the corner point itself is cut off
        assert!(!round.iter().any(|p| p.0 < 1.0 && p.1 < 1.0));
        // the full corner makes the short sides round: a stadium
        let pill = outline_with(ShapeKind::Rect, (0.0, 0.0), (100.0, 60.0), 1.0);
        assert!(pill.iter().any(|p| (p.0 - 100.0).abs() < 0.01 && (p.1 - 30.0).abs() < 0.5));
        assert!(within(&pill, 0.0, 0.0, 100.0, 60.0));
        // a degenerate box with a corner does not break
        assert!(outline_with(ShapeKind::Rect, (5.0, 5.0), (5.0, 5.0), 1.0).iter().all(|p| p.0.is_finite() && p.1.is_finite()));
    }

    #[test]
    fn the_shapes_touch_their_box() {
        let e = outline(ShapeKind::Ellipse, (0.0, 0.0), (100.0, 50.0));
        assert!(e.iter().any(|p| (p.0 - 100.0).abs() < 0.01 && (p.1 - 25.0).abs() < 0.01));
        let t = outline(ShapeKind::Triangle, (0.0, 0.0), (100.0, 50.0));
        assert_eq!(t[0], (50.0, 0.0));
        let s = outline(ShapeKind::Star, (0.0, 0.0), (100.0, 100.0));
        assert_eq!(s.len(), 10);
        assert!((s[0].1 - 0.0).abs() < 0.01, "the first point of the star is the top: {:?}", s[0]);
    }

    #[test]
    fn a_degenerate_box_does_not_break_anything() {
        for kind in [ShapeKind::Rect, ShapeKind::Ellipse, ShapeKind::Triangle, ShapeKind::Star] {
            let pts = outline(kind, (5.0, 5.0), (5.0, 5.0));
            assert!(pts.iter().all(|p| p.0.is_finite() && p.1.is_finite()), "{kind:?}");
        }
    }

    #[test]
    fn the_arrow_head_points_along_the_line() {
        let (head, shaft_end) = arrow_head((100.0, 0.0), (0.0, 0.0), 4.0).unwrap();
        assert_eq!(head[0], (100.0, 0.0));
        // the barbs are behind the tip and on both sides
        assert!(head[1].0 < 100.0 && head[2].0 < 100.0);
        assert!(head[1].1 > 0.0 && head[2].1 < 0.0);
        assert!(shaft_end.0 < 100.0 && shaft_end.0 > head[1].0);
        assert_eq!(arrow_head((5.0, 5.0), (5.0, 5.0), 4.0), None);
    }

    #[test]
    fn a_short_arrow_gets_a_small_head() {
        let (head, _) = arrow_head((10.0, 0.0), (0.0, 0.0), 6.0).unwrap();
        assert!(head[1].0 >= 0.0, "the head must not run past the start of a 10 px arrow: {head:?}");
    }
}
