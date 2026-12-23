//! The annotations of a screenshot (docs/design.md 31.3): what the user drew on the selection,
//! with undo and redo, and how it is drawn into the pixels. Coordinates are those of the frozen
//! frame, so the selection can be moved or resized afterwards without losing a stroke.

use crate::raster::{self, Mask, Rgb, Surface};
use crate::shapes::{self, Pt, ShapeKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Solid,
    Dashed,
    Filled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberStyle {
    Disc,
    Ring,
    Square,
    Frame,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A shape in the box spanned by two corners; the last number rounds the corners of a rectangle (0..1).
    Shape(ShapeKind, Pt, Pt, f32),
    /// A line from `a` to `b` with 0, 1 (at `b`) or 2 arrow heads.
    /// `bend`: how far the middle of the line is pulled off the straight line ((0, 0) is straight).
    Line { a: Pt, b: Pt, heads: u8, bend: Pt, knots: Vec<Pt> },
    /// A free hand stroke.
    Pen(Vec<Pt>),
    /// A free hand closed shape.
    Freeform(Vec<Pt>),
    /// A closed shape with a straight edge between each pair of vertices.
    Polygon(Vec<Pt>),
    /// A translucent marker stroke.
    Marker(Vec<Pt>),
    /// Text, rendered to a coverage mask when it was typed (`text` is kept so it can be typed again);
    /// `at` is the top-left corner. With `border` a rectangle (as thick as the annotation's `width`) is
    /// drawn round it.
    Text { at: Pt, text: String, mask: Mask, border: bool },
    /// A number centred at `at`, with the digits rendered into `mask`.
    Number { at: Pt, n: u32, radius: f32, mask: Mask, style: NumberStyle },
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
    pub style: Style,
}

/// One undoable step.
#[derive(Clone, Debug)]
enum Action {
    Add,
    Clear(Vec<Annotation>),
    /// Item `i` was changed: holds what to put back (undo and redo swap it with the current one).
    Edit(usize, Annotation),
    /// Item `i` was deleted: undo puts it back, redo deletes it again.
    Remove(usize, Annotation),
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

    /// The highest number (0 without any): the next one is this plus one.
    pub fn numbers(&self) -> u32 {
        self.items.iter().filter_map(|a| if let Kind::Number { n, .. } = a.kind { Some(n) } else { None }).max().unwrap_or(0)
    }

    /// Replaces item `i` without a step of its own (while it is being dragged); `commit_edit` records it.
    pub fn set_live(&mut self, i: usize, a: Annotation) {
        if let Some(slot) = self.items.get_mut(i) {
            *slot = a;
        }
    }

    /// Records that item `i` was changed from `before` (by `set_live`) as one undoable step.
    pub fn commit_edit(&mut self, i: usize, before: Annotation) {
        if self.items.get(i).is_some_and(|now| *now != before) {
            self.done.push(Action::Edit(i, before));
            self.undone.clear();
        }
    }

    /// Deletes item `i`; undo brings it back.
    pub fn remove(&mut self, i: usize) -> bool {
        if i >= self.items.len() {
            return false;
        }
        let a = self.items.remove(i);
        self.done.push(Action::Remove(i, a));
        self.undone.clear();
        true
    }

    pub fn add(&mut self, a: Annotation) {
        self.items.push(a);
        self.done.push(Action::Add);
        self.undone.clear();
    }

    /// A double click on an existing annotation supersedes the first click's number or lens.
    pub fn discard_click(&mut self) {
        if matches!(self.done.last(), Some(Action::Add)) && self.items.last().is_some_and(|a| matches!(a.kind, Kind::Number { .. } | Kind::Magnifier { .. })) {
            self.done.pop();
            self.items.pop();
        }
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
            Action::Edit(i, other) => {
                if let Some(slot) = self.items.get_mut(i) {
                    let now = std::mem::replace(slot, other);
                    self.undone.push((Action::Edit(i, now), None));
                }
            }
            Action::Remove(i, a) => {
                let at = i.min(self.items.len());
                self.items.insert(at, a.clone());
                self.undone.push((Action::Remove(at, a), None));
            }
        }
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some((action, item)) = self.undone.pop() else { return false };
        match action {
            Action::Add => {
                if let Some(a) = item {
                    self.items.push(a);
                }
                self.done.push(Action::Add);
            }
            Action::Clear(all) => {
                self.items.clear();
                self.done.push(Action::Clear(all));
            }
            Action::Edit(i, other) => {
                if let Some(slot) = self.items.get_mut(i) {
                    let now = std::mem::replace(slot, other);
                    self.done.push(Action::Edit(i, now));
                }
            }
            Action::Remove(i, a) => {
                if i < self.items.len() {
                    self.items.remove(i);
                }
                self.done.push(Action::Remove(i, a));
            }
        }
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

fn number_outline(c: Pt, radius: f32, style: NumberStyle) -> Vec<Pt> {
    let kind = match style {
        NumberStyle::Disc | NumberStyle::Ring => ShapeKind::Ellipse,
        NumberStyle::Square | NumberStyle::Frame => ShapeKind::Rect,
    };
    shapes::outline_with(kind, (c.0 - radius, c.1 - radius), (c.0 + radius, c.1 + radius), 0.32)
}

/// Choose the higher-contrast ink by the fill's relative luminance in linear sRGB.
fn digit_color(fill: Rgb) -> Rgb {
    let linear = |channel: u32| {
        let v = (channel & 255) as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let l = 0.2126 * linear(fill >> 16) + 0.7152 * linear(fill >> 8) + 0.0722 * linear(fill);
    if (l + 0.05) / 0.05 > 1.05 / (l + 0.05) { 0 } else { 0xFFFFFF }
}

/// Draws one annotation into `s`; `origin` is the frame position of the top-left pixel of `s`.
pub fn draw(s: &mut Surface, a: &Annotation, origin: (i32, i32)) {
    let dash = (a.style == Style::Dashed).then_some((a.width * 3.0 + 3.0, a.width * 2.0 + 3.0));
    let closed = |s: &mut Surface, outline: &[Pt]| {
        if a.style == Style::Filled {
            raster::fill(s, outline, a.color);
        }
        raster::stroke(s, outline, true, a.width, a.color, dash);
    };
    match &a.kind {
        Kind::Shape(kind, p, q, corner) => {
            let outline = shapes::outline_with(*kind, local(*p, origin), local(*q, origin), *corner);
            closed(s, &outline);
        }
        Kind::Line { a: p, b: q, heads, bend, knots } if !knots.is_empty() => {
            let mut path = shift(&line_path(*p, *q, *bend, knots), origin);
            let mut tips = Vec::new();
            for _ in 0..*heads {
                let tip = *path.last().unwrap();
                let reach = (a.width * 3.5).max(12.0);
                let i = path.iter().rposition(|p| (p.0-tip.0).hypot(p.1-tip.1) >= reach * 1.7).unwrap_or(0);
                if let Some((triangle, end)) = shapes::arrow_head(tip, path[i], a.width) {
                    tips.push(triangle);
                    while path.len() > 1 && path.last().is_some_and(|p| (p.0-tip.0).hypot(p.1-tip.1) < (end.0-tip.0).hypot(end.1-tip.1)) {
                        path.pop();
                    }
                    path.push(end);
                }
                path.reverse();
            }
            raster::stroke(s, &path, false, a.width, a.color, dash);
            for tip in tips { raster::fill(s, &tip, a.color); }
        }
        Kind::Line { a: p, b: q, heads, bend, .. } => {
            let (mut p0, mut q0) = (local(*p, origin), local(*q, origin));
            // the heads point along the curve where it leaves the ends: towards the control point
            let ctrl = control(p0, q0, *bend);
            let mut head_polys = Vec::new();
            if *heads >= 1 {
                if let Some((poly, end)) = shapes::arrow_head(q0, ctrl, a.width) {
                    head_polys.push(poly);
                    q0 = end;
                }
            }
            if *heads >= 2 {
                if let Some((poly, end)) = shapes::arrow_head(p0, ctrl, a.width) {
                    head_polys.push(poly);
                    p0 = end;
                }
            }
            raster::stroke(s, &curve(p0, q0, *bend), false, a.width, a.color, dash);
            for poly in head_polys {
                raster::fill(s, &poly, a.color);
                raster::stroke(s, &poly, true, 1.0, a.color, None); // a hair of outline: no gap at the edge
            }
        }
        Kind::Pen(pts) => raster::stroke(s, &shift(pts, origin), false, a.width, a.color, dash),
        Kind::Freeform(pts) | Kind::Polygon(pts) => closed(s, &shift(pts, origin)),
        Kind::Marker(pts) => raster::stroke_alpha(s, &shift(pts, origin), false, a.width, a.color, None, 0.4),
        Kind::Text { at, mask, border, .. } => {
            let p = local(*at, origin);
            raster::blend_mask(s, p.0.round() as i32, p.1.round() as i32, mask, a.color);
            if *border {
                // a little room round the text: the mask already has a 2 px margin
                let (l, t, r, b) = (p.0 - 3.0, p.1 - 1.0, p.0 + mask.w as f32 + 3.0, p.1 + mask.h as f32 + 1.0);
                raster::stroke(s, &[(l, t), (r, t), (r, b), (l, b)], true, a.width, a.color, None);
            }
        }
        Kind::Number { at, radius, mask, style, .. } => {
            let c = local(*at, origin);
            let outline = number_outline(c, *radius, *style);
            let (width, ink) = if matches!(style, NumberStyle::Disc | NumberStyle::Square) {
                raster::fill(s, &outline, a.color);
                (1.0, digit_color(a.color))
            } else {
                ((radius * 0.14).max(1.5), a.color)
            };
            raster::stroke(s, &outline, true, width, a.color, None);
            raster::blend_mask(s, (c.0 - mask.w as f32 / 2.0).round() as i32, (c.1 - mask.h as f32 / 2.0).round() as i32, mask, ink);
        }
        Kind::Mosaic { a: p, b: q, block } => raster::pixelate(s, box_of(*p, *q, origin), *block),
        Kind::Focus { a: p, b: q } => raster::dim_outside(s, box_of(*p, *q, origin), 0.4),
        Kind::Magnifier { at, radius, zoom } => raster::magnify(s, local(*at, origin), *radius, *zoom),
        Kind::Erase(_) => {} // needs the picture underneath: see `render`
    }
}

const STEPS: usize = 24;

/// Split the widest span at its on-curve midpoint.
pub fn add_knot(a: Pt, b: Pt, bend: Pt, knots: &mut Vec<Pt>) {
    if knots.is_empty() {
        knots.push(((a.0 + b.0) * 0.5 + bend.0, (a.1 + b.1) * 0.5 + bend.1));
        return;
    }
    let path = line_path(a, b, bend, knots);
    let length = |s: &[Pt]| (s[0].0 - s[STEPS].0).hypot(s[0].1 - s[STEPS].1);
    if let Some((i, segment)) = path.windows(STEPS + 1).step_by(STEPS).enumerate()
        .max_by(|(_, l), (_, r)| length(l).total_cmp(&length(r))) {
        knots.insert(i, segment[STEPS / 2]);
    }
}

/// A Catmull-Rom spline passes through each editable point with a shared tangent.
pub fn line_path(a: Pt, b: Pt, bend: Pt, knots: &[Pt]) -> Vec<Pt> {
    if knots.is_empty() { return curve(a, b, bend); }
    let mut points = vec![a, a];
    points.extend_from_slice(knots);
    points.extend([b, b]);
    let mut path = vec![a];
    for s in points.windows(4) {
        for i in 1..=STEPS {
            let t = i as f32 / STEPS as f32;
            let u = 1.0 - t;
            let axis = |p: f32, q: f32, r: f32, s: f32| {
                u*u*(1.0+2.0*t)*q + t*t*(1.0+2.0*u)*r + 0.5*t*u*(u*(r-p)-t*(s-q))
            };
            path.push((axis(s[0].0,s[1].0,s[2].0,s[3].0), axis(s[0].1,s[1].1,s[2].1,s[3].1)));
        }
    }
    path
}

/// The control point of the quadratic curve from `p` to `q` whose middle is `bend` off the chord.
fn control(p: Pt, q: Pt, bend: Pt) -> Pt {
    ((p.0 + q.0) / 2.0 + 2.0 * bend.0, (p.1 + q.1) / 2.0 + 2.0 * bend.1)
}

/// The points of a line from `p` to `q`: two when straight, a smooth curve when bent.
pub fn curve(p: Pt, q: Pt, bend: Pt) -> Vec<Pt> {
    if bend == (0.0, 0.0) {
        return vec![p, q];
    }
    let c = control(p, q, bend);
    (0..=32)
        .map(|i| {
            let t = i as f32 / 32.0;
            let (u, w) = ((1.0 - t) * (1.0 - t), t * t);
            let m = 2.0 * t * (1.0 - t);
            (u * p.0 + m * c.0 + w * q.0, u * p.1 + m * c.1 + w * q.1)
        })
        .collect()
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
        Kind::Shape(_, p, q, _) | Kind::Mosaic { a: p, b: q, .. } | Kind::Focus { a: p, b: q } => shapes::bounds(*p, *q),
        Kind::Line { a: p, b: q, bend, knots, .. } => pts(&line_path(*p, *q, *bend, knots)),
        Kind::Pen(v) | Kind::Freeform(v) | Kind::Polygon(v) | Kind::Marker(v) | Kind::Erase(v) => pts(v),
        Kind::Text { at, mask, .. } => (at.0 - 3.0, at.1 - 1.0, at.0 + mask.w as f32 + 3.0, at.1 + mask.h as f32 + 1.0),
        Kind::Number { at, radius, .. } | Kind::Magnifier { at, radius, .. } => (at.0 - radius, at.1 - radius, at.0 + radius, at.1 + radius),
    }
}

/// A handle on a selected annotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grip {
    /// A side or a corner of the box: -1 the left/top side, 1 the right/bottom side, 0 neither.
    Edge(i8, i8),
    /// An end of a line (false: where it starts).
    End(bool),
    /// The dot that rounds the corners of a rectangle.
    Radius,
    /// The dot in the middle of a line that bends it.
    Bend,
    Knot(usize),
    /// The handle on a lens that changes its size.
    Lens,
}

/// Distance from `p` to the segment `a`-`b`.
fn seg_dist(p: Pt, a: Pt, b: Pt) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 < 1e-6 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) };
    ((p.0 - (a.0 + t * dx)).powi(2) + (p.1 - (a.1 + t * dy)).powi(2)).sqrt()
}

