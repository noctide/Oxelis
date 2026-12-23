//! The two popups of the second row: a colour picker (a saturation/brightness square, a hue bar and
//! a row of ready-made colours) and a slider with a live preview. Geometry and colour maths only,
//! so that all of it is tested without a screen.

use crate::select::Rect;

/// Hue 0..360, saturation 0..1, value 0..1.
pub type Hsv = (f32, f32, f32);

pub fn hsv_to_rgb((h, s, v): Hsv) -> u32 {
    let h = h.rem_euclid(360.0) / 60.0;
    let (c, x) = (v * s, v * s * (1.0 - ((h % 2.0) - 1.0).abs()));
    let (r, g, b) = match h as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let q = |f: f32| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    (q(r) << 16) | (q(g) << 8) | q(b)
}

pub fn rgb_to_hsv(rgb: u32) -> Hsv {
    let (r, g, b) = (((rgb >> 16) & 0xFF) as f32 / 255.0, ((rgb >> 8) & 0xFF) as f32 / 255.0, (rgb & 0xFF) as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = if d <= f32::EPSILON {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if max <= f32::EPSILON { 0.0 } else { d / max }, max)
}

/// Where the parts of the colour popup are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorLayout {
    pub frame: Rect,
    /// Saturation to the right, value (brightness) upwards.
    pub sv: Rect,
    pub hue: Rect,
    /// The ready-made colours, one cell each.
    pub presets: Vec<Rect>,
}

pub const SV_W: i32 = 190;
pub const SV_H: i32 = 130;
const PAD: i32 = 8;
const HUE_H: i32 = 16;
const PRESET: i32 = 22;

/// The colour popup for `presets` ready-made colours, hanging under `anchor` (or above it), inside
/// the frame `width x height`.
pub fn color_layout(anchor: Rect, presets: usize, width: i32, height: i32) -> ColorLayout {
    let per_row = (SV_W / PRESET).max(1) as usize;
    let rows = presets.div_ceil(per_row) as i32;
    let (w, h) = (SV_W + 2 * PAD, SV_H + HUE_H + rows * PRESET + 4 * PAD);
    let y = if anchor.bottom() + 4 + h <= height { anchor.bottom() + 4 } else { (anchor.y - 4 - h).max(0) };
    let x = anchor.x.min(width - w).max(0);
    let sv = Rect { x: x + PAD, y: y + PAD, w: SV_W, h: SV_H };
    let hue = Rect { x: x + PAD, y: sv.bottom() + PAD, w: SV_W, h: HUE_H };
    let cells = (0..presets).map(|i| Rect { x: x + PAD + (i % per_row) as i32 * PRESET, y: hue.bottom() + PAD + (i / per_row) as i32 * PRESET, w: PRESET, h: PRESET }).collect();
    ColorLayout { frame: Rect { x, y, w, h }, sv, hue, presets: cells }
}

fn frac(v: i32, start: i32, len: i32) -> f32 {
    ((v - start) as f32 / (len - 1).max(1) as f32).clamp(0.0, 1.0)
}

/// Saturation and value under `p` in the square (clamped to it, so a drag may leave the square).
pub fn sv_at(sv: Rect, p: (i32, i32)) -> (f32, f32) {
    (frac(p.0, sv.x, sv.w), 1.0 - frac(p.1, sv.y, sv.h))
}

pub fn hue_at(hue: Rect, p: (i32, i32)) -> f32 {
    frac(p.0, hue.x, hue.w) * 360.0
}

/// Where the marker of saturation/value goes in the square, and of the hue on the bar.
pub fn sv_marker(sv: Rect, s: f32, v: f32) -> (i32, i32) {
    (sv.x + (s * (sv.w - 1) as f32).round() as i32, sv.y + ((1.0 - v) * (sv.h - 1) as f32).round() as i32)
}

pub fn hue_marker(hue: Rect, h: f32) -> i32 {
    hue.x + (h / 360.0 * (hue.w - 1) as f32).round() as i32
}

/// BGRA pixels of the square for `hue`, `w x h`, top-down.
pub fn sv_pixels(hue: f32, w: i32, h: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let rgb = hsv_to_rgb((hue, x as f32 / (w - 1).max(1) as f32, 1.0 - y as f32 / (h - 1).max(1) as f32));
            out.extend_from_slice(&[rgb as u8, (rgb >> 8) as u8, (rgb >> 16) as u8, 255]);
        }
    }
    out
}

/// BGRA pixels of the hue bar.
pub fn hue_pixels(w: i32, h: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..h {
        for x in 0..w {
            let rgb = hsv_to_rgb((x as f32 / (w - 1).max(1) as f32 * 360.0, 1.0, 1.0));
            out.extend_from_slice(&[rgb as u8, (rgb >> 8) as u8, (rgb >> 16) as u8, 255]);
        }
    }
    out
}

/// A slider popup: a track to drag along and a strip that previews the result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SliderLayout {
    pub frame: Rect,
    pub track: Rect,
    pub preview: Rect,
}

impl SliderLayout {
    pub fn input(&self) -> Rect {
        Rect { x: self.preview.right() - 64, y: self.preview.y, w: 64, h: self.preview.h }
    }
}

