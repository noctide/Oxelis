//! The annotations of a screenshot (docs/design.md 31.3): what the user drew on the selection,
//! with undo and redo, and how it is drawn into the pixels. Coordinates are those of the frozen
//! frame, so the selection can be moved or resized afterwards without losing a stroke.

use crate::raster::{self, Mask, Rgb, Surface};
use crate::shapes::{self, Pt, ShapeKind};

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A shape in the box spanned by two corners; the last number rounds the corners of a rectangle (0..1).
    Shape(ShapeKind, Pt, Pt, f32),
    /// A line from `a` to `b` with 0, 1 (at `b`) or 2 arrow heads.
    Line { a: Pt, b: Pt, heads: u8 },
    /// A free hand stroke.
    Pen(Vec<Pt>),
    /// A free hand closed shape.
    Freeform(Vec<Pt>),
    /// A translucent marker stroke.
    Marker(Vec<Pt>),
    /// Text, rendered to a coverage mask when it was typed; `at` is the top-left corner.
    Text { at: Pt, mask: Mask },
    /// A numbered disc: `at` is its centre, `mask` the digits (drawn white on the disc).
    Number { at: Pt, n: u32, radius: f32, mask: Mask },
    /// The picture under the box, blocked into squares of `block` pixels.
    Mosaic { a: Pt, b: Pt, block: i32 },
    /// Everything outside the box darkened.
    Focus { a: Pt, b: Pt },
    /// A round lens that shows the picture below it larger.
    Magnifier { at: Pt, radius: f32, zoom: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub kind: Kind,
    pub color: Rgb,
    pub width: f32,
    pub dashed: bool,
}

/// One undoable step.
#[derive(Clone, Debug)]
enum Action {
    Add,
    /// Items taken away, as (index at that moment, item), in the order they were taken.
    Remove(Vec<(usize, Annotation)>),
    Clear(Vec<Annotation>),
}

/// What the user drew, and what he took back.
#[derive(Clone, Debug, Default)]
pub struct Document {
    items: Vec<Annotation>,
    done: Vec<Action>,
    /// What was undone, ready to be redone: the action and, for an added item, the item.
    undone: Vec<(Action, Option<Annotation>)>,
}