fn poly_dist(p: Pt, pts: &[Pt], closed: bool) -> f32 {
    if pts.len() == 1 {
        return ((p.0 - pts[0].0).powi(2) + (p.1 - pts[0].1).powi(2)).sqrt();
    }
    let mut best = f32::MAX;
    for w in pts.windows(2) {
        best = best.min(seg_dist(p, w[0], w[1]));
    }
    if closed && pts.len() > 2 {
        best = best.min(seg_dist(p, pts[pts.len() - 1], pts[0]));
    }
    best
}

fn inside_box(p: Pt, b: (f32, f32, f32, f32), pad: f32) -> bool {
    p.0 >= b.0 - pad && p.0 <= b.2 + pad && p.1 >= b.1 - pad && p.1 <= b.3 + pad
}

/// Is `p` on the annotation (within `tol` pixels)? Outlines and strokes count where they are drawn,
/// text, mosaics, filled shapes, numbers and lenses count all over. The eraser is never hit.
pub fn hit(a: &Annotation, p: Pt, tol: f32) -> bool {
    let reach = tol + a.width.max(1.0) / 2.0;
    let closed = |v: &[Pt]| (a.style == Style::Filled && raster::inside(v, p)) || poly_dist(p, v, true) <= reach;
    match &a.kind {
        Kind::Shape(kind, q, r, corner) => closed(&shapes::outline_with(*kind, *q, *r, *corner)),
        Kind::Line { a: q, b: r, bend, knots, .. } => poly_dist(p, &line_path(*q, *r, *bend, knots), false) <= reach,
        Kind::Pen(v) | Kind::Marker(v) => poly_dist(p, v, false) <= reach,
        Kind::Freeform(v) | Kind::Polygon(v) => closed(v),
        Kind::Text { .. } | Kind::Mosaic { .. } => inside_box(p, bbox(a), 2.0),
        Kind::Number { at, radius, style, .. } => {
            let outline = number_outline(*at, *radius, *style);
            raster::inside(&outline, p) || poly_dist(p, &outline, true) <= tol / 2.0
        }
        Kind::Magnifier { at, radius, .. } => ((p.0 - at.0).powi(2) + (p.1 - at.1).powi(2)).sqrt() <= radius + tol / 2.0,
        Kind::Focus { a: q, b: r } => {
            let (l, t, rt, b) = shapes::bounds(*q, *r);
            poly_dist(p, &[(l, t), (rt, t), (rt, b), (l, b)], true) <= tol
        }
        Kind::Erase(_) => false,
    }
}

