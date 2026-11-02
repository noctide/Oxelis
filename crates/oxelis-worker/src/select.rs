//! Platform-independent logic for the region-selection overlay: everything that can be wrong
//! without a screen is here, so it can be unit-tested anywhere.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    /// Smallest rectangle containing both.
    pub fn union(&self, o: &Rect) -> Rect {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Rect { x, y, w: self.right().max(o.right()) - x, h: self.bottom().max(o.bottom()) - y }
    }
    pub fn inflate(&self, d: i32) -> Rect {
        Rect { x: self.x - d, y: self.y - d, w: self.w + 2 * d, h: self.h + 2 * d }
    }
}

/// Where to put a `w x h` panel beside `cursor`: among the four corners around the cursor and the
/// places just above or below each of the `avoid` rectangles (the toolbars), the nearest one that is
/// on the screen, covers none of `avoid` and does not cover the cursor. When none is free, the
/// one that covers the least. `gap` is the distance from the cursor.
pub fn place_beside(cursor: (i32, i32), w: i32, h: i32, gap: i32, screen: (i32, i32), avoid: &[Rect]) -> (i32, i32) {
    let overlap = |r: &Rect| -> i64 {
        avoid
            .iter()
            .map(|a| {
                let (x0, y0, x1, y1) = (r.x.max(a.x), r.y.max(a.y), r.right().min(a.right()), r.bottom().min(a.bottom()));
                if x1 > x0 && y1 > y0 { (x1 - x0) as i64 * (y1 - y0) as i64 } else { 0 }
            })
            .sum()
    };
    let (cx, cy) = cursor;
    let max_x = (screen.0 - w).max(0);
    let max_y = (screen.1 - h).max(0);
    let mut candidates = vec![(cx + gap, cy + gap), (cx - gap - w, cy + gap), (cx + gap, cy - gap - h), (cx - gap - w, cy - gap - h)];
    for a in avoid {
        // slid along the toolbar: just above it and just below it, to either side of the cursor
        for x in [cx + gap, cx - gap - w] {
            for y in [a.y - h - 4, a.bottom() + 4] {
                candidates.push((x.clamp(0, max_x), y));
            }
        }
    }
    let on_screen = |p: &(i32, i32)| p.0 >= 0 && p.1 >= 0 && p.0 + w <= screen.0 && p.1 + h <= screen.1;
    let rect = |p: &(i32, i32)| Rect { x: p.0, y: p.1, w, h };
    let covers_cursor = |p: &(i32, i32)| cx >= p.0 - 6 && cx <= p.0 + w + 6 && cy >= p.1 - 6 && cy <= p.1 + h + 6;
    let dist = |p: &(i32, i32)| {
        let (dx, dy) = ((p.0 + w / 2 - cx) as i64, (p.1 + h / 2 - cy) as i64);
        dx * dx + dy * dy
    };
    let usable = |p: &(i32, i32)| on_screen(p) && overlap(&rect(p)) == 0 && !covers_cursor(p);
    // the four plain corners first, in order of preference
    if let Some(p) = candidates[..4].iter().find(|p| usable(p)) {
        return *p;
    }
    // then the nearest place along a toolbar
    let mut free: Vec<(i64, usize, (i32, i32))> = candidates.iter().enumerate().skip(4).filter(|(_, p)| usable(p)).map(|(i, p)| (dist(p), i, *p)).collect();
    free.sort();
    if let Some((_, _, p)) = free.first() {
        return *p;
    }
    // none is free: clamp each to the screen and take the one that hides the least
    candidates.iter().map(|p| (p.0.clamp(0, max_x), p.1.clamp(0, max_y))).min_by_key(|p| overlap(&rect(p))).unwrap_or((0, 0))
}

/// Rectangle spanned by two corner points, whichever direction the user dragged.
pub fn normalize(a: (i32, i32), b: (i32, i32)) -> Rect {
    Rect { x: a.0.min(b.0), y: a.1.min(b.1), w: (a.0 - b.0).abs(), h: (a.1 - b.1).abs() }
}

