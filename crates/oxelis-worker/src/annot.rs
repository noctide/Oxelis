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
    /// Text, rendered to a coverage mask when it was typed; `at` is the top-left corner. With `border` a
/// rectangle (as thick as the annotation's `width`) is drawn round it.
    Text { at: Pt, mask: Mask, border: bool },
    /// A numbered disc: `at` is its centre, `mask` the digits (drawn white on the disc).
    Number { at: Pt, n: u32, radius: f32, mask: Mask },
    /// The picture under the box, blocked into squares of `block` pixels.
    Mosaic { a: Pt, b: Pt, block: i32 },
    /// Everything outside the box darkened.
    Focus { a: Pt, b: Pt },
    /// A round lens that shows the picture below it larger.
    Magnifier { at: Pt, radius: f32, zoom: f32 },
    /// The eraser: wherever the stroke passes, everything drawn before it goes and the picture shows
    /// again. The annotation's `width` is the eraser's diameter. It is applied by `render`, not `draw`.
    Erase(Vec<Pt>),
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
        Kind::Text { at, mask, border } => {
            let p = local(*at, origin);
            raster::blend_mask(s, p.0.round() as i32, p.1.round() as i32, mask, a.color);
            if *border {
                // a little room round the text: the mask already has a 2 px margin
                let (l, t, r, b) = (p.0 - 3.0, p.1 - 1.0, p.0 + mask.w as f32 + 3.0, p.1 + mask.h as f32 + 1.0);
                raster::stroke(s, &[(l, t), (r, t), (r, b), (l, b)], true, a.width, a.color, None);
            }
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
        Kind::Erase(_) => {} // needs the picture underneath: see `render`
    }
}

/// Draws all annotations, in the order they were made, then `extra` (the stroke being drawn). An eraser stroke gives back the original
/// picture (`base`, the same size as `s`) wherever it passes, so it takes away only what was drawn
/// before it: what is drawn after it shows normally.
pub fn render(s: &mut Surface, items: &[Annotation], extra: &[Annotation], origin: (i32, i32)) {
    let erases = |v: &[Annotation]| v.iter().any(|a| matches!(a.kind, Kind::Erase(_)));
    let base = (erases(items) || erases(extra)).then(|| s.data.to_vec());
    for a in items.iter().chain(extra) {
        match (&a.kind, &base) {
            (Kind::Erase(pts), Some(base)) => erase(s, base, pts, a.width, origin),
            _ => draw(s, a, origin),
        }
    }
}