/// Moves the annotation by (`dx`, `dy`).
pub fn translate(a: &mut Annotation, dx: f32, dy: f32) {
    map_points(a, &|p| (p.0 + dx, p.1 + dy));
}

fn map_points(a: &mut Annotation, f: &dyn Fn(Pt) -> Pt) {
    if let Kind::Line { knots, .. } = &mut a.kind {
        for p in knots { *p = f(*p); }
    }
    match &mut a.kind {
        Kind::Shape(_, p, q, _) | Kind::Mosaic { a: p, b: q, .. } | Kind::Focus { a: p, b: q } | Kind::Line { a: p, b: q, .. } => {
            *p = f(*p);
            *q = f(*q);
        }
        Kind::Pen(v) | Kind::Freeform(v) | Kind::Polygon(v) | Kind::Marker(v) | Kind::Erase(v) => v.iter_mut().for_each(|p| *p = f(*p)),
        Kind::Text { at, .. } | Kind::Number { at, .. } | Kind::Magnifier { at, .. } => *at = f(*at),
    }
}

/// Can the box of this annotation be dragged to another size? Text and numbers get their size from
/// the options, lines and lenses have handles of their own, the eraser is not edited.
pub fn resizable(a: &Annotation) -> bool {
    !matches!(a.kind, Kind::Text { .. } | Kind::Number { .. } | Kind::Erase(_) | Kind::Line { .. } | Kind::Magnifier { .. })
}