impl Document {
    pub fn items(&self) -> &[Annotation] {
        &self.items
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    /// How many numbered discs there are: the next one is this plus one.
    pub fn numbers(&self) -> u32 {
        self.items.iter().filter(|a| matches!(a.kind, Kind::Number { .. })).count() as u32
    }

    pub fn add(&mut self, a: Annotation) {
        self.items.push(a);
        self.done.push(Action::Add);
        self.undone.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some(action) = self.done.pop() else { return false };
        match action {
            Action::Add => {
                let item = self.items.pop();
                self.undone.push((Action::Add, item));
            }
            Action::Remove(removed) => {
                for (i, a) in removed.iter().rev() {
                    self.items.insert((*i).min(self.items.len()), a.clone());
                }
                self.undone.push((Action::Remove(removed), None));
            }
            Action::Clear(all) => {
                self.items = all.clone();
                self.undone.push((Action::Clear(all), None));
            }
        }
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some((action, item)) = self.undone.pop() else { return false };
        match &action {
            Action::Add => {
                if let Some(a) = item {
                    self.items.push(a);
                }
            }
            Action::Remove(removed) => {
                for (i, _) in removed {
                    if *i < self.items.len() {
                        self.items.remove(*i);
                    }
                }
            }
            Action::Clear(_) => self.items.clear(),
        }
        self.done.push(action);
        true
    }

    /// Removes everything; undo brings it back.
    pub fn clear(&mut self) -> bool {
        if self.items.is_empty() {
            return false;
        }
        self.done.push(Action::Clear(std::mem::take(&mut self.items)));
        self.undone.clear();
        true
    }

    /// The eraser: takes away every annotation within `radius` of `p`. `new_stroke` starts a new
    /// undo step; without it the removal joins the step of the stroke that is going on, so that
    /// one drag is one undo.
    pub fn erase_at(&mut self, p: Pt, radius: f32, new_stroke: bool) -> bool {
        let hit: Vec<usize> = (0..self.items.len()).filter(|&i| hit(&self.items[i], p, radius)).collect();
        if hit.is_empty() {
            return false;
        }
        let mut taken = Vec::new();
        for &i in hit.iter().rev() {
            taken.push((i, self.items.remove(i)));
        }
        match (new_stroke, self.done.last_mut()) {
            (false, Some(Action::Remove(prev))) => prev.extend(taken),
            _ => {
                self.done.push(Action::Remove(taken));
            }
        }
        self.undone.clear();
        true
    }
}

fn shift(pts: &[Pt], origin: (i32, i32)) -> Vec<Pt> {
    pts.iter().map(|p| (p.0 - origin.0 as f32, p.1 - origin.1 as f32)).collect()
}

fn local(p: Pt, origin: (i32, i32)) -> Pt {
    (p.0 - origin.0 as f32, p.1 - origin.1 as f32)
}

fn box_of(a: Pt, b: Pt, origin: (i32, i32)) -> (i32, i32, i32, i32) {
    let (l, t, r, bt) = shapes::bounds(local(a, origin), local(b, origin));
    (l.round() as i32, t.round() as i32, r.round() as i32, bt.round() as i32)
}

/// Draws one annotation into `s`; `origin` is the frame position of the top-left pixel of `s`.
pub fn draw(s: &mut Surface, a: &Annotation, origin: (i32, i32)) {
    let dash = a.dashed.then_some((a.width * 3.0 + 3.0, a.width * 2.0 + 3.0));
    match &a.kind {
        Kind::Shape(kind, p, q, corner) => {
            let outline = shapes::outline_with(*kind, local(*p, origin), local(*q, origin), *corner);
            raster::stroke(s, &outline, true, a.width, a.color, dash);
        }
        Kind::Line { a: p, b: q, heads } => {
            let (mut p0, mut q0) = (local(*p, origin), local(*q, origin));
            let mut head_polys = Vec::new();
            if *heads >= 1 {
                if let Some((poly, end)) = shapes::arrow_head(q0, p0, a.width) {
                    head_polys.push(poly);
                    q0 = end;
                }
            }
            if *heads >= 2 {
                if let Some((poly, end)) = shapes::arrow_head(p0, q0, a.width) {
                    head_polys.push(poly);
                    p0 = end;
                }
            }
            raster::stroke(s, &[p0, q0], false, a.width, a.color, dash);
            for poly in head_polys {
                raster::fill(s, &poly, a.color);
                raster::stroke(s, &poly, true, 1.0, a.color, None); // a hair of outline: no gap at the edge
            }
        }
        Kind::Pen(pts) => raster::stroke(s, &shift(pts, origin), false, a.width, a.color, dash),
        Kind::Freeform(pts) => raster::stroke(s, &shift(pts, origin), true, a.width, a.color, dash),
        Kind::Marker(pts) => raster::stroke_alpha(s, &shift(pts, origin), false, a.width, a.color, None, 0.4),
        Kind::Text { at, mask } => {
            let p = local(*at, origin);
            raster::blend_mask(s, p.0.round() as i32, p.1.round() as i32, mask, a.color);
        }
        Kind::Number { at, radius, mask, .. } => {
            let c = local(*at, origin);
            let n = (radius * 4.0).clamp(24.0, 96.0) as usize;
            let disc: Vec<Pt> = (0..n).map(|i| (c.0 + radius * (std::f32::consts::TAU * i as f32 / n as f32).cos(), c.1 + radius * (std::f32::consts::TAU * i as f32 / n as f32).sin())).collect();
            raster::fill(s, &disc, a.color);
            raster::stroke(s, &disc, true, 1.0, a.color, None);
            raster::blend_mask(s, (c.0 - mask.w as f32 / 2.0).round() as i32, (c.1 - mask.h as f32 / 2.0).round() as i32, mask, 0xFFFFFF);
        }
        Kind::Mosaic { a: p, b: q, block } => raster::pixelate(s, box_of(*p, *q, origin), *block),
        Kind::Focus { a: p, b: q } => raster::dim_outside(s, box_of(*p, *q, origin), 0.4),
        Kind::Magnifier { at, radius, zoom } => raster::magnify(s, local(*at, origin), *radius, *zoom),
    }
}

/// Draws all annotations.
pub fn draw_all(s: &mut Surface, items: &[Annotation], origin: (i32, i32)) {
    for a in items {
        draw(s, a, origin);
    }
}

fn dist_to_segment(p: Pt, a: Pt, b: Pt) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 <= f32::EPSILON { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) };
    ((p.0 - (a.0 + t * dx)).powi(2) + (p.1 - (a.1 + t * dy)).powi(2)).sqrt()
}

