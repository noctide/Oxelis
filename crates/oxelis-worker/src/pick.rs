//! The colour picker (docs/design.md 17): reading a pixel of the frozen picture, the formats it is
//! copied in, and the magnifying loupe next to the cursor. Pure.

use crate::picker;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Hex,
    Rgb,
    Hsl,
    Hsv,
    /// Printing colours: cyan, magenta, yellow, key (black).
    Cmyk,
    /// Red, green and blue as 0..1 numbers, as shaders and graphics code want them.
    Unit,
}

impl Format {
    /// All formats, in the order of the panel (keys 1 to 6 copy the one at that place).
    pub const ALL: [Format; 6] = [Format::Hex, Format::Rgb, Format::Hsl, Format::Hsv, Format::Cmyk, Format::Unit];

    /// Shift switches to the next format.
    pub fn next(self) -> Format {
        let i = Format::ALL.iter().position(|f| *f == self).unwrap_or(0);
        Format::ALL[(i + 1) % Format::ALL.len()]
    }

    /// The short name shown in front of the value.
    pub fn label(self) -> &'static str {
        match self {
            Format::Hex => "HEX",
            Format::Rgb => "RGB",
            Format::Hsl => "HSL",
            Format::Hsv => "HSV",
            Format::Cmyk => "CMYK",
            Format::Unit => "0–1",
        }
    }
}

