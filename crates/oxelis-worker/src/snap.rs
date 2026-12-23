//! Guides (docs/design.md 31.4): while a shape is dragged, its corner is pulled onto the edges and
//! middles of the selection and of the other annotations when it comes close, and a guide line is
//! shown. There is no button for it. Pure geometry.

use crate::select::Rect;
use crate::shapes::Pt;

/// Keep the anchor fixed and shorten both axes together at a selection edge.
pub fn square(a: Pt, p: Pt, rect: Rect) -> Pt {
    let (dx, dy) = (p.0 - a.0, p.1 - a.1);
    let x_room = if dx < 0.0 { a.0 - rect.x as f32 } else { rect.right() as f32 - a.0 };
    let y_room = if dy < 0.0 { a.1 - rect.y as f32 } else { rect.bottom() as f32 - a.1 };
    let side = dx.abs().max(dy.abs()).min(x_room).min(y_room).max(0.0);
    (a.0 + side.copysign(dx), a.1 + side.copysign(dy))
}

/// The closest horizontal, vertical or 45-degree direction. The diagonal is
/// projected onto the chosen ray, then limited to the selection.
pub fn line(a: Pt, p: Pt, rect: Rect) -> Pt {
    let (dx, dy) = (p.0 - a.0, p.1 - a.1);
    const TAN_22_5: f32 = std::f32::consts::SQRT_2 - 1.0;
    if dy.abs() <= dx.abs() * TAN_22_5 {
        (p.0, a.1)
    } else if dx.abs() <= dy.abs() * TAN_22_5 {
        (a.0, p.1)
    } else {
        let side = (dx.abs() + dy.abs()) / 2.0;
        square(a, (a.0 + side.copysign(dx), a.1 + side.copysign(dy)), rect)
    }
}

/// A guide line: a vertical one at `x`, or a horizontal one at `y`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Guide {
    V(f32),
    H(f32),
}

/// The x and y positions worth snapping to: the edges and the middle of each box
/// (left, top, right, bottom).
pub fn targets(boxes: &[(f32, f32, f32, f32)]) -> (Vec<f32>, Vec<f32>) {
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    for &(l, t, r, b) in boxes {
        xs.extend([l, (l + r) / 2.0, r]);
        ys.extend([t, (t + b) / 2.0, b]);
    }
    (xs, ys)
}

fn nearest(v: f32, candidates: &[f32], threshold: f32) -> Option<f32> {
    candidates.iter().copied().filter(|c| (c - v).abs() <= threshold).min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs()))
}

/// `p` pulled onto the nearest target on each axis within `threshold`, and the guides to draw.
pub fn snap(p: Pt, xs: &[f32], ys: &[f32], threshold: f32) -> (Pt, Vec<Guide>) {
    let mut out = p;
    let mut guides = Vec::new();
    if let Some(x) = nearest(p.0, xs, threshold) {
        out.0 = x;
        guides.push(Guide::V(x));
    }
    if let Some(y) = nearest(p.1, ys, threshold) {
        out.1 = y;
        guides.push(Guide::H(y));
    }
    (out, guides)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_keeps_equal_sides_in_all_quadrants_and_at_the_edges() {
        let r = Rect { x: 10, y: 20, w: 110, h: 100 };
        for sx in [-1.0, 1.0] {
            for sy in [-1.0, 1.0] {
                let end = square((60.0, 70.0), (60.0 + 20.0 * sx, 70.0 + 35.0 * sy), r);
                assert_eq!(end, (60.0 + 35.0 * sx, 70.0 + 35.0 * sy));
            }
        }
        assert_eq!(square((15.0, 50.0), (13.0, 98.0), r), (10.0, 55.0));
        assert_eq!(square((75.0, 110.0), (117.0, 118.0), r), (85.0, 120.0));
    }

    #[test]
    fn shift_locks_line_direction_without_moving_its_start() {
        let r = Rect { x: 0, y: 0, w: 100, h: 100 };
        let a = (50.0, 50.0);
        assert_eq!(line(a, (90.0, 65.0), r), (90.0, 50.0));
        assert_eq!(line(a, (61.0, 12.0), r), (50.0, 12.0));
        assert_eq!(line(a, (10.0, 70.0), r), (20.0, 80.0));
        assert_eq!(line((85.0, 20.0), (99.0, 51.0), r), (100.0, 35.0));
        assert_eq!(line(a, a, r), a);
    }

    #[test]
    fn targets_are_the_edges_and_the_middle_of_every_box() {
        let (xs, ys) = targets(&[(0.0, 0.0, 100.0, 50.0), (200.0, 10.0, 300.0, 30.0)]);
        assert_eq!(xs, vec![0.0, 50.0, 100.0, 200.0, 250.0, 300.0]);
        assert_eq!(ys, vec![0.0, 25.0, 50.0, 10.0, 20.0, 30.0]);
    }

    #[test]
    fn a_point_near_a_target_jumps_onto_it_and_shows_a_guide() {
        let (xs, ys) = targets(&[(0.0, 0.0, 100.0, 50.0)]);
        let (p, g) = snap((97.0, 26.0), &xs, &ys, 5.0);
        assert_eq!(p, (100.0, 25.0));
        assert_eq!(g, vec![Guide::V(100.0), Guide::H(25.0)]);
    }

    #[test]
    fn each_axis_snaps_on_its_own() {
        let (xs, ys) = targets(&[(0.0, 0.0, 100.0, 50.0)]);
        let (p, g) = snap((98.0, 80.0), &xs, &ys, 5.0);
        assert_eq!(p, (100.0, 80.0));
        assert_eq!(g, vec![Guide::V(100.0)]);
    }

    #[test]
    fn far_from_everything_nothing_happens() {
        let (xs, ys) = targets(&[(0.0, 0.0, 100.0, 50.0)]);
        let (p, g) = snap((70.0, 40.0), &xs, &ys, 5.0);
        assert_eq!(p, (70.0, 40.0));
        assert!(g.is_empty());
    }

    #[test]
    fn the_nearer_of_two_targets_wins() {
        let (p, _) = snap((52.0, 0.0), &[48.0, 55.0], &[], 6.0);
        assert_eq!(p.0, 55.0);
    }
}