pub fn slider_layout(anchor: Rect, width: i32, height: i32) -> SliderLayout {
    let (w, h) = (220, 74);
    let y = if anchor.bottom() + 4 + h <= height { anchor.bottom() + 4 } else { (anchor.y - 4 - h).max(0) };
    let x = anchor.x.min(width - w).max(0);
    SliderLayout {
        frame: Rect { x, y, w, h },
        track: Rect { x: x + 14, y: y + 12, w: w - 28, h: 16 },
        preview: Rect { x: x + 8, y: y + 36, w: w - 16, h: 30 },
    }
}

/// The value under `p` on the track: `min` at its left end, `max` at its right end.
pub fn slider_value(track: Rect, p: (i32, i32), min: f32, max: f32) -> f32 {
    min + frac(p.0, track.x, track.w) * (max - min)
}

pub fn slider_knob(track: Rect, value: f32, min: f32, max: f32) -> i32 {
    track.x + (((value - min) / (max - min)).clamp(0.0, 1.0) * (track.w - 1) as f32).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_survive_the_round_trip_through_hsv() {
        for rgb in [0xE53935u32, 0x43A047, 0x1E88E5, 0xFDD835, 0x000000, 0xFFFFFF, 0x757575, 0x8E24AA] {
            let back = hsv_to_rgb(rgb_to_hsv(rgb));
            for shift in [0, 8, 16] {
                let (a, b) = (((rgb >> shift) & 0xFF) as i32, ((back >> shift) & 0xFF) as i32);
                assert!((a - b).abs() <= 1, "{rgb:06X} -> {back:06X}");
            }
        }
    }

    #[test]
    fn the_corners_of_the_square_are_white_black_and_the_pure_hue() {
        let px = sv_pixels(0.0, 11, 11); // red
        let at = |x: usize, y: usize| {
            let i = (y * 11 + x) * 4;
            (px[i + 2], px[i + 1], px[i])
        };
        assert_eq!(at(0, 0), (255, 255, 255)); // top left: no saturation, full value
        assert_eq!(at(10, 0), (255, 0, 0)); // top right: the pure hue
        assert_eq!(at(0, 10), (0, 0, 0)); // bottom: black
        assert_eq!(at(10, 10), (0, 0, 0));
    }

    #[test]
    fn the_hue_bar_runs_through_the_rainbow() {
        let px = hue_pixels(361, 1);
        let at = |x: usize| (px[x * 4 + 2], px[x * 4 + 1], px[x * 4]);
        assert_eq!(at(0), (255, 0, 0));
        assert_eq!(at(120), (0, 255, 0));
        assert_eq!(at(240), (0, 0, 255));
    }

    #[test]
    fn points_map_to_values_and_back() {
        let sv = Rect { x: 100, y: 200, w: 191, h: 131 };
        assert_eq!(sv_at(sv, (100, 200)), (0.0, 1.0));
        assert_eq!(sv_at(sv, (290, 330)), (1.0, 0.0));
        // dragging out of the square is clamped to its edge
        assert_eq!(sv_at(sv, (-50, 9999)), (0.0, 0.0));
        let (s, v) = sv_at(sv, (150, 250));
        assert_eq!(sv_marker(sv, s, v), (150, 250));
        let hue = Rect { x: 100, y: 340, w: 361, h: 16 };
        assert!((hue_at(hue, (280, 345)) - 180.0).abs() < 0.01);
        assert_eq!(hue_marker(hue, 180.0), 280);
    }

    #[test]
    fn the_colour_popup_fits_in_the_frame_and_holds_all_presets() {
        let anchor = Rect { x: 1850, y: 500, w: 32, h: 32 };
        let l = color_layout(anchor, 12, 1920, 1080);
        assert!(l.frame.right() <= 1920 && l.frame.x >= 0);
        for r in l.presets.iter().chain([&l.sv, &l.hue]) {
            assert!(r.x >= l.frame.x && r.right() <= l.frame.right() && r.y >= l.frame.y && r.bottom() <= l.frame.bottom(), "{r:?} in {:?}", l.frame);
        }
        assert_eq!(l.presets.len(), 12);
        // no room below: above the anchor
        let low = color_layout(Rect { x: 100, y: 1040, w: 32, h: 32 }, 12, 1920, 1080);
        assert!(low.frame.bottom() <= 1040);
    }

    #[test]
    fn a_slider_maps_the_track_to_its_range_and_the_knob_back() {
        let s = slider_layout(Rect { x: 300, y: 300, w: 32, h: 32 }, 1920, 1080);
        assert_eq!(slider_value(s.track, (s.track.x, 0), 1.0, 40.0), 1.0);
        assert_eq!(slider_value(s.track, (s.track.right() - 1, 0), 1.0, 40.0), 40.0);
        assert_eq!(slider_value(s.track, (-100, 0), 1.0, 40.0), 1.0);
        let v = slider_value(s.track, (s.track.x + 60, 0), 1.0, 40.0);
        assert_eq!(slider_knob(s.track, v, 1.0, 40.0), s.track.x + 60);
        assert!(s.preview.y > s.track.bottom());
    }
}