/// Leave room for resize handles at both ends. On tiny boxes the dot travels
/// horizontally outside the box, with enough travel for fine adjustments.
pub const EXTERNAL_RADIUS_BELOW: f32 = 36.0;

fn radius_track(side: f32) -> (f32, f32) {
    if side < EXTERNAL_RADIUS_BELOW { return (0.0, 20.0); }
    let inset = (side / 4.0).clamp(12.0, 16.0);
    (inset, (side / 2.0).min(side - 2.0 * inset))
}

/// The handles of a selected annotation and where they are.
pub fn grips(a: &Annotation) -> Vec<(Grip, Pt)> {
    let (l, t, r, b) = bbox(a);
    let (cx, cy) = ((l + r) / 2.0, (t + b) / 2.0);
    let mut v = Vec::new();
    match &a.kind {
        Kind::Line { a: p, b: q, bend, knots, .. } => {
            v.push((Grip::End(false), *p));
            v.push((Grip::End(true), *q));
            if knots.is_empty() {
                v.push((Grip::Bend, ((p.0 + q.0) / 2.0 + bend.0, (p.1 + q.1) / 2.0 + bend.1)));
            } else {
                v.extend(knots.iter().enumerate().map(|(i, &p)| (Grip::Knot(i), p)));
            }
        }
        Kind::Magnifier { at, radius, .. } => v.push((Grip::Lens, (at.0 + radius, at.1))),
        _ if resizable(a) => {
            for (sx, sy) in [(-1, -1), (1, -1), (1, 1), (-1, 1), (0, -1), (1, 0), (0, 1), (-1, 0)] {
                let x = match sx {
                    -1 => l,
                    1 => r,
                    _ => cx,
                };
                let y = match sy {
                    -1 => t,
                    1 => b,
                    _ => cy,
                };
                v.push((Grip::Edge(sx, sy), (x, y)));
            }
            if let Kind::Shape(ShapeKind::Rect, _, _, corner) = &a.kind {
                let side = (r - l).min(b - t);
                let (inset, travel) = radius_track(side);
                let offset = inset + travel * corner;
                let y = if side < EXTERNAL_RADIUS_BELOW { t - 18.0 } else { t + offset };
                v.push((Grip::Radius, (l + offset, y)));
            }
        }
        _ => {}
    }
    v
}

