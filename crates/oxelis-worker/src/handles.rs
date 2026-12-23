//! Editing a selection after it was drawn (docs/design.md 31.2): the eight handles, the move
//! handle, and what dragging each of them does. Pure geometry, tested without a screen.

use crate::select::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    /// Top edge: moves only the top.
    N,
    S,
    W,
    E,
    NW,
    NE,
    SW,
    SE,
    /// The handle outside the top-right corner: moves the whole selection.
    Move,
}

/// Length of an edge bar and the side of a corner dot, in pixels.
pub const BAR: i32 = 18;
pub const DOT: i32 = 9;
/// How far the move handle sits outside the corner and how big it is.
pub const MOVER: i32 = 18;
/// Extra pixels around a handle where the mouse still hits it.
const SLOP: i32 = 4;
/// The smallest selection a drag can make.
pub const MIN_SIZE: i32 = 4;

/// None means a new selection. Only the dragged sides of an existing one may snap.
pub fn snap_edges(r: Rect, handle: Option<Handle>, targets: &[Rect], w: i32, h: i32) -> Rect {
    use Handle::*;
    const RANGE: i32 = 6;
    let mut delta = [RANGE + 1; 4];
    let mut offer = |side: usize, offset: i32| {
        if offset.abs() < delta[side].abs() { delta[side] = offset; }
    };
    for t in targets {
        if t.y <= r.bottom() + RANGE && t.bottom() >= r.y - RANGE {
            for x in [t.x, t.right()] {
                offer(0, x - r.x);
                offer(1, x - r.right());
            }
        }
        if t.x <= r.right() + RANGE && t.right() >= r.x - RANGE {
            for y in [t.y, t.bottom()] {
                offer(2, y - r.y);
                offer(3, y - r.bottom());
            }
        }
    }
    let [l, rgt, t, b] = delta;
    let within = |d: i32| if d.abs() <= RANGE { d } else { 0 };
    if handle == Some(Move) {
        let best = |a: i32, b: i32| within(if a.abs() <= b.abs() { a } else { b });
        return drag(r, Move, best(l, rgt), best(t, b), false, w, h);
    }
    let mut out = r;
    if matches!(handle, None | Some(W | NW | SW)) { out.x += within(l); }
    if matches!(handle, None | Some(N | NW | NE)) { out.y += within(t); }
    let right = r.right() + if matches!(handle, None | Some(E | NE | SE)) { within(rgt) } else { 0 };
    let bottom = r.bottom() + if matches!(handle, None | Some(S | SW | SE)) { within(b) } else { 0 };
    out.w = right - out.x;
    out.h = bottom - out.y;
    if out.w < MIN_SIZE { out.x = r.x; out.w = r.w; }
    if out.h < MIN_SIZE { out.y = r.y; out.h = r.h; }
    out
}

/// Where a handle is drawn.
pub fn handle_rect(sel: Rect, h: Handle) -> Rect {
    let (cx, cy) = (sel.x + sel.w / 2, sel.y + sel.h / 2);
    let bar_w = BAR.min((sel.w / 2).max(DOT));
    let bar_h = BAR.min((sel.h / 2).max(DOT));
    let thin = 5;
    match h {
        Handle::N => Rect { x: cx - bar_w / 2, y: sel.y - thin / 2 - 1, w: bar_w, h: thin },
        Handle::S => Rect { x: cx - bar_w / 2, y: sel.bottom() - thin / 2 - 1, w: bar_w, h: thin },
        Handle::W => Rect { x: sel.x - thin / 2 - 1, y: cy - bar_h / 2, w: thin, h: bar_h },
        Handle::E => Rect { x: sel.right() - thin / 2 - 1, y: cy - bar_h / 2, w: thin, h: bar_h },
        Handle::NW => Rect { x: sel.x - DOT / 2, y: sel.y - DOT / 2, w: DOT, h: DOT },
        Handle::NE => Rect { x: sel.right() - DOT / 2, y: sel.y - DOT / 2, w: DOT, h: DOT },
        Handle::SW => Rect { x: sel.x - DOT / 2, y: sel.bottom() - DOT / 2, w: DOT, h: DOT },
        Handle::SE => Rect { x: sel.right() - DOT / 2, y: sel.bottom() - DOT / 2, w: DOT, h: DOT },
        Handle::Move => Rect { x: sel.right() + 6, y: sel.y - MOVER - 6, w: MOVER, h: MOVER },
    }
}

const ALL: [Handle; 9] = [Handle::NW, Handle::NE, Handle::SW, Handle::SE, Handle::Move, Handle::N, Handle::S, Handle::W, Handle::E];

/// The handle under `p`, corners and the move handle before edges (they overlap near the corners).
pub fn hit(sel: Rect, p: (i32, i32)) -> Option<Handle> {
    ALL.iter().copied().find(|&h| {
        let r = handle_rect(sel, h).inflate(SLOP);
        p.0 >= r.x && p.0 < r.right() && p.1 >= r.y && p.1 < r.bottom()
    })
}