fn hsl(rgb: u32) -> (f32, f32, f32) {
    let (r, g, b) = (((rgb >> 16) & 0xFF) as f32 / 255.0, ((rgb >> 8) & 0xFF) as f32 / 255.0, (rgb & 0xFF) as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    let s = if d <= f32::EPSILON { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    (picker::rgb_to_hsv(rgb).0, s, l)
}

/// `rgb` (0xRRGGBB) as text in `format`.
pub fn format(rgb: u32, f: Format) -> String {
    let (r, g, b) = ((rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF);
    match f {
        Format::Hex => format!("#{r:02X}{g:02X}{b:02X}"),
        Format::Rgb => format!("rgb({r}, {g}, {b})"),
        Format::Hsl => {
            let (h, s, l) = hsl(rgb);
            format!("hsl({}, {}%, {}%)", h.round() as i32 % 360, (s * 100.0).round() as i32, (l * 100.0).round() as i32)
        }
        Format::Hsv => {
            let (h, s, v) = picker::rgb_to_hsv(rgb);
            format!("hsv({}, {}%, {}%)", h.round() as i32 % 360, (s * 100.0).round() as i32, (v * 100.0).round() as i32)
        }
        Format::Cmyk => {
            let (rf, gf, bf) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
            let k = 1.0 - rf.max(gf).max(bf);
            let part = |c: f32| if k >= 1.0 { 0 } else { (((1.0 - c - k) / (1.0 - k)) * 100.0).round() as i32 };
            format!("cmyk({}%, {}%, {}%, {}%)", part(rf), part(gf), part(bf), (k * 100.0).round() as i32)
        }
        Format::Unit => format!("{:.3}, {:.3}, {:.3}", r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0),
    }
}

/// How many pixels around the point are averaged: antialiased edges and gradients need more than one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    One,
    Avg3,
    Avg5,
}

impl Sample {
    pub fn next(self) -> Sample {
        match self {
            Sample::One => Sample::Avg3,
            Sample::Avg3 => Sample::Avg5,
            Sample::Avg5 => Sample::One,
        }
    }

    fn radius(self) -> i32 {
        match self {
            Sample::One => 0,
            Sample::Avg3 => 1,
            Sample::Avg5 => 2,
        }
    }
}

/// The colour at (x, y) of a BGRA picture `w x h`, averaged over the sample area (clipped at the edges).
pub fn sample(bgra: &[u8], w: i32, h: i32, x: i32, y: i32, mode: Sample) -> u32 {
    let r = mode.radius();
    let (mut sum, mut n) = ([0u32; 3], 0u32);
    for yy in (y - r).max(0)..=(y + r).min(h - 1) {
        for xx in (x - r).max(0)..=(x + r).min(w - 1) {
            let i = (yy as usize * w as usize + xx as usize) * 4;
            sum[0] += bgra[i + 2] as u32;
            sum[1] += bgra[i + 1] as u32;
            sum[2] += bgra[i] as u32;
            n += 1;
        }
    }
    if n == 0 {
        return 0;
    }
    ((sum[0] / n) << 16) | ((sum[1] / n) << 8) | (sum[2] / n)
}

/// The loupe: `cells x cells` pixels around (cx, cy), each blown up to `cell_px` square, with grid
/// lines between them and a frame round the middle one. BGRA, top-down, `cells * cell_px` square.
pub fn loupe(bgra: &[u8], w: i32, h: i32, cx: i32, cy: i32, cells: i32, cell_px: i32) -> Vec<u8> {
    let side = cells * cell_px;
    let mut out = vec![0u8; (side * side * 4) as usize];
    let half = cells / 2;
    for py in 0..side {
        for px in 0..side {
            let (gx, gy) = (cx - half + px / cell_px, cy - half + py / cell_px);
            let o = ((py * side + px) * 4) as usize;
            let line = px % cell_px == 0 || py % cell_px == 0;
            let centre = (px / cell_px == half && py / cell_px == half) && (px % cell_px == 0 || py % cell_px == 0 || px % cell_px == cell_px - 1 || py % cell_px == cell_px - 1);
            if gx < 0 || gy < 0 || gx >= w || gy >= h {
                out[o..o + 4].copy_from_slice(&[0x30, 0x30, 0x30, 255]); // outside the picture
            } else {
                let i = (gy as usize * w as usize + gx as usize) * 4;
                out[o..o + 4].copy_from_slice(&[bgra[i], bgra[i + 1], bgra[i + 2], 255]);
            }
            if centre {
                out[o..o + 4].copy_from_slice(&[255, 255, 255, 255]);
            } else if line {
                // a grid line: the pixel, a little darker
                for c in 0..3 {
                    out[o + c] = (out[o + c] as u32 * 3 / 4) as u8;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_formats_cover_print_and_code() {
        assert_eq!(format(0xFF8000, Format::Cmyk), "cmyk(0%, 50%, 100%, 0%)");
        assert_eq!(format(0x000000, Format::Cmyk), "cmyk(0%, 0%, 0%, 100%)");
        assert_eq!(format(0xFFFFFF, Format::Cmyk), "cmyk(0%, 0%, 0%, 0%)");
        assert_eq!(format(0xFF8000, Format::Unit), "1.000, 0.502, 0.000");
        // Shift goes through all of them and comes back
        let mut f = Format::Hex;
        let mut seen = Vec::new();
        for _ in 0..6 {
            seen.push(f);
            f = f.next();
        }
        assert_eq!(seen, Format::ALL);
        assert_eq!(f, Format::Hex);
        assert!(Format::ALL.iter().all(|f| !f.label().is_empty()));
    }

    #[test]
    fn colours_are_written_in_the_four_formats() {
        let c = 0xFF8000; // orange
        assert_eq!(format(c, Format::Hex), "#FF8000");
        assert_eq!(format(c, Format::Rgb), "rgb(255, 128, 0)");
        assert_eq!(format(c, Format::Hsv), "hsv(30, 100%, 100%)");
        assert_eq!(format(c, Format::Hsl), "hsl(30, 100%, 50%)");
        assert_eq!(format(0x000000, Format::Hsl), "hsl(0, 0%, 0%)");
        assert_eq!(format(0xFFFFFF, Format::Hsl), "hsl(0, 0%, 100%)");
        assert_eq!(format(0x808080, Format::Hsv), "hsv(0, 0%, 50%)");
        assert_eq!(format(0x0000FF, Format::Hex), "#0000FF");
    }

    fn picture() -> Vec<u8> {
        // 5x5: a red pixel in the middle of white
        let mut b = vec![255u8; 5 * 5 * 4];
        let i = (2 * 5 + 2) * 4;
        b[i..i + 4].copy_from_slice(&[0, 0, 255, 255]);
        b
    }

    #[test]
    fn a_single_pixel_or_an_average_of_its_neighbours() {
        let p = picture();
        assert_eq!(sample(&p, 5, 5, 2, 2, Sample::One), 0xFF0000);
        // 3x3: one red, eight white
        let a3 = sample(&p, 5, 5, 2, 2, Sample::Avg3);
        assert_eq!(a3 >> 16, 255);
        assert_eq!((a3 >> 8) & 0xFF, 8 * 255 / 9);
        // 5x5 over the whole picture
        assert_eq!((sample(&p, 5, 5, 2, 2, Sample::Avg5) >> 8) & 0xFF, 24 * 255 / 25);
        // at the corner the area is clipped to the picture, not read outside it: 3 x 3 pixels
        // (0..2 in both directions), the red one among them
        let corner = sample(&p, 5, 5, 0, 0, Sample::Avg5);
        assert_eq!(corner >> 16, 255);
        assert_eq!((corner >> 8) & 0xFF, 8 * 255 / 9);
        assert_eq!(sample(&p, 5, 5, 0, 0, Sample::Avg3), 0xFFFFFF);
        assert_eq!(sample(&p, 5, 5, 0, 0, Sample::One), 0xFFFFFF);
    }

    #[test]
    fn the_loupe_blows_up_the_pixels_and_marks_the_middle() {
        let p = picture();
        let l = loupe(&p, 5, 5, 2, 2, 5, 6); // 30 x 30
        let at = |x: usize, y: usize| {
            let i = (y * 30 + x) * 4;
            (l[i + 2], l[i + 1], l[i])
        };
        assert_eq!(at(15, 15), (255, 0, 0)); // inside the middle cell: the red pixel
        assert_eq!(at(14, 14), (255, 0, 0));
        assert_eq!(at(3, 3), (255, 255, 255)); // a white pixel
        assert_eq!(at(12, 12), (255, 255, 255)); // the white frame of the middle cell
        assert_eq!(at(6, 3), (191, 191, 191)); // a grid line between cells: a little darker
        // looking past the edge of the picture shows grey, not garbage or a crash
        let edge = loupe(&p, 5, 5, 0, 0, 5, 6);
        assert_eq!(edge.len(), 30 * 30 * 4);
        let i = (30 + 1) * 4; // not on a grid line
        assert_eq!((edge[i + 2], edge[i + 1], edge[i]), (0x30, 0x30, 0x30));
    }
}