/// What `before` becomes when `grip` is dragged to `to`.
pub fn drag_grip(before: &Annotation, grip: Grip, to: Pt) -> Annotation {
    let mut a = before.clone();
    match grip {
        Grip::End(second) => {
            if let Kind::Line { a: p, b: q, .. } = &mut a.kind {
                if second {
                    *q = to;
                } else {
                    *p = to;
                }
            }
        }
        Grip::Knot(i) => {
            if let Kind::Line { knots, .. } = &mut a.kind {
                if let Some(p) = knots.get_mut(i) { *p = to; }
            }
        }
        Grip::Bend => {
            if let Kind::Line { a: p, b: q, bend, .. } = &mut a.kind {
                let b = (to.0 - (p.0 + q.0) / 2.0, to.1 - (p.1 + q.1) / 2.0);
                *bend = if b.0.abs() < 4.0 && b.1.abs() < 4.0 { (0.0, 0.0) } else { b }; // near the chord: straight again
            }
        }
        Grip::Lens => {
            if let Kind::Magnifier { at, radius, .. } = &mut a.kind {
                *radius = ((to.0 - at.0).powi(2) + (to.1 - at.1).powi(2)).sqrt().max(20.0);
            }
        }
        Grip::Radius => {
            let (l, t, r, b) = bbox(before);
            let side = (r - l).min(b - t);
            let (inset, travel) = radius_track(side);
            let offset = if side < EXTERNAL_RADIUS_BELOW { to.0 - l } else { (to.0 - l + to.1 - t) / 2.0 };
            let c = (((offset - inset) / travel).clamp(0.0, 1.0) * 100.0).round() / 100.0;
            if let Kind::Shape(_, _, _, corner) = &mut a.kind {
                *corner = if c < 0.03 { 0.0 } else { c };
            }
        }
        Grip::Edge(sx, sy) => {
            let (l, t, r, b) = bbox(before);
            let min = 4.0;
            let (mut nl, mut nt, mut nr, mut nb) = (l, t, r, b);
            match sx {
                -1 => nl = to.0.min(r - min),
                1 => nr = to.0.max(l + min),
                _ => {}
            }
            match sy {
                -1 => nt = to.1.min(b - min),
                1 => nb = to.1.max(t + min),
                _ => {}
            }
            let sw = if r - l > 1e-3 { (nr - nl) / (r - l) } else { 1.0 };
            let sh = if b - t > 1e-3 { (nb - nt) / (b - t) } else { 1.0 };
            map_points(&mut a, &|p| (nl + (p.0 - l) * sw, nt + (p.1 - t) * sh));
        }
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(color: Rgb) -> Annotation {
        Annotation { kind: Kind::Shape(ShapeKind::Rect, (10.0, 10.0), (30.0, 30.0), 0.0), color, width: 2.0, style: Style::Solid }
    }

    fn line(a: Pt, b: Pt) -> Annotation {
        Annotation { kind: Kind::Line { a, b, heads: 0, knots: Vec::new(), bend: (0.0, 0.0) }, color: 0, width: 2.0, style: Style::Solid }
    }

    fn colors(d: &Document) -> Vec<Rgb> {
        d.items().iter().map(|a| a.color).collect()
    }

    #[test]
    fn items_can_be_changed_and_deleted_with_a_step_each() {
        let mut d = Document::default();
        d.add(rect(1));
        d.add(rect(2));
        // changing item 0 is one undoable step, redo repeats it
        let before = d.items()[0].clone();
        let mut after = before.clone();
        after.color = 9;
        d.set_live(0, after);
        d.commit_edit(0, before);
        assert_eq!(colors(&d), vec![9, 2]);
        assert!(d.undo());
        assert_eq!(colors(&d), vec![1, 2]);
        assert!(d.redo());
        assert_eq!(colors(&d), vec![9, 2]);
        // deleting the first: undo puts it back where it was
        assert!(d.remove(0));
        assert_eq!(colors(&d), vec![2]);
        assert!(d.undo());
        assert_eq!(colors(&d), vec![9, 2]);
        assert!(d.redo());
        assert_eq!(colors(&d), vec![2]);
        // nothing changed: no step
        let same = d.items()[0].clone();
        let steps = d.done.len();
        d.commit_edit(0, same);
        assert_eq!(d.done.len(), steps);
    }

    #[test]
    fn a_rectangle_is_hit_on_its_outline_not_inside() {
        let r = rect(0); // (10,10)-(30,30), 2 px wide
        assert!(hit(&r, (20.0, 10.0), 4.0));
        assert!(hit(&r, (13.0, 10.0), 4.0));
        assert!(!hit(&r, (20.0, 20.0), 4.0));
        assert!(!hit(&r, (60.0, 60.0), 4.0));
        assert!(hit(&line((0.0, 0.0), (100.0, 0.0)), (50.0, 3.0), 4.0));
    }

    #[test]
    fn filled_shapes_are_hit_only_where_they_are_drawn() {
        let triangle = vec![(10.0, 10.0), (40.0, 10.0), (10.0, 40.0)];
        for kind in [
            Kind::Shape(ShapeKind::Ellipse, (10.0, 10.0), (40.0, 40.0), 0.0),
            Kind::Freeform(triangle.clone()),
            Kind::Polygon(triangle),
        ] {
            let mut a = Annotation { kind, ..rect(0) };
            for style in [Style::Solid, Style::Dashed, Style::Filled] {
                a.style = style;
                let buf = rendered(std::slice::from_ref(&a));
                assert_eq!(hit(&a, (20.0, 20.0), 0.0), style == Style::Filled);
                assert_eq!(px(&buf, 100, 20, 20), if style == Style::Filled { 0 } else { 255 });
                assert!(!hit(&a, (39.0, 39.0), 0.0));
                assert_eq!(px(&buf, 100, 39, 39), 255);
            }
        }
    }

    #[test]
    fn polygon_closes_with_a_straight_edge_and_style_changes_are_undoable() {
        let mut a = Annotation { kind: Kind::Polygon(vec![(5.0, 5.0), (35.0, 5.0), (5.0, 35.0)]), ..rect(0) };
        translate(&mut a, 5.0, 0.0);
        let mut a = drag_grip(&a, Grip::Edge(1, 0), (70.0, 20.0));
        assert_eq!(bbox(&a), (10.0, 5.0, 70.0, 35.0));
        assert!(hit(&a, (10.0, 20.0), 0.0));
        let mut d = Document::default();
        d.add(a.clone());
        assert_eq!(px(&rendered(d.items()), 100, 10, 20), 0);
        let before = a.clone();
        a.style = Style::Filled;
        d.set_live(0, a);
        d.commit_edit(0, before);
        assert_eq!(px(&rendered(d.items()), 100, 20, 20), 0);
        assert!(d.undo());
        assert_eq!(px(&rendered(d.items()), 100, 20, 20), 255);
        assert!(d.redo());
        assert_eq!(px(&rendered(d.items()), 100, 20, 20), 0);
    }

    #[test]
    fn a_dragged_edge_scales_the_shape_and_the_dot_rounds_the_corners() {
        let big = Annotation { kind: Kind::Shape(ShapeKind::Rect, (0.0, 0.0), (100.0, 80.0), 0.0), color: 0, width: 2.0, style: Style::Solid };
        let wider = drag_grip(&big, Grip::Edge(1, 0), (150.0, 40.0));
        assert_eq!(bbox(&wider), (0.0, 0.0, 150.0, 80.0));
        let moved = drag_grip(&big, Grip::Edge(-1, -1), (10.0, 20.0));
        assert_eq!(bbox(&moved), (10.0, 20.0, 100.0, 80.0));
        // the dot sits inside the top-left corner and follows the corner radius
        let dot = |a: &Annotation| grips(a).into_iter().find(|g| g.0 == Grip::Radius).unwrap().1;
        assert_eq!(dot(&big), (16.0, 16.0));
        let round = drag_grip(&big, Grip::Radius, (16.0 + 20.0, 16.0 + 20.0));
        let Kind::Shape(_, _, _, c) = round.kind else { panic!() };
        assert!((c - 0.5).abs() < 0.02, "20 of 40 px: {c}");
        // dragged back to the corner it is square again
        let Kind::Shape(_, _, _, c) = drag_grip(&round, Grip::Radius, (0.0, 0.0)).kind else { panic!() };
        assert_eq!(c, 0.0);
        for side in [4., 20., 35., 36., 40., 55., 56., 80.] {
            let small = Annotation { kind: Kind::Shape(ShapeKind::Rect, (50., 50.), (50.+side, 50.+side), 0.), ..rect(0) };
            let start = dot(&small);
            let end = dot(&drag_grip(&small, Grip::Radius, (200., 200.)));
            let half = drag_grip(&small, Grip::Radius, ((start.0+end.0)/2., (start.1+end.1)/2.));
            assert!(matches!(half.kind, Kind::Shape(_, _, _, c) if c == 0.5));
        }
    }

    #[test]
    fn a_line_bends_by_its_middle_dot_and_straightens_near_the_chord() {
        let l = line((0.0, 0.0), (100.0, 0.0));
        let bent = drag_grip(&l, Grip::Bend, (50.0, 30.0));
        let Kind::Line { bend, .. } = bent.kind else { panic!() };
        assert_eq!(bend, (0.0, 30.0));
        // the curve passes through the dot and the box grows to hold it
        let mid = curve((0.0, 0.0), (100.0, 0.0), bend)[16];
        assert!((mid.0 - 50.0).abs() < 0.01 && (mid.1 - 30.0).abs() < 0.01, "{mid:?}");
        assert!(bbox(&bent).3 >= 29.9);
        assert!(hit(&bent, (50.0, 30.0), 4.0) && !hit(&bent, (50.0, 0.0), 4.0));
        assert!(grips(&bent).iter().any(|g| g.0 == Grip::Bend && g.1 == (50.0, 30.0)));
        let Kind::Line { bend, .. } = drag_grip(&bent, Grip::Bend, (50.0, 2.0)).kind else { panic!() };
        assert_eq!(bend, (0.0, 0.0));
    }

    #[test]
    fn a_line_is_changed_by_its_ends_and_text_only_moves() {
        let l = line((0.0, 0.0), (50.0, 0.0));
        let l2 = drag_grip(&l, Grip::End(true), (50.0, 30.0));
        assert!(matches!(l2.kind, Kind::Line { b: (50.0, 30.0), a: (0.0, 0.0), .. }));
        let mut t = Annotation { kind: Kind::Text { at: (5.0, 5.0), text: "x".into(), mask: Mask { w: 4, h: 4, cov: vec![0; 16] }, border: false }, color: 0, width: 1.0, style: Style::Solid };
        assert!(grips(&t).is_empty());
        translate(&mut t, 10.0, 20.0);
        assert!(matches!(t.kind, Kind::Text { at: (15.0, 25.0), .. }));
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
        let a = Annotation { kind: Kind::Shape(ShapeKind::Rect, (110.0, 110.0), (130.0, 130.0), 0.0), color: 0xFF0000, width: 2.0, style: Style::Solid };
        let mut buf = vec![255u8; 40 * 40 * 4];
        draw(&mut Surface { data: &mut buf, w: 40, h: 40 }, &a, (100, 100));
        let i = (10 * 40 + 20) * 4; // (20, 10) in selection coordinates: on the top side
        assert_eq!((buf[i + 2], buf[i + 1], buf[i]), (255, 0, 0));
        let j = (20 * 40 + 20) * 4; // the middle of the rectangle stays empty
        assert_eq!(buf[j], 255);
    }

    #[test]
    fn an_arrow_has_a_head_at_its_tip_and_two_heads_when_asked() {
        let one = Annotation { kind: Kind::Line { a: (5.0, 20.0), b: (75.0, 20.0), heads: 1, knots: Vec::new(), bend: (0.0, 0.0) }, color: 0, width: 3.0, style: Style::Solid };
        let two = Annotation { kind: Kind::Line { a: (5.0, 20.0), b: (75.0, 20.0), heads: 2, knots: Vec::new(), bend: (0.0, 0.0) }, color: 0, width: 3.0, style: Style::Solid };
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
        a.style = Style::Dashed;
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
        Annotation { kind: Kind::Erase(pts), color: 0, width: diameter, style: Style::Solid }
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
        let mosaic = Annotation { kind: Kind::Mosaic { a: (0.0, 0.0), b: (100.0, 40.0), block: 20 }, color: 0, width: 1.0, style: Style::Solid };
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
        let plain = Annotation { kind: Kind::Text { at, text: String::new(), mask: mask.clone(), border: false }, color: 0, width: 2.0, style: Style::Solid };
        let boxed = Annotation { kind: Kind::Text { at, text: String::new(), mask, border: true }, color: 0, width: 2.0, style: Style::Solid };
        assert!(rendered(&[plain]).chunks(4).all(|p| p[0] == 255), "no border: the picture is untouched");
        let buf = rendered(&[boxed]);
        assert!(px(&buf, 100, 20, 11) < 100 || px(&buf, 100, 19, 11) < 100, "the left edge of the border");
        assert!(px(&buf, 100, 30, 11) < 100 || px(&buf, 100, 30, 12) < 100, "the top edge of the border");
        assert_eq!(px(&buf, 100, 30, 17), 255, "inside the border stays clear");
    }

    #[test]
    fn numbered_discs_count_and_draw_contrasting_digits() {
        let mut d = Document::default();
        assert_eq!(d.numbers(), 0);
        let mask = Mask { w: 4, h: 6, cov: vec![255; 24] };
        d.add(Annotation { kind: Kind::Number { at: (20.0, 20.0), n: 1, radius: 10.0, mask, style: NumberStyle::Disc }, color: 0x990000, width: 1.0, style: Style::Solid });
        assert_eq!(d.numbers(), 1);
        let mut buf = vec![255u8; 40 * 40 * 4];
        render(&mut Surface { data: &mut buf, w: 40, h: 40 }, d.items(), &[], (0, 0));
        let at = |x: usize, y: usize| (buf[(y * 40 + x) * 4 + 2], buf[(y * 40 + x) * 4 + 1], buf[(y * 40 + x) * 4]);
        assert_eq!(at(14, 20), (153, 0, 0));
        assert_eq!(at(20, 20), (255, 255, 255));
        assert_eq!(at(5, 5), (255, 255, 255));
        assert_eq!(digit_color(0xFFFF00), 0);
        assert_eq!(digit_color(0x0000FF), 0xFFFFFF);
        d.undo();
        assert_eq!(d.numbers(), 0);
    }

    #[test]
    fn number_styles_change_the_outline_fill_and_digit_together() {
        for style in [NumberStyle::Disc, NumberStyle::Ring, NumberStyle::Square, NumberStyle::Frame] {
            let mask = Mask { w: 4, h: 6, cov: vec![255; 24] };
            let a = Annotation { kind: Kind::Number { at: (20.0, 20.0), n: 1, radius: 10.0, mask, style }, ..rect(0) };
            let square = matches!(style, NumberStyle::Square | NumberStyle::Frame);
            let filled = matches!(style, NumberStyle::Disc | NumberStyle::Square);
            let buf = rendered(std::slice::from_ref(&a));
            assert!(hit(&a, (20.0, 20.0), 0.0));
            assert_eq!(hit(&a, (28.0, 28.0), 0.0), square);
            assert_eq!(px(&buf, 100, 20, 20), if filled { 255 } else { 0 });
            assert_eq!(px(&buf, 100, 14, 20), if filled { 0 } else { 255 });
            assert!(px(&buf, 100, 29, 20) < 128);
            assert_eq!(px(&buf, 100, 29, 26) < 128, square);
        }
    }

    #[test]
    fn local_tools_change_the_picture_under_them() {
        let grad: Vec<u8> = (0..30 * 30).flat_map(|i| [(i % 30 * 8) as u8, (i / 30 * 8) as u8, 0, 255]).collect();
        let mut buf = grad.clone();
        let mosaic = Annotation { kind: Kind::Mosaic { a: (10.0, 10.0), b: (20.0, 20.0), block: 5 }, color: 0, width: 1.0, style: Style::Solid };
        draw(&mut Surface { data: &mut buf, w: 30, h: 30 }, &mosaic, (0, 0));
        assert_ne!(buf, grad);
        assert_eq!(&buf[..10 * 4], &grad[..10 * 4], "the rest of the picture is untouched");
        let mut b2 = grad.clone();
        let focus = Annotation { kind: Kind::Focus { a: (10.0, 10.0), b: (20.0, 20.0) }, color: 0, width: 1.0, style: Style::Solid };
        draw(&mut Surface { data: &mut b2, w: 30, h: 30 }, &focus, (0, 0));
        let inside = (15 * 30 + 15) * 4;
        assert_eq!(&b2[inside..inside + 4], &grad[inside..inside + 4]);
        assert!(b2[(5 * 30 + 25) * 4 + 1] < grad[(5 * 30 + 25) * 4 + 1]);
    }
}