/// Puts the pixels of `base` back where a round brush of `diameter` passes along `pts` (anti-aliased
/// at its edge).
fn erase(s: &mut Surface, base: &[u8], pts: &[Pt], diameter: f32, origin: (i32, i32)) {
    if pts.is_empty() || base.len() != s.data.len() {
        return;
    }
    let local_pts = shift(pts, origin);
    let r = diameter / 2.0 + 2.0;
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in &local_pts {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    let (bx0, by0) = ((x0 - r).floor().max(0.0) as i32, (y0 - r).floor().max(0.0) as i32);
    let (bx1, by1) = (((x1 + r).ceil() as i32).min(s.w), ((y1 + r).ceil() as i32).min(s.h));
    if bx1 <= bx0 || by1 <= by0 {
        return;
    }
    let (bw, bh) = (bx1 - bx0, by1 - by0);
    // the brush drawn white on black: its brightness is the coverage
    let mut cov = vec![0u8; (bw * bh * 4) as usize];
    let mut brush = Surface { data: &mut cov, w: bw, h: bh };
    let mut path: Vec<Pt> = local_pts.iter().map(|p| (p.0 - bx0 as f32, p.1 - by0 as f32)).collect();
    if path.len() == 1 {
        path.push((path[0].0 + 0.01, path[0].1)); // a click is a dot
    }
    raster::stroke(&mut brush, &path, false, diameter, 0xFFFFFF, None);
    for y in 0..bh {
        for x in 0..bw {
            let c = cov[((y * bw + x) * 4 + 1) as usize] as u32;
            if c == 0 {
                continue;
            }
            let at = (((by0 + y) * s.w + bx0 + x) * 4) as usize;
            for k in 0..3 {
                let (cur, orig) = (s.data[at + k] as u32, base[at + k] as u32);
                s.data[at + k] = ((cur * (255 - c) + orig * c + 127) / 255) as u8;
            }
        }
    }
}

/// The box around an annotation, for the guide lines of the next shape.
pub fn bbox(a: &Annotation) -> (f32, f32, f32, f32) {
    let pts = |v: &[Pt]| v.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1)));
    match &a.kind {
        Kind::Shape(_, p, q, _) | Kind::Mosaic { a: p, b: q, .. } | Kind::Focus { a: p, b: q } | Kind::Line { a: p, b: q, .. } => shapes::bounds(*p, *q),
        Kind::Pen(v) | Kind::Freeform(v) | Kind::Marker(v) | Kind::Erase(v) => pts(v),
        Kind::Text { at, mask, .. } => (at.0 - 3.0, at.1 - 1.0, at.0 + mask.w as f32 + 3.0, at.1 + mask.h as f32 + 1.0),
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

    fn px(buf: &[u8], w: i32, x: i32, y: i32) -> u8 {
        buf[((y * w + x) * 4) as usize]
    }

    fn eraser(pts: Vec<Pt>, diameter: f32) -> Annotation {
        Annotation { kind: Kind::Erase(pts), color: 0, width: diameter, dashed: false }
    }

    /// A white picture of 100 x 40 with the annotations rendered over it.
    fn rendered(items: &[Annotation]) -> Vec<u8> {
        let mut buf = vec![255u8; 100 * 40 * 4];
        render(&mut Surface { data: &mut buf, w: 100, h: 40 }, items, &[], (0, 0));
        buf
    }

    #[test]
    fn the_eraser_takes_away_exactly_what_it_passes_over() {
        // a black line along y = 20, erased in the middle third only
        let items = [line((5.0, 20.0), (95.0, 20.0)), eraser(vec![(35.0, 20.0), (65.0, 20.0)], 8.0)];
        let buf = rendered(&items);
        assert!(px(&buf, 100, 15, 20) < 100, "the left third stays");
        assert!(px(&buf, 100, 85, 20) < 100, "the right third stays");
        assert_eq!(px(&buf, 100, 50, 20), 255, "the middle is gone: the picture shows again");
        // the eraser is round: just outside its reach the line is intact
        assert!(px(&buf, 100, 30, 20) < 100);
    }

    #[test]
    fn the_eraser_works_on_every_kind_and_gives_back_the_picture_not_white() {
        // a mosaic over a gradient: erasing a corner of it shows the original pixels there
        let mut base = vec![0u8; 100 * 40 * 4];
        for y in 0..40 {
            for x in 0..100 {
                let o = ((y * 100 + x) * 4) as usize;
                base[o..o + 4].copy_from_slice(&[(x * 2) as u8, (x * 2) as u8, (x * 2) as u8, 255]);
            }
        }
        let mosaic = Annotation { kind: Kind::Mosaic { a: (0.0, 0.0), b: (100.0, 40.0), block: 20 }, color: 0, width: 1.0, dashed: false };
        let mut with = base.clone();
        render(&mut Surface { data: &mut with, w: 100, h: 40 }, std::slice::from_ref(&mosaic), &[], (0, 0));
        assert_ne!(px(&with, 100, 51, 10), px(&base, 100, 51, 10), "the mosaic changed the picture");
        let mut erased = base.clone();
        render(&mut Surface { data: &mut erased, w: 100, h: 40 }, &[mosaic, eraser(vec![(51.0, 10.0)], 10.0)], &[], (0, 0));
        assert_eq!(px(&erased, 100, 51, 10), px(&base, 100, 51, 10), "a click with the eraser is a dot that restores the original");
        assert_eq!(px(&erased, 100, 90, 30), px(&with, 100, 90, 30), "elsewhere the mosaic stays");
    }

    #[test]
    fn what_is_drawn_after_the_eraser_is_not_erased_and_undo_takes_back_the_stroke() {
        let first = line((5.0, 20.0), (95.0, 20.0));
        let wipe = eraser(vec![(0.0, 20.0), (100.0, 20.0)], 12.0);
        let second = line((40.0, 20.0), (60.0, 20.0));
        let buf = rendered(&[first.clone(), wipe.clone(), second.clone()]);
        assert_eq!(px(&buf, 100, 20, 20), 255, "the first line is gone");
        assert!(px(&buf, 100, 50, 20) < 100, "the line drawn afterwards is there");
        let mut d = Document::default();
        d.add(first);
        d.add(wipe);
        assert_eq!(px(&rendered(d.items()), 100, 20, 20), 255);
        assert!(d.undo());
        assert!(px(&rendered(d.items()), 100, 20, 20) < 100, "undo takes back one eraser stroke, not the line");
        assert!(d.redo());
        assert_eq!(px(&rendered(d.items()), 100, 20, 20), 255);
    }

    #[test]
    fn the_stroke_being_drawn_shows_its_effect_while_it_is_dragged() {
        let mut buf = vec![255u8; 100 * 40 * 4];
        render(&mut Surface { data: &mut buf, w: 100, h: 40 }, &[line((5.0, 20.0), (95.0, 20.0))], &[eraser(vec![(30.0, 20.0), (70.0, 20.0)], 8.0)], (0, 0));
        assert_eq!(px(&buf, 100, 50, 20), 255);
        assert!(px(&buf, 100, 90, 20) < 100);
    }

    #[test]
    fn an_eraser_stroke_outside_the_picture_or_empty_does_nothing() {
        let items = [line((5.0, 20.0), (95.0, 20.0)), eraser(vec![], 8.0), eraser(vec![(500.0, 500.0), (600.0, 600.0)], 8.0), eraser(vec![(-50.0, -50.0)], 8.0)];
        let buf = rendered(&items);
        assert!(px(&buf, 100, 50, 20) < 100);
    }

    #[test]
    fn text_has_no_border_unless_asked_for() {
        let mask = Mask { w: 20, h: 10, cov: vec![0; 200] }; // nothing to draw: only a border could change a pixel
        let at = (20.0, 12.0);
        let plain = Annotation { kind: Kind::Text { at, mask: mask.clone(), border: false }, color: 0, width: 2.0, dashed: false };
        let boxed = Annotation { kind: Kind::Text { at, mask, border: true }, color: 0, width: 2.0, dashed: false };
        assert!(rendered(&[plain]).chunks(4).all(|p| p[0] == 255), "no border: the picture is untouched");
        let buf = rendered(&[boxed]);
        assert!(px(&buf, 100, 20, 11) < 100 || px(&buf, 100, 19, 11) < 100, "the left edge of the border");
        assert!(px(&buf, 100, 30, 11) < 100 || px(&buf, 100, 30, 12) < 100, "the top edge of the border");
        assert_eq!(px(&buf, 100, 30, 17), 255, "inside the border stays clear");
    }

    #[test]
    fn numbered_discs_count_and_draw_their_digits_in_white() {
        let mut d = Document::default();
        assert_eq!(d.numbers(), 0);
        let mask = Mask { w: 4, h: 6, cov: vec![255; 24] };
        d.add(Annotation { kind: Kind::Number { at: (20.0, 20.0), n: 1, radius: 10.0, mask }, color: 0xFF0000, width: 1.0, dashed: false });
        assert_eq!(d.numbers(), 1);
        let mut buf = vec![255u8; 40 * 40 * 4];
        render(&mut Surface { data: &mut buf, w: 40, h: 40 }, d.items(), &[], (0, 0));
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
