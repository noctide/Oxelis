//! Guides (docs/design.md 31.4): while a shape is dragged, its corner is pulled onto the edges and
//! middles of the selection and of the other annotations when it comes close, and a guide line is
//! shown. There is no button for it. Pure geometry.

use crate::shapes::Pt;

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