fn dist_to_path(p: Pt, pts: &[Pt], closed: bool) -> f32 {
    let mut best = pts.first().map_or(f32::MAX, |q| ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt());
    for w in pts.windows(2) {
        best = best.min(dist_to_segment(p, w[0], w[1]));
    }
    if closed && pts.len() > 2 {
        best = best.min(dist_to_segment(p, pts[pts.len() - 1], pts[0]));
    }
    best
}

fn in_box(p: Pt, a: Pt, b: Pt, slack: f32) -> bool {
    let (l, t, r, bt) = shapes::bounds(a, b);
    p.0 >= l - slack && p.0 <= r + slack && p.1 >= t - slack && p.1 <= bt + slack
}

/// Is `p` on the annotation, give or take `radius` (the size of the eraser)?
pub fn hit(a: &Annotation, p: Pt, radius: f32) -> bool {
    let reach = radius + a.width / 2.0;
    match &a.kind {
        Kind::Shape(kind, q, r, corner) => dist_to_path(p, &shapes::outline_with(*kind, *q, *r, *corner), true) <= reach,
        Kind::Line { a: q, b: r, .. } => dist_to_segment(p, *q, *r) <= reach,
        Kind::Pen(pts) | Kind::Marker(pts) => dist_to_path(p, pts, false) <= reach,
        Kind::Freeform(pts) => dist_to_path(p, pts, true) <= reach,
        Kind::Text { at, mask } => in_box(p, *at, (at.0 + mask.w as f32, at.1 + mask.h as f32), radius),
        Kind::Number { at, radius: r, .. } => ((p.0 - at.0).powi(2) + (p.1 - at.1).powi(2)).sqrt() <= r + radius,
        Kind::Mosaic { a: q, b: r, .. } | Kind::Focus { a: q, b: r } => in_box(p, *q, *r, radius),
        Kind::Magnifier { at, radius: r, .. } => ((p.0 - at.0).powi(2) + (p.1 - at.1).powi(2)).sqrt() <= r + radius,
    }
}

