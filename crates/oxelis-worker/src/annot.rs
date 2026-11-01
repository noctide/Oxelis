//! The annotations of a screenshot (docs/design.md 31.3): what the user drew on the selection,
//! with undo and redo, and how it is drawn into the pixels. Coordinates are those of the frozen
//! frame, so the selection can be moved or resized afterwards without losing a stroke.

use crate::raster::{self, Rgb, Surface};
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
}

#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub kind: Kind,
    pub color: Rgb,
    pub width: f32,
    pub dashed: bool,
}

/// What the user drew, and what he took back.
#[derive(Clone, Debug, Default)]
pub struct Document {
    items: Vec<Annotation>,
    undone: Vec<Annotation>,
    /// Everything `clear` removed, so that undo can bring it back.
    cleared: Vec<Vec<Annotation>>,
}

impl Document {
    pub fn items(&self) -> &[Annotation] {
        &self.items
    }

    pub fn can_undo(&self) -> bool {
        !self.items.is_empty() || !self.cleared.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    pub fn add(&mut self, a: Annotation) {
        self.items.push(a);
        self.undone.clear();
        self.cleared.clear();
    }

    pub fn undo(&mut self) -> bool {
        if let Some(a) = self.items.pop() {
            self.undone.push(a);
            true
        } else if let Some(all) = self.cleared.pop() {
            self.items = all;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        match self.undone.pop() {
            Some(a) => {
                self.items.push(a);
                true
            }
            None => false,
        }
    }

    /// Removes everything; undo brings it back.
    pub fn clear(&mut self) -> bool {
        if self.items.is_empty() {
            return false;
        }
        self.cleared.push(std::mem::take(&mut self.items));
        self.undone.clear();
        true
    }
}

fn shift(pts: &[Pt], origin: (i32, i32)) -> Vec<Pt> {
    pts.iter().map(|p| (p.0 - origin.0 as f32, p.1 - origin.1 as f32)).collect()
}

/// Draws one annotation into `s`; `origin` is the frame position of the top-left pixel of `s`.
pub fn draw(s: &mut Surface, a: &Annotation, origin: (i32, i32)) {
    let dash = a.dashed.then_some((a.width * 3.0 + 3.0, a.width * 2.0 + 3.0));
    match &a.kind {
        Kind::Shape(kind, p, q, corner) => {
            let outline = shapes::outline_with(*kind, (p.0 - origin.0 as f32, p.1 - origin.1 as f32), (q.0 - origin.0 as f32, q.1 - origin.1 as f32), *corner);
            raster::stroke(s, &outline, true, a.width, a.color, dash);
        }
        Kind::Line { a: p, b: q, heads } => {
            let (mut p0, mut q0) = ((p.0 - origin.0 as f32, p.1 - origin.1 as f32), (q.0 - origin.0 as f32, q.1 - origin.1 as f32));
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
    }
}

/// Draws all annotations.
pub fn draw_all(s: &mut Surface, items: &[Annotation], origin: (i32, i32)) {
    for a in items {
        draw(s, a, origin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(color: Rgb) -> Annotation {
        Annotation { kind: Kind::Shape(ShapeKind::Rect, (10.0, 10.0), (30.0, 30.0), 0.0), color, width: 2.0, dashed: false }
    }

    #[test]
    fn undo_redo_and_clear_work_like_everybody_expects() {
        let mut d = Document::default();
        assert!(!d.can_undo() && !d.can_redo());
        d.add(rect(1));
        d.add(rect(2));
        assert!(d.undo());
        assert_eq!(d.items().len(), 1);
        assert!(d.can_redo());
        assert!(d.redo());
        assert_eq!(d.items().len(), 2);
        // drawing something new throws away what could have been redone
        d.undo();
        d.add(rect(3));
        assert!(!d.can_redo());
        // clear, and undo brings it all back at once
        assert!(d.clear());
        assert!(d.items().is_empty());
        assert!(d.can_undo());
        assert!(d.undo());
        assert_eq!(d.items().iter().map(|a| a.color).collect::<Vec<_>>(), vec![1, 3]);
        assert!(!Document::default().clone().undo());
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
}