/// Everything the handles can have painted: for repainting after a change.
pub fn paint_area(sel: Rect) -> Rect {
    ALL.iter().fold(sel.inflate(DOT), |acc, &h| acc.union(&handle_rect(sel, h).inflate(2)))
}

/// The selection after dragging `handle` by (`dx`, `dy`) from where it was when the drag started.
/// With `keep_ratio` the width-to-height ratio of `start` is kept. The result stays inside
/// `[0,bw) x [0,bh)` and is at least `MIN_SIZE` big.
pub fn drag(start: Rect, handle: Handle, dx: i32, dy: i32, keep_ratio: bool, bw: i32, bh: i32) -> Rect {
    if handle == Handle::Move {
        return Rect { x: (start.x + dx).clamp(0, (bw - start.w).max(0)), y: (start.y + dy).clamp(0, (bh - start.h).max(0)), ..start };
    }
    let (mut l, mut t, mut r, mut b) = (start.x, start.y, start.right(), start.bottom());
    let (left, right, top, bottom) = (
        matches!(handle, Handle::W | Handle::NW | Handle::SW),
        matches!(handle, Handle::E | Handle::NE | Handle::SE),
        matches!(handle, Handle::N | Handle::NW | Handle::NE),
        matches!(handle, Handle::S | Handle::SW | Handle::SE),
    );
    if left {
        l = (l + dx).clamp(0, r - MIN_SIZE);
    }
    if right {
        r = (r + dx).clamp(l + MIN_SIZE, bw);
    }
    if top {
        t = (t + dy).clamp(0, b - MIN_SIZE);
    }
    if bottom {
        b = (b + dy).clamp(t + MIN_SIZE, bh);
    }
    if keep_ratio && start.w > 0 && start.h > 0 {
        let ratio = start.w as f64 / start.h as f64;
        let (w, h) = ((r - l) as f64, (b - t) as f64);
        // which dimension leads: the one that was dragged; for a corner, the one that changed more
        let width_leads = match (left || right, top || bottom) {
            (true, false) => true,
            (false, true) => false,
            _ => (w / start.w as f64 - 1.0).abs() >= (h / start.h as f64 - 1.0).abs(),
        };
        let (mut nw, mut nh) = if width_leads { (w, w / ratio) } else { (h * ratio, h) };
        // keep inside the frame: shrink both if the room on the growing side runs out
        let room_w = if left { r as f64 } else if right { (bw - l) as f64 } else { bw as f64 };
        let room_h = if top { b as f64 } else if bottom { (bh - t) as f64 } else { bh as f64 };
        let k = (room_w / nw).min(room_h / nh).min(1.0);
        nw *= k;
        nh *= k;
        let (nw, nh) = ((nw.round() as i32).max(MIN_SIZE), (nh.round() as i32).max(MIN_SIZE));
        // the fixed side stays put; an edge handle grows the other dimension around its middle
        let fixed_x = if left { r - nw } else if right { l } else { start.x + (start.w - nw) / 2 };
        let fixed_y = if top { b - nh } else if bottom { t } else { start.y + (start.h - nh) / 2 };
        let x = fixed_x.clamp(0, (bw - nw).max(0));
        let y = fixed_y.clamp(0, (bh - nh).max(0));
        return Rect { x, y, w: nw, h: nh };
    }
    Rect { x: l, y: t, w: r - l, h: b - t }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEL: Rect = Rect { x: 100, y: 100, w: 200, h: 100 };
    const W: i32 = 1000;
    const H: i32 = 800;

    #[test]
    fn snapping_respects_the_handle_and_keeps_move_dimensions() {
        let target = Rect { x: 94, y: 97, w: 211, h: 107 };
        let snap = |handle| snap_edges(SEL, handle, &[target], W, H);
        assert_eq!(snap(None), target);
        assert_eq!(snap(Some(Handle::E)), Rect { w: 205, ..SEL });
        assert_eq!(snap(Some(Handle::NW)), Rect { x: 94, y: 97, w: 206, h: 103 });
        assert_eq!(snap(Some(Handle::Move)), Rect { x: 105, y: 97, ..SEL });
    }

    #[test]
    fn snapping_ignores_distant_edges_and_never_collapses_a_small_selection() {
        let far = Rect { x: 93, y: 93, w: 214, h: 114 };
        let below = Rect { x: 102, y: 400, ..SEL };
        assert_eq!(snap_edges(SEL, None, &[far, below], W, H), SEL);
        let tiny = Rect { x: 98, y: 98, w: 4, h: 4 };
        assert_eq!(snap_edges(tiny, None, &[SEL], W, H), tiny);
    }

    #[test]
    fn handles_sit_on_the_edges_corners_and_outside_the_top_right() {
        assert_eq!(hit(SEL, (100, 100)), Some(Handle::NW));
        assert_eq!(hit(SEL, (300, 200)), Some(Handle::SE));
        assert_eq!(hit(SEL, (200, 100)), Some(Handle::N));
        assert_eq!(hit(SEL, (200, 200)), Some(Handle::S));
        assert_eq!(hit(SEL, (100, 150)), Some(Handle::W));
        assert_eq!(hit(SEL, (300, 150)), Some(Handle::E));
        let m = handle_rect(SEL, Handle::Move);
        assert!(m.x >= SEL.right() && m.bottom() <= SEL.y, "{m:?}");
        assert_eq!(hit(SEL, (m.x + 3, m.y + 3)), Some(Handle::Move));
        // the inside of the selection is no handle
        assert_eq!(hit(SEL, (200, 150)), None);
        assert_eq!(hit(SEL, (50, 50)), None);
    }

    #[test]
    fn a_tiny_selection_still_has_reachable_handles() {
        let tiny = Rect { x: 50, y: 50, w: 10, h: 10 };
        assert_eq!(hit(tiny, (50, 50)), Some(Handle::NW));
        assert_eq!(hit(tiny, (60, 60)), Some(Handle::SE));
        let bar = handle_rect(tiny, Handle::N);
        assert!(bar.w <= tiny.w.max(DOT), "{bar:?}");
    }

    #[test]
    fn an_edge_moves_one_side_a_corner_two() {
        assert_eq!(drag(SEL, Handle::E, 50, 30, false, W, H), Rect { x: 100, y: 100, w: 250, h: 100 });
        assert_eq!(drag(SEL, Handle::N, 30, -40, false, W, H), Rect { x: 100, y: 60, w: 200, h: 140 });
        assert_eq!(drag(SEL, Handle::SE, 20, 10, false, W, H), Rect { x: 100, y: 100, w: 220, h: 110 });
        assert_eq!(drag(SEL, Handle::NW, 20, 10, false, W, H), Rect { x: 120, y: 110, w: 180, h: 90 });
    }

    #[test]
    fn dragging_past_the_opposite_side_stops_at_the_minimum_size() {
        let r = drag(SEL, Handle::E, -500, 0, false, W, H);
        assert_eq!((r.x, r.w), (100, MIN_SIZE));
        let r = drag(SEL, Handle::NW, 500, 500, false, W, H);
        assert_eq!((r.w, r.h), (MIN_SIZE, MIN_SIZE));
        assert_eq!((r.right(), r.bottom()), (300, 200));
    }

    #[test]
    fn the_selection_never_leaves_the_frame() {
        let r = drag(SEL, Handle::SE, 5000, 5000, false, W, H);
        assert_eq!((r.right(), r.bottom()), (W, H));
        let r = drag(SEL, Handle::NW, -5000, -5000, false, W, H);
        assert_eq!((r.x, r.y), (0, 0));
    }

    #[test]
    fn the_move_handle_keeps_the_size_and_the_frame() {
        assert_eq!(drag(SEL, Handle::Move, 40, -30, false, W, H), Rect { x: 140, y: 70, ..SEL });
        let r = drag(SEL, Handle::Move, 5000, 5000, false, W, H);
        assert_eq!((r.w, r.h, r.right(), r.bottom()), (200, 100, W, H));
        let r = drag(SEL, Handle::Move, -5000, -5000, false, W, H);
        assert_eq!((r.x, r.y), (0, 0));
    }

    #[test]
    fn shift_keeps_the_ratio_of_the_start() {
        // 2:1
        let r = drag(SEL, Handle::SE, 100, 3, true, W, H);
        assert_eq!((r.x, r.y), (100, 100));
        assert!((r.w as f64 / r.h as f64 - 2.0).abs() < 0.05, "{r:?}");
        assert_eq!(r.w, 300);
        // the other corner: the opposite corner stays where it was
        let r = drag(SEL, Handle::NW, -40, -1, true, W, H);
        assert_eq!((r.right(), r.bottom()), (300, 200));
        assert!((r.w as f64 / r.h as f64 - 2.0).abs() < 0.05, "{r:?}");
        // an edge: the other dimension follows around its middle
        let r = drag(SEL, Handle::E, 100, 0, true, W, H);
        assert_eq!((r.x, r.w, r.h), (100, 300, 150));
        assert_eq!(r.y, 75);
    }

    #[test]
    fn shift_near_the_frame_edge_shrinks_instead_of_leaving_the_frame() {
        let r = drag(SEL, Handle::SE, 5000, 5000, true, W, H);
        assert!(r.right() <= W && r.bottom() <= H, "{r:?}");
        assert!((r.w as f64 / r.h as f64 - 2.0).abs() < 0.05, "{r:?}");
    }

    #[test]
    fn the_paint_area_covers_all_handles() {
        let area = paint_area(SEL);
        for h in ALL {
            let r = handle_rect(SEL, h);
            assert!(r.x >= area.x && r.y >= area.y && r.right() <= area.right() && r.bottom() <= area.bottom(), "{h:?}");
        }
    }
}