/// The box around an annotation (left, top, right, bottom), for snapping and guides.
pub fn bbox(a: &Annotation) -> (f32, f32, f32, f32) {
    let pts = |v: &[Pt]| {
        v.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1)))
    };
    match &a.kind {
        Kind::Shape(_, p, q, _) | Kind::Mosaic { a: p, b: q, .. } | Kind::Focus { a: p, b: q } | Kind::Line { a: p, b: q, .. } => shapes::bounds(*p, *q),
        Kind::Pen(v) | Kind::Freeform(v) | Kind::Marker(v) => pts(v),
        Kind::Text { at, mask } => (at.0, at.1, at.0 + mask.w as f32, at.1 + mask.h as f32),
        Kind::Number { at, radius, .. } | Kind::Magnifier { at, radius, .. } => (at.0 - radius, at.1 - radius, at.0 + radius, at.1 + radius),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(color: Rgb) -> Annotation {
        Annotation { kind: Kind::Shape(ShapeKind::Rect, (10.0, 10.0), (30.0, 30.0), 0.0), color, width: 2.0, dashed: false }
    }

    fn line(a: Pt, b: Pt) -> Annotation {
        Annotation { kind: Kind::Line { a, b, heads: 0 }, color: 0, width: 2.0, dashed: false }
    }

    fn colors(d: &Document) -> Vec<Rgb> {
        d.items().iter().map(|a| a.color).collect()
    }

    #[test]
    fn undo_redo_and_clear_work_like_everybody_expects() {
        let mut d = Document::default();
        assert!(!d.can_undo() && !d.can_redo());
        d.add(rect(1));
        d.add(rect(2));
        assert!(d.undo());
        assert_eq!(colors(&d), vec![1]);
        assert!(d.can_redo());
        assert!(d.redo());
        assert_eq!(colors(&d), vec![1, 2]);
        // drawing something new throws away what could have been redone
        d.undo();
        d.add(rect(3));
        assert!(!d.can_redo());
        // clear, and undo brings it all back at once; redo clears again
        assert!(d.clear());
        assert!(d.items().is_empty());
        assert!(d.can_undo());
        assert!(d.undo());
        assert_eq!(colors(&d), vec![1, 3]);
        assert!(d.redo());
        assert!(d.items().is_empty());
        assert!(!Document::default().undo());
        assert!(!Document::default().clear());
    }

    #[test]
    fn annotations_are_drawn_where_they_are_in_the_frame_not_in_the_selection() {
        // the selection starts at (100, 100) of the frame; the rectangle is at (110, 110) of the frame
        let a = Annotation { kind: Kind::Shape(ShapeKind::Rect, (110.0, 110.0), (130.0, 130.0), 0.0), color: 0xFF0000, width: 2.0, dashed: false };
        let mut buf = vec![255u8; 40 * 40 * 4];
        draw(&mut Surface { data: &mut buf, w: 40, h: 40 }, &a, (100, 100));
        let i = (10 * 40 + 20) * 4; // (20, 10) in selection coordinates: on the top side
        assert_eq!((buf[i + 2], buf[i + 1], buf[i]), (255, 0, 0));
        let j = (20 * 40 + 20) * 4; // the middle of the rectangle stays empty
        assert_eq!(buf[j], 255);
    }

    #[test]
    fn an_arrow_has_a_head_at_its_tip_and_two_heads_when_asked() {
        let one = Annotation { kind: Kind::Line { a: (5.0, 20.0), b: (75.0, 20.0), heads: 1 }, color: 0, width: 3.0, dashed: false };
        let two = Annotation { kind: Kind::Line { a: (5.0, 20.0), b: (75.0, 20.0), heads: 2 }, color: 0, width: 3.0, dashed: false };
        let ink = |a: &Annotation, x: i32, y: i32| {
            let mut buf = vec![255u8; 80 * 40 * 4];
            draw(&mut Surface { data: &mut buf, w: 80, h: 40 }, a, (0, 0));
            buf[((y * 80 + x) * 4) as usize] < 128
        };
        // 3 px above the line, near the tip: only the head is there (the shaft is 3 px wide)
        assert!(ink(&one, 68, 17), "the head at the tip");
        assert!(!ink(&one, 12, 17), "no head at the start of a one-headed arrow");
        assert!(ink(&two, 12, 17), "a head at the start too");
        assert!(ink(&one, 40, 20), "the shaft");
    }

    #[test]
    fn dashed_shapes_have_gaps() {
        let mut a = rect(0);
        a.dashed = true;
        a.width = 2.0;
        let mut buf = vec![255u8; 40 * 40 * 4];
        draw(&mut Surface { data: &mut buf, w: 40, h: 40 }, &a, (0, 0));
        let row: Vec<bool> = (10..30).map(|x| buf[((10 * 40 + x) * 4) as usize] < 128).collect();
        assert!(row.iter().any(|&b| b) && row.iter().any(|&b| !b), "{row:?}");
    }

    #[test]
    fn the_eraser_takes_what_it_touches_and_one_drag_is_one_undo() {
        let mut d = Document::default();
        d.add(line((0.0, 10.0), (100.0, 10.0)));
        d.add(line((0.0, 50.0), (100.0, 50.0)));
        d.add(line((0.0, 90.0), (100.0, 90.0)));
        assert!(!d.erase_at((50.0, 30.0), 5.0, true), "between the lines: nothing");
        assert!(d.erase_at((50.0, 12.0), 5.0, true));
        assert!(d.erase_at((50.0, 52.0), 5.0, false)); // the same drag
        assert_eq!(d.items().len(), 1);
        assert!(d.undo()); // both lines come back at once, in their places
        assert_eq!(d.items().len(), 3);
        let ys: Vec<f32> = d.items().iter().map(|a| bbox(a).1).collect();
        assert_eq!(ys, vec![10.0, 50.0, 90.0]);
        assert!(d.redo());
        assert_eq!(d.items().len(), 1);
        // a new drag is a new step
        d.add(line((0.0, 10.0), (100.0, 10.0)));
        assert!(d.erase_at((50.0, 10.0), 5.0, true));
        assert!(d.erase_at((50.0, 90.0), 5.0, true));
        assert!(d.undo());
        assert_eq!(d.items().len(), 1);
        assert!(d.undo());
        assert_eq!(d.items().len(), 2);
    }

    #[test]
    fn what_counts_as_a_hit_for_each_kind() {
        let r = rect(0); // outline of a square from (10,10) to (30,30)
        assert!(hit(&r, (20.0, 10.0), 3.0));
        assert!(!hit(&r, (20.0, 20.0), 3.0), "the inside of an outline is no hit");
        let pen = Annotation { kind: Kind::Pen(vec![(0.0, 0.0), (50.0, 0.0)]), color: 0, width: 4.0, dashed: false };
        assert!(hit(&pen, (25.0, 6.0), 5.0) && !hit(&pen, (25.0, 20.0), 5.0));
        let mask = Mask { w: 20, h: 10, cov: vec![255; 200] };
        let text = Annotation { kind: Kind::Text { at: (100.0, 100.0), mask }, color: 0, width: 1.0, dashed: false };
        assert!(hit(&text, (110.0, 105.0), 2.0) && !hit(&text, (150.0, 105.0), 2.0));
        let num = Annotation { kind: Kind::Number { at: (50.0, 50.0), n: 1, radius: 10.0, mask: Mask { w: 1, h: 1, cov: vec![255] } }, color: 0, width: 1.0, dashed: false };
        assert!(hit(&num, (58.0, 50.0), 2.0) && !hit(&num, (70.0, 50.0), 2.0));
        let mosaic = Annotation { kind: Kind::Mosaic { a: (0.0, 0.0), b: (10.0, 10.0), block: 4 }, color: 0, width: 1.0, dashed: false };
        assert!(hit(&mosaic, (5.0, 5.0), 1.0));
    }

    #[test]
    fn numbered_discs_count_and_draw_their_digits_in_white() {
        let mut d = Document::default();
        assert_eq!(d.numbers(), 0);
        let mask = Mask { w: 4, h: 6, cov: vec![255; 24] };
        d.add(Annotation { kind: Kind::Number { at: (20.0, 20.0), n: 1, radius: 10.0, mask }, color: 0xFF0000, width: 1.0, dashed: false });
        assert_eq!(d.numbers(), 1);
        let mut buf = vec![255u8; 40 * 40 * 4];
        draw_all(&mut Surface { data: &mut buf, w: 40, h: 40 }, d.items(), (0, 0));
        let at = |x: usize, y: usize| (buf[(y * 40 + x) * 4 + 2], buf[(y * 40 + x) * 4 + 1], buf[(y * 40 + x) * 4]);
        assert_eq!(at(14, 20), (255, 0, 0)); // the disc
        assert_eq!(at(20, 20), (255, 255, 255)); // the digit, white
        assert_eq!(at(5, 5), (255, 255, 255)); // outside: the background, also white here, so check a dark one:
        d.undo();
        assert_eq!(d.numbers(), 0);
    }

    #[test]
    fn local_tools_change_the_picture_under_them() {
        let grad: Vec<u8> = (0..30 * 30).flat_map(|i| [(i % 30 * 8) as u8, (i / 30 * 8) as u8, 0, 255]).collect();
        let mut buf = grad.clone();
        let mosaic = Annotation { kind: Kind::Mosaic { a: (10.0, 10.0), b: (20.0, 20.0), block: 5 }, color: 0, width: 1.0, dashed: false };
        draw(&mut Surface { data: &mut buf, w: 30, h: 30 }, &mosaic, (0, 0));
        assert_ne!(buf, grad);
        assert_eq!(&buf[..10 * 4], &grad[..10 * 4], "the rest of the picture is untouched");
        let mut b2 = grad.clone();
        let focus = Annotation { kind: Kind::Focus { a: (10.0, 10.0), b: (20.0, 20.0) }, color: 0, width: 1.0, dashed: false };
        draw(&mut Surface { data: &mut b2, w: 30, h: 30 }, &focus, (0, 0));
        let inside = (15 * 30 + 15) * 4;
        assert_eq!(&b2[inside..inside + 4], &grad[inside..inside + 4]);
        assert!(b2[(5 * 30 + 25) * 4 + 1] < grad[(5 * 30 + 25) * 4 + 1]);
    }
}