/// Clips to the frame `[0,width) x [0,height)`. `None` if nothing is left.
pub fn clamp(r: Rect, width: i32, height: i32) -> Option<Rect> {
    let x0 = r.x.max(0);
    let y0 = r.y.max(0);
    let x1 = r.right().min(width);
    let y1 = r.bottom().min(height);
    (x1 > x0 && y1 > y0).then_some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

/// Halves the brightness of BGRA pixels in place and forces alpha opaque.
/// One shift-and-mask per pixel; ~2 M pixels take a couple of milliseconds.
pub fn dim_pixels(bgra: &mut [u8]) {
    for px in bgra.chunks_exact_mut(4) {
        let v = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
        let d = ((v >> 1) & 0x7F7F_7F7F) | 0xFF00_0000;
        px.copy_from_slice(&d.to_le_bytes());
    }
}

/// Copies `r` out of a BGRA buffer with `stride` bytes per row into a tightly packed buffer.
pub fn crop(bgra: &[u8], stride: usize, r: Rect) -> Vec<u8> {
    let row = r.w as usize * 4;
    let mut out = Vec::with_capacity(row * r.h as usize);
    for y in r.y..r.bottom() {
        let start = y as usize * stride + r.x as usize * 4;
        out.extend_from_slice(&bgra[start..start + row]);
    }
    out
}

/// Where to put a label of `lw x lh` next to the selection: above its top-left corner if there
/// is room, otherwise inside it; always kept on screen.
pub fn label_position(sel: Rect, lw: i32, lh: i32, width: i32, height: i32) -> (i32, i32) {
    let gap = 6;
    let y = if sel.y - lh - gap >= 0 { sel.y - lh - gap } else { sel.y + gap };
    let x = sel.x.min(width - lw).max(0);
    (x, y.min(height - lh).max(0))
}

/// Text of the selection label: its size, then the screen coordinates of its top-left and
/// bottom-right vertices (the right/bottom values are exclusive, i.e. `x + w`, `y + h`).
/// `origin` is the top-left of the captured frame on the virtual desktop; it can be negative
/// when a monitor sits left of or above the primary one.
pub fn label_text(sel: Rect, origin: (i32, i32)) -> String {
    format!(
        "{} × {}\n({}, {}) → ({}, {})",
        sel.w,
        sel.h,
        origin.0 + sel.x,
        origin.1 + sel.y,
        origin.0 + sel.right(),
        origin.1 + sel.bottom()
    )
}

/// Upper bounds for the size label, used to size repaint areas (the real label is smaller).
pub const LABEL_MAX_W: i32 = 360;
pub const LABEL_MAX_H: i32 = 80;

/// Everything that may have been painted for a selection: the border plus the size label, wherever
/// `label_position` can put it. Repainting the old and new `dirty_rect` on every move leaves no
/// stale pixels behind (a label wider than a narrow selection used to be left as a ghost).
pub fn dirty_rect(sel: Rect, width: i32) -> Rect {
    let body = sel.inflate(3);
    let x = sel.x.min(width - LABEL_MAX_W).max(0);
    let above = Rect { x, y: (sel.y - LABEL_MAX_H - 8).max(0), w: LABEL_MAX_W, h: LABEL_MAX_H + 8 };
    let inside = Rect { x, y: sel.y, w: LABEL_MAX_W, h: LABEL_MAX_H + 8 };
    body.union(&above).union(&inside)
}

/// Bounds of the small coordinate tag that follows the cursor (the real tag is smaller).
pub const TAG_MAX_W: i32 = 200;
pub const TAG_MAX_H: i32 = 40;
const TAG_OFFSET: i32 = 16;
/// Half-length of the short arms drawn at the cursor while a selection is being dragged.
pub const ARM: i32 = 14;

/// Top-left of the cursor's coordinate tag: down-right of the cursor, flipped to the other
/// side when it would leave the screen.
pub fn tag_position(cursor: (i32, i32), tw: i32, th: i32, width: i32, height: i32) -> (i32, i32) {
    let x = if cursor.0 + TAG_OFFSET + tw > width { cursor.0 - TAG_OFFSET - tw } else { cursor.0 + TAG_OFFSET };
    let y = if cursor.1 + TAG_OFFSET + th > height { cursor.1 - TAG_OFFSET - th } else { cursor.1 + TAG_OFFSET };
    (x.max(0), y.max(0))
}

/// Everything the full crosshair (two guide lines and the tag) can have painted for a cursor
/// position. Restoring the old set and drawing the new one on every move leaves nothing behind.
pub fn crosshair_dirty(cursor: (i32, i32), width: i32, height: i32) -> [Rect; 3] {
    let (cx, cy) = cursor;
    [
        Rect { x: cx - 2, y: 0, w: 5, h: height },
        Rect { x: 0, y: cy - 2, w: width, h: 5 },
        Rect {
            x: cx - TAG_OFFSET - TAG_MAX_W,
            y: cy - TAG_OFFSET - TAG_MAX_H,
            w: 2 * (TAG_OFFSET + TAG_MAX_W),
            h: 2 * (TAG_OFFSET + TAG_MAX_H),
        },
    ]
}

/// Area touched by the short arms drawn at the cursor during a drag.
pub fn arms_rect(cursor: (i32, i32)) -> Rect {
    Rect { x: cursor.0 - ARM - 2, y: cursor.1 - ARM - 2, w: 2 * (ARM + 2) + 1, h: 2 * (ARM + 2) + 1 }
}

/// Which corner of the screen a card of `w` x `h` goes to so that it covers as little of `avoid` as
/// possible: top right first, then top left, bottom right, bottom left. Covering nothing wins at once.
pub fn place_corner(w: i32, h: i32, screen: (i32, i32), margin: i32, avoid: &[Rect]) -> (i32, i32) {
    let (right, bottom) = ((screen.0 - w - margin).max(0), (screen.1 - h - margin).max(0));
    let corners = [(right, margin), (margin, margin), (right, bottom), (margin, bottom)];
    let covered = |(x, y): (i32, i32)| -> i64 {
        avoid
            .iter()
            .map(|a| {
                let (dx, dy) = ((x + w).min(a.right()) - x.max(a.x), (y + h).min(a.bottom()) - y.max(a.y));
                if dx > 0 && dy > 0 { dx as i64 * dy as i64 } else { 0 }
            })
            .sum()
    };
    corners.into_iter().min_by_key(|&c| covered(c)).unwrap_or((margin, margin))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picker_panel_goes_where_there_is_room_and_no_toolbar() {
        let screen = (1920, 1080);
        let bar = Rect { x: 100, y: 500, w: 600, h: 44 };
        // plain room: to the right and below
        assert_eq!(place_beside((1000, 300), 400, 200, 24, screen, &[bar]), (1024, 324));
        // near the right edge: to the left
        assert_eq!(place_beside((1800, 300), 400, 200, 24, screen, &[bar]), (1800 - 24 - 400, 324));
        // near the bottom: above
        assert_eq!(place_beside((1000, 1000), 400, 200, 24, screen, &[bar]), (1024, 1000 - 24 - 200));
        // the right-below spot would cover the toolbar: it takes another one
        let p = place_beside((250, 400), 400, 200, 24, screen, &[bar]);
        let r = Rect { x: p.0, y: p.1, w: 400, h: 200 };
        assert!(r.bottom() <= bar.y || r.y >= bar.bottom() || r.right() <= bar.x || r.x >= bar.right(), "{p:?} covers the bar");
        // close to the toolbar the panel slides along it instead of being covered by it
        let near = Rect { x: 100, y: 120, w: 600, h: 44 };
        let p = place_beside((300, 100), 400, 200, 24, screen, &[near]);
        let r = Rect { x: p.0, y: p.1, w: 400, h: 200 };
        let clear = r.bottom() <= near.y || r.y >= near.bottom() || r.right() <= near.x || r.x >= near.right();
        assert!(clear && !(300 >= r.x && 300 <= r.right() && 100 >= r.y && 100 <= r.bottom()), "{p:?}");
        // no free place at all: still on the screen
        let wide = Rect { x: 0, y: 0, w: 1920, h: 1080 };
        let p = place_beside((960, 540), 400, 200, 24, screen, &[wide]);
        assert!(p.0 >= 0 && p.1 >= 0 && p.0 + 400 <= 1920 && p.1 + 200 <= 1080);
    }

    #[test]
    fn normalize_handles_every_drag_direction() {
        let want = Rect { x: 10, y: 20, w: 30, h: 40 };
        assert_eq!(normalize((10, 20), (40, 60)), want);
        assert_eq!(normalize((40, 60), (10, 20)), want);
        assert_eq!(normalize((40, 20), (10, 60)), want);
        assert_eq!(normalize((10, 60), (40, 20)), want);
    }

    #[test]
    fn clamp_clips_to_the_frame() {
        let r = Rect { x: -10, y: -5, w: 50, h: 30 };
        assert_eq!(clamp(r, 100, 100), Some(Rect { x: 0, y: 0, w: 40, h: 25 }));
        let r = Rect { x: 90, y: 90, w: 50, h: 50 };
        assert_eq!(clamp(r, 100, 100), Some(Rect { x: 90, y: 90, w: 10, h: 10 }));
    }

    #[test]
    fn clamp_rejects_empty_and_outside() {
        assert_eq!(clamp(Rect { x: 0, y: 0, w: 0, h: 10 }, 100, 100), None);
        assert_eq!(clamp(Rect { x: 200, y: 0, w: 10, h: 10 }, 100, 100), None);
        assert_eq!(clamp(Rect { x: -20, y: 0, w: 10, h: 10 }, 100, 100), None);
    }

    #[test]
    fn union_and_inflate() {
        let a = Rect { x: 0, y: 0, w: 10, h: 10 };
        let b = Rect { x: 20, y: 5, w: 10, h: 10 };
        assert_eq!(a.union(&b), Rect { x: 0, y: 0, w: 30, h: 15 });
        assert_eq!(a.inflate(2), Rect { x: -2, y: -2, w: 14, h: 14 });
    }

    #[test]
    fn dim_halves_each_channel_and_keeps_alpha_opaque() {
        let mut px = vec![200, 100, 50, 0, 255, 255, 255, 7];
        dim_pixels(&mut px);
        assert_eq!(px, vec![100, 50, 25, 255, 127, 127, 127, 255]);
    }

    #[test]
    fn dim_does_not_bleed_between_channels() {
        // an odd value must not push its low bit into the neighbouring channel
        let mut px = vec![1, 3, 255, 255];
        dim_pixels(&mut px);
        assert_eq!(px, vec![0, 1, 127, 255]);
    }

    #[test]
    fn crop_extracts_rows_and_skips_stride_padding() {
        // 4x3 image, stride 20 (4 pixels + 4 padding bytes), pixel value = its index
        let (w, h, stride) = (4usize, 3usize, 20usize);
        let mut img = vec![0u8; stride * h];
        for y in 0..h {
            for x in 0..w {
                let i = y * stride + x * 4;
                img[i..i + 4].copy_from_slice(&[(y * 10 + x) as u8; 4]);
            }
        }
        let out = crop(&img, stride, Rect { x: 1, y: 1, w: 2, h: 2 });
        assert_eq!(out, vec![11, 11, 11, 11, 12, 12, 12, 12, 21, 21, 21, 21, 22, 22, 22, 22]);
    }

    #[test]
    fn label_goes_above_when_there_is_room() {
        let sel = Rect { x: 100, y: 100, w: 50, h: 50 };
        assert_eq!(label_position(sel, 80, 20, 1920, 1080), (100, 74));
    }

    #[test]
    fn label_goes_inside_at_the_top_edge_and_stays_on_screen() {
        let sel = Rect { x: 1900, y: 0, w: 20, h: 50 };
        let (x, y) = label_position(sel, 80, 20, 1920, 1080);
        assert_eq!((x, y), (1840, 6));
    }

    fn contains(outer: Rect, inner: Rect) -> bool {
        inner.x >= outer.x && inner.y >= outer.y && inner.right() <= outer.right() && inner.bottom() <= outer.bottom()
    }

    #[test]
    fn dirty_rect_always_covers_the_label_and_border() {
        let (w, h) = (1920, 1080);
        // sweep selections (tiny to large, everywhere including the edges) and label sizes
        for sx in [0, 1, 50, 900, 1700, 1850, 1915] {
            for sy in [0, 1, 20, 60, 500, 1000, 1075] {
                for sw in [4, 30, 75, 400] {
                    for sh in [4, 30, 179, 600] {
                        let sel = clamp(Rect { x: sx, y: sy, w: sw, h: sh }, w, h);
                        let Some(sel) = sel else { continue };
                        let dirty = dirty_rect(sel, w);
                        assert!(contains(dirty, sel.inflate(2)), "border {sel:?}");
                        for lw in [40, 100, 130, 260, LABEL_MAX_W] {
                            for lh in [16, 34, 58, LABEL_MAX_H] {
                                let (lx, ly) = label_position(sel, lw, lh, w, h);
                                let label = Rect { x: lx, y: ly, w: lw, h: lh };
                                assert!(contains(dirty, label), "label {label:?} outside {dirty:?} for {sel:?}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn dirty_rect_of_a_narrow_selection_reaches_past_its_right_edge() {
        // the ghost case: a 5 px wide selection still carries a ~130 px wide label
        let sel = Rect { x: 600, y: 300, w: 5, h: 5 };
        assert!(dirty_rect(sel, 1920).right() >= 600 + 130);
    }

    #[test]
    fn label_text_shows_size_and_both_screen_vertices() {
        let sel = Rect { x: 100, y: 200, w: 334, h: 702 };
        assert_eq!(label_text(sel, (0, 0)), "334 × 702\n(100, 200) → (434, 902)");
    }

    #[test]
    fn label_text_adds_a_negative_monitor_origin() {
        // a second monitor to the left of and above the primary one
        let sel = Rect { x: 50, y: 10, w: 20, h: 30 };
        assert_eq!(label_text(sel, (-1920, -200)), "20 × 30\n(-1870, -190) → (-1850, -160)");
    }

    #[test]
    fn the_widest_label_text_fits_the_repaint_bound() {
        // worst case: negative 5-digit coordinates on both vertices. Roughly 10 px per glyph
        // at the label font; the bound must leave room for it plus 20 px padding.
        let text = label_text(Rect { x: 0, y: 0, w: 15360, h: 8640 }, (-15360, -8640));
        let widest = text.lines().map(|l| l.chars().count()).max().unwrap() as i32;
        assert!(widest * 10 + 20 <= LABEL_MAX_W, "{widest} glyphs");
    }

    #[test]
    fn tag_sits_down_right_of_the_cursor_and_flips_at_the_edges() {
        assert_eq!(tag_position((100, 100), 80, 24, 1920, 1080), (116, 116));
        assert_eq!(tag_position((1900, 100), 80, 24, 1920, 1080), (1804, 116)); // flipped left
        assert_eq!(tag_position((100, 1070), 80, 24, 1920, 1080), (116, 1030)); // flipped up
        assert_eq!(tag_position((5, 5), 80, 24, 1920, 1080), (21, 21));
    }

    #[test]
    fn crosshair_dirty_covers_the_guide_lines_and_the_tag_everywhere() {
        let (w, h) = (1920, 1080);
        for cx in [0, 1, 16, 960, 1700, 1904, 1919] {
            for cy in [0, 1, 16, 540, 1000, 1064, 1079] {
                let zones = crosshair_dirty((cx, cy), w, h);
                let inside = |r: Rect| zones.iter().any(|z| contains(*z, r));
                assert!(inside(Rect { x: cx - 1, y: 0, w: 3, h }), "vertical line at {cx},{cy}");
                assert!(inside(Rect { x: 0, y: cy - 1, w, h: 3 }), "horizontal line at {cx},{cy}");
                for tw in [40, 100, TAG_MAX_W] {
                    for th in [16, 30, TAG_MAX_H] {
                        let (tx, ty) = tag_position((cx, cy), tw, th, w, h);
                        let tag = Rect { x: tx, y: ty, w: tw, h: th };
                        assert!(inside(tag), "tag {tag:?} for cursor {cx},{cy}");
                    }
                }
            }
        }
    }

    #[test]
    fn arms_rect_covers_the_short_arms_with_their_dark_band() {
        let r = arms_rect((500, 400));
        assert!(contains(r, Rect { x: 500 - ARM - 1, y: 400 - 1, w: 2 * ARM + 3, h: 3 }));
        assert!(contains(r, Rect { x: 500 - 1, y: 400 - ARM - 1, w: 3, h: 2 * ARM + 3 }));
    }

    #[test]
    fn a_card_takes_the_corner_that_hides_the_least() {
        let sel = Rect { x: 1200, y: 20, w: 600, h: 300 };
        assert_eq!(place_corner(500, 300, (1920, 1080), 16, &[]), (1404, 16));
        // the selection is in the top right corner: the card goes to the top left
        assert_eq!(place_corner(500, 300, (1920, 1080), 16, &[sel]), (16, 16));
        // everything is covered somewhere: the least bad corner, not a panic
        let all = [Rect { x: 0, y: 0, w: 1920, h: 1080 }];
        let _ = place_corner(500, 300, (1920, 1080), 16, &all);
    }
}
