//! The icon set: one family of line icons on a 24-unit grid, drawn with the same stroker that draws
//! the annotations (`raster`). Round caps and joins, one stroke weight, no bitmaps and no font, so
//! the whole set costs a few kilobytes of code and nothing in memory between paints.

use crate::raster::{self, Rgb, Surface};

const PI: f32 = std::f32::consts::PI;

/// A piece of an icon.
enum Part {
    /// An open or closed line.
    Line(Vec<(f32, f32)>, bool),
    /// A solid shape.
    Solid(Vec<(f32, f32)>),
    /// A closed shape that hides what is behind it (the front sheet of "copy").
    Cover(Vec<(f32, f32)>),
}
use Part::{Cover, Line, Solid};

fn arc(cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> Vec<(f32, f32)> {
    let n = (((a1 - a0).abs() / 15.0).ceil() as usize).max(2);
    (0..=n)
        .map(|i| {
            let a = (a0 + (a1 - a0) * i as f32 / n as f32) * PI / 180.0;
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

fn circle(cx: f32, cy: f32, r: f32) -> Vec<(f32, f32)> {
    let mut v = arc(cx, cy, r, 0.0, 360.0);
    v.pop();
    v
}

fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Vec<(f32, f32)> {
    let mut v = arc(x + w - r, y + r, r, -90.0, 0.0);
    v.extend(arc(x + w - r, y + h - r, r, 0.0, 90.0));
    v.extend(arc(x + r, y + h - r, r, 90.0, 180.0));
    v.extend(arc(x + r, y + r, r, 180.0, 270.0));
    v
}

fn flip(v: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    v.into_iter().map(|(x, y)| (24.0 - x, y)).collect()
}

fn star(cx: f32, cy: f32, ro: f32, ri: f32) -> Vec<(f32, f32)> {
    (0..10)
        .map(|i| {
            let a = (-90.0 + 36.0 * i as f32) * PI / 180.0;
            let r = if i % 2 == 0 { ro } else { ri };
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

fn head(tip: (f32, f32), from: (f32, f32), len: f32) -> Vec<(f32, f32)> {
    let a = (from.1 - tip.1).atan2(from.0 - tip.0);
    let w = 38.0 * PI / 180.0;
    vec![(tip.0 + len * (a + w).cos(), tip.1 + len * (a + w).sin()), tip, (tip.0 + len * (a - w).cos(), tip.1 + len * (a - w).sin())]
}

fn sq(x: f32, y: f32, s: f32) -> Vec<(f32, f32)> {
    vec![(x, y), (x + s, y), (x + s, y + s), (x, y + s)]
}

/// The parts of the icon `id`, or None for an id without one.
fn parts(id: &str) -> Option<Vec<Part>> {
    let p = match id {
        "move" => vec![
            Line(vec![(3.,12.), (21.,12.)], false), Line(vec![(12.,3.), (12.,21.)], false),
            Line(vec![(6.,9.), (3.,12.), (6.,15.)], false), Line(vec![(18.,9.), (21.,12.), (18.,15.)], false),
            Line(vec![(9.,6.), (12.,3.), (15.,6.)], false), Line(vec![(9.,18.), (12.,21.), (15.,18.)], false),
        ],
        "shape" => vec![Line(rrect(3.5, 5.5, 11.0, 11.0, 1.5), true), Line(circle(15.0, 14.5, 5.5), true)],
        "text" => vec![
            Line(vec![(4.5, 7.5), (4.5, 4.75), (19.5, 4.75), (19.5, 7.5)], false),
            Line(vec![(12.0, 4.75), (12.0, 19.75)], false),
        ],
        "number" | "number:disc" | "number:ring" | "number:square" | "number:frame" => {
            let frame = if matches!(id, "number:square" | "number:frame") { rrect(3.5, 3.5, 17.0, 17.0, 3.5) } else { circle(12.0, 12.0, 8.5) };
            let one = vec![(8.9, 10.0), (12.0, 7.3), (13.7, 7.3), (13.7, 16.8), (11.5, 16.8), (11.5, 10.3), (10.1, 11.5)];
            if matches!(id, "number:disc" | "number:square") {
                vec![Solid(frame), Cover(one)]
            } else {
                vec![Line(frame, true), Solid(one)]
            }
        }
        "line" | "line:plain" => vec![Line(vec![(5.0, 19.0), (19.0, 5.0)], false), Solid(circle(5.0, 19.0, 1.7)), Solid(circle(19.0, 5.0, 1.7))],
        "line:arrow" => vec![Line(vec![(5.0, 19.0), (19.0, 5.0)], false), Line(head((19.0, 5.0), (5.0, 19.0), 7.0), false)],
        "bend" => vec![Line(arc(12.0, 16.0, 8.5, 180.0, 360.0), false), Solid(circle(12.0, 7.5, 2.6))],
        "line:s" => vec![Line((0..=32).map(|i| {
            let t = i as f32 / 32.0;
            (3.0 + 18.0*t, 12.0 - 6.0*(2.0*PI*t).sin())
        }).collect(), false)],
        "line:add" | "line:remove" => {
            let mut parts = vec![Line(circle(12.0, 12.0, 9.0), true), Line(vec![(8.0,12.0),(16.0,12.0)], false)];
            if id == "line:add" { parts.push(Line(vec![(12.0,8.0),(12.0,16.0)], false)); }
            parts
        }
        "line:double" => vec![
            Line(vec![(5.0, 19.0), (19.0, 5.0)], false),
            Line(head((19.0, 5.0), (5.0, 19.0), 6.5), false),
            Line(head((5.0, 19.0), (19.0, 5.0), 6.5), false),
        ],
        "pen" => vec![Line(vec![(4.0, 20.0), (5.2, 15.2), (15.5, 4.9), (19.1, 8.5), (8.8, 18.8)], true), Line(vec![(13.2, 7.2), (16.8, 10.8)], false)],
        "eraser" => vec![
            Line(vec![(4.0, 15.0), (14.0, 5.0), (20.0, 11.0), (10.0, 21.0)], true),
            Line(vec![(9.0, 10.0), (15.0, 16.0)], false),
        ],
        "undo" => {
            let mut path = vec![(5.0, 9.5), (13.5, 9.5)];
            path.extend(arc(13.5, 14.0, 4.5, -90.0, 90.0));
            path.push((8.0, 18.5));
            vec![Line(path, false), Line(vec![(8.5, 5.0), (4.5, 9.5), (8.5, 14.0)], false)]
        }
        "redo" => {
            let mut path = vec![(5.0, 9.5), (13.5, 9.5)];
            path.extend(arc(13.5, 14.0, 4.5, -90.0, 90.0));
            path.push((8.0, 18.5));
            vec![Line(flip(path), false), Line(flip(vec![(8.5, 5.0), (4.5, 9.5), (8.5, 14.0)]), false)]
        }
        "clear" => vec![
            Line(vec![(4.5, 7.0), (19.5, 7.0)], false),
            Line(vec![(9.5, 7.0), (9.5, 4.5), (14.5, 4.5), (14.5, 7.0)], false),
            Line(vec![(6.5, 7.0), (7.6, 20.0), (16.4, 20.0), (17.5, 7.0)], false),
            Line(vec![(10.3, 10.5), (10.3, 16.5)], false),
            Line(vec![(13.7, 10.5), (13.7, 16.5)], false),
        ],
        "local" | "local:mosaic" => vec![
            Solid(sq(4.0, 4.0, 5.3)),
            Solid(sq(14.7, 4.0, 5.3)),
            Solid(sq(9.35, 9.35, 5.3)),
            Solid(sq(4.0, 14.7, 5.3)),
            Solid(sq(14.7, 14.7, 5.3)),
            Line(rrect(4.0, 4.0, 16.0, 16.0, 1.0), true),
        ],
        "local:lens" => vec![Line(circle(10.5, 10.5, 6.0), true), Line(vec![(15.0, 15.0), (20.0, 20.0)], false), Line(vec![(8.0, 10.5), (13.0, 10.5)], false), Line(vec![(10.5, 8.0), (10.5, 13.0)], false)],
        "local:focus" => vec![Line(rrect(3.5, 3.5, 17.0, 17.0, 1.5), true), Solid(rrect(8.0, 8.0, 8.0, 8.0, 1.0))],
        "local:marker" => vec![Line(vec![(14.5, 3.5), (20.5, 9.5), (12.0, 17.0), (6.0, 11.0)], true), Line(vec![(9.0, 14.0), (13.0, 10.0)], false), Solid(vec![(3.5, 19.0), (20.5, 19.0), (20.5, 21.4), (3.5, 21.4)])],
        "pick" => {
            let mut bulb = arc(17.8, 6.2, 3.2, 225.0, 405.0);
            bulb.extend([(16.3, 12.3), (11.7, 7.7)]);
            vec![
                Solid(bulb),
                Line(vec![(10.0, 6.0), (18.0, 14.0)], false),
                Line(vec![(12.2, 8.2), (5.0, 15.4), (5.0, 17.0), (3.5, 20.5), (7.0, 19.0), (8.6, 19.0), (15.8, 11.8)], false),
            ]
        }
        "ocr" => vec![
            Line(vec![(4.0, 9.0), (4.0, 4.0), (9.0, 4.0)], false),
            Line(vec![(15.0, 4.0), (20.0, 4.0), (20.0, 9.0)], false),
            Line(vec![(20.0, 15.0), (20.0, 20.0), (15.0, 20.0)], false),
            Line(vec![(9.0, 20.0), (4.0, 20.0), (4.0, 15.0)], false),
            Line(vec![(8.0, 10.0), (16.0, 10.0)], false),
            Line(vec![(8.0, 14.0), (13.5, 14.0)], false),
        ],
        "help" => {
            let mut q = arc(12.0, 9.8, 2.7, 180.0, 430.0);
            q.extend([(12.0, 13.2), (12.0, 14.4)]);
            vec![Line(circle(12.0, 12.0, 9.0), true), Line(q, false), Solid(circle(12.0, 17.3, 1.1))]
        }
        "rotate" => vec![
            Line(arc(12.0, 12.0, 8.5, -30.0, 305.0), false),
            Line(vec![(12.0, 5.0), (17.0, 5.0), (17.0, 1.5)], false),
        ],
        "pin" => vec![
            Line(vec![(6.5, 3.5), (17.5, 3.5)], false),
            Line(vec![(8.5, 3.5), (8.5, 10.0), (5.0, 13.5), (5.0, 14.5), (19.0, 14.5), (19.0, 13.5), (15.5, 10.0), (15.5, 3.5)], false),
            Line(vec![(12.0, 14.5), (12.0, 21.0)], false),
        ],
        "copy" => vec![Line(rrect(4.0, 4.0, 11.0, 11.0, 2.0), true), Cover(rrect(9.0, 9.0, 11.0, 11.0, 2.0)), Line(rrect(9.0, 9.0, 11.0, 11.0, 2.0), true)],
        "save" => vec![
            Line(vec![(4.0, 14.5), (4.0, 20.0), (20.0, 20.0), (20.0, 14.5)], false),
            Line(vec![(12.0, 4.0), (12.0, 15.0)], false),
            Line(vec![(7.5, 10.5), (12.0, 15.0), (16.5, 10.5)], false),
        ],
        "cancel" => vec![Line(vec![(6.0, 6.0), (18.0, 18.0)], false), Line(vec![(18.0, 6.0), (6.0, 18.0)], false)],
        "shape:rect" => vec![Line(rrect(4.0, 6.0, 16.0, 12.0, 1.2), true)],
        "shape:ellipse" => {
            let v: Vec<(f32, f32)> = (0..36).map(|i| (12.0 + 8.5 * (i as f32 * 10.0 * PI / 180.0).cos(), 12.0 + 6.0 * (i as f32 * 10.0 * PI / 180.0).sin())).collect();
            vec![Line(v, true)]
        }
        "shape:triangle" => vec![Line(vec![(12.0, 4.5), (20.0, 19.0), (4.0, 19.0)], true)],
        "shape:star" => vec![Line(star(12.0, 12.8, 9.0, 4.0), true)],
        "shape:polygon" => {
            let vertices = [(4.0, 9.0), (14.0, 4.0), (20.0, 12.0), (15.0, 20.0), (6.0, 18.0)];
            let mut parts = vec![Line(vertices.to_vec(), true)];
            parts.extend(vertices.map(|(x, y)| Solid(circle(x, y, 1.9))));
            parts
        }
        "shape:free" => vec![Line((0..=24).map(|i| (4.0 + i as f32 * 16.0 / 24.0, 12.0 + 4.5 * (i as f32 * PI / 6.0).sin())).collect(), false)],
        "style:outline" => vec![Line(rrect(4.0, 4.0, 16.0, 16.0, 1.2), true)],
        "style:dashed" => {
            // Offset the start so each corner sits in the middle of a dash.
            let outline = [(10.0, 4.0), (20.0, 4.0), (20.0, 20.0), (4.0, 20.0), (4.0, 4.0)];
            raster::dashes(&outline, true, 4.0, 4.0).into_iter().map(|v| Line(v, false)).collect()
        }
        "style:fill" => vec![Solid(rrect(3.5, 3.5, 17.0, 17.0, 1.5))],
        "border" => vec![Line(rrect(3.0, 6.0, 18.0, 12.0, 1.5), true), Line(vec![(9.0, 10.0), (15.0, 10.0)], false), Line(vec![(12.0, 10.0), (12.0, 15.0)], false)],
        "dash" => vec![Line(vec![(4.0, 12.0), (20.0, 12.0)], false)],
        "dash:dashed" => vec![Line(vec![(3.5, 12.0), (7.5, 12.0)], false), Line(vec![(10.0, 12.0), (14.0, 12.0)], false), Line(vec![(16.5, 12.0), (20.5, 12.0)], false)],
        _ => return None,
    };
    Some(p)
}

#[cfg(test)]
/// True when there is an icon for `id`.
pub fn has(id: &str) -> bool {
    parts(id).is_some()
}

/// The icon `id` as a `size` x `size` BGRA picture on a `bg` background, in colour `fg`. The stroke
/// is 1.25 pixels at the toolbar size, with rounded caps and joins.
pub fn render(id: &str, size: i32, fg: Rgb, bg: Rgb) -> Option<Vec<u8>> {
    let parts = parts(id)?;
    let n = size.max(8);
    // four times the size, then averaged down: the icons stay crisp and the corners round
    let big = n * 4;
    let mut hi = vec![0u8; (big * big * 4) as usize];
    for px in hi.chunks_exact_mut(4) {
        px.copy_from_slice(&[(bg & 0xFF) as u8, ((bg >> 8) & 0xFF) as u8, ((bg >> 16) & 0xFF) as u8, 255]);
    }
    let k = big as f32 / 24.0;
    let scale = |v: &[(f32, f32)]| v.iter().map(|&(x, y)| (x * k, y * k)).collect::<Vec<_>>();
    let weight = (1.25 * big as f32 / crate::chrome::ICON_PX as f32).max(4.0);
    {
        let mut s = Surface { data: &mut hi, w: big, h: big };
        for part in &parts {
            match part {
                Line(v, closed) => raster::stroke(&mut s, &scale(v), *closed, weight, fg, None),
                Solid(v) => raster::fill(&mut s, &scale(v), fg),
                Cover(v) => raster::fill(&mut s, &scale(v), bg),
            }
        }
    }
    let mut out = vec![255u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            for c in 0..3 {
                let mut sum = 0u32;
                for dy in 0..4 {
                    for dx in 0..4 {
                        sum += hi[(((y * 4 + dy) * big + x * 4 + dx) * 4 + c) as usize] as u32;
                    }
                }
                out[((y * n + x) * 4 + c) as usize] = (sum / 16) as u8;
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::chrome::ICON_PX as SIZE;
    const ALL: &[&str] = &[
        "shape", "text", "number", "line", "pen", "eraser", "undo", "redo", "clear", "local", "pick", "ocr", "help", "rotate", "pin", "copy", "save", "cancel", "shape:rect",
        "shape:ellipse", "shape:triangle", "shape:star", "shape:polygon", "shape:free", "line:plain", "line:arrow", "line:double", "border", "dash", "dash:dashed",
        "style:outline", "style:dashed", "style:fill", "number:disc", "number:ring", "number:square", "number:frame",
        "local:mosaic", "local:lens", "local:focus", "local:marker",
    ];

    #[test]
    fn every_toolbar_button_has_an_icon_and_it_is_not_empty() {
        for id in crate::toolbar::items().iter().map(|i| i.id).chain(ALL.iter().copied()) {
            let px = render(id, SIZE, 0xFFFFFF, 0x000000).unwrap_or_else(|| panic!("no icon for {id}"));
            let lit = px.chunks_exact(4).filter(|p| p[0] > 40).count();
            assert!(lit > 12, "{id} draws almost nothing ({lit} px)");
        }
        for tool in ["shape", "line", "text", "number", "eraser", "local", "pick"] {
            for sub in ["rect", "focus", "marker"] {
                for it in crate::toolbar::options(tool, sub) {
                    if it.glyph.is_empty() {
                        continue;
                    }
                    assert!(has(it.id), "option {} has no icon", it.id);
                }
            }
        }
    }

    /// Writes a contact sheet of all icons (OXELIS_ICON_SHEET=path.png), to look at them.
    #[test]
    fn contact_sheet() {
        let Ok(path) = std::env::var("OXELIS_ICON_SHEET") else { return };
        let (cell, cols) = (96, 9);
        let rows = (ALL.len() as i32 + cols - 1) / cols;
        let (w, h) = (cell * cols, cell * rows);
        let mut sheet = vec![255u8; (w * h * 4) as usize];
        for (i, id) in ALL.iter().enumerate() {
            let (cx, cy) = ((i as i32 % cols) * cell, (i as i32 / cols) * cell);
            let icon = render(id, 80, 0xE8ECF2, 0x1C2229).unwrap();
            for y in 0..cell {
                for x in 0..cell {
                    let o = (((cy + y) * w + cx + x) * 4) as usize;
                    let (ix, iy) = (x - 8, y - 8);
                    let px: [u8; 4] = if (0..80).contains(&ix) && (0..80).contains(&iy) {
                        let s = ((iy * 80 + ix) * 4) as usize;
                        [icon[s], icon[s + 1], icon[s + 2], 255]
                    } else {
                        [0x29, 0x22, 0x1C, 255]
                    };
                    sheet[o..o + 4].copy_from_slice(&px);
                }
            }
        }
        std::fs::write(path, crate::png::encode_bgra(w as u32, h as u32, &sheet)).unwrap();
    }

    /// The toolbar as it will look (OXELIS_BAR_PREVIEW=path.png): ink and graphite, cut corners.
    #[test]
    fn toolbar_preview() {
        let Ok(path) = std::env::var("OXELIS_BAR_PREVIEW") else { return };
        use crate::chrome::{cut_outline, DARK, GRAPHITE};
        use crate::toolbar::{items, layout};
        let it = items();
        let (rects, bw, bh) = layout(&it);
        let (w, h) = (bw + 24, 2 * (bh + 24));
        let mut img = vec![0u8; (w * h * 4) as usize];
        let px = |c: u32| [(c & 0xFF) as u8, ((c >> 8) & 0xFF) as u8, ((c >> 16) & 0xFF) as u8, 255];
        let fill = |img: &mut Vec<u8>, x0: i32, y0: i32, x1: i32, y1: i32, c: u32| {
            for y in y0..y1 {
                for x in x0..x1 {
                    let o = ((y * w + x) * 4) as usize;
                    img[o..o + 4].copy_from_slice(&px(c));
                }
            }
        };
        for (row, (pal, ground)) in [(DARK, 0x2B3340u32), (GRAPHITE, 0xB9C2CE)].into_iter().enumerate() {
            let oy = row as i32 * (bh + 24);
            fill(&mut img, 0, oy, w, oy + bh + 24, ground);
            let (ox, oy) = (12, oy + 12);
            let outline: Vec<(f32, f32)> = cut_outline(ox, oy, ox + bw, oy + bh, crate::chrome::CUT).iter().map(|&(x, y)| (x as f32, y as f32)).collect();
            {
                let mut s = crate::raster::Surface { data: &mut img, w, h };
                crate::raster::fill(&mut s, &outline, pal.bg);
                crate::raster::stroke(&mut s, &outline, true, 1.0, pal.line, None);
            }
            for (i, (item, r)) in it.iter().zip(&rects).enumerate() {
                let (fg, bg) = if item.primary || item.id == "shape" { (pal.on_active, pal.active) } else if i == 2 { (pal.text, pal.hover) } else if item.id == "undo" { (pal.dim, pal.bg) } else { (pal.text, pal.bg) };
                fill(&mut img, ox + r.x, oy + r.y, ox + r.right(), oy + r.bottom(), bg);
                let icon = render(item.id, SIZE, fg, bg).unwrap();
                for y in 0..SIZE {
                    for x in 0..SIZE {
                        let (qx, qy) = (ox + r.x + (r.w - SIZE) / 2 + x, oy + r.y + (r.h - SIZE) / 2 + y);
                        let (o, s2) = (((qy * w + qx) * 4) as usize, ((y * SIZE + x) * 4) as usize);
                        img[o..o + 4].copy_from_slice(&icon[s2..s2 + 4]);
                    }
                }
            }
        }
        std::fs::write(path, crate::png::encode_bgra(w as u32, h as u32, &img)).unwrap();
    }
}
