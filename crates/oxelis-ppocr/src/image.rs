//! Pixel helpers. Images are BGRA, 8 bits per channel, rows top-down and tightly packed.

/// Bilinear resize of a BGRA image to `dw x dh`, returned as planar float `[B, G, R]`
/// (`3 * dh * dw` values), each channel normalized as `(v / 255 - mean) / std`.
///
/// The sampling grid is the one OpenCV's `INTER_LINEAR` uses (pixel centers at +0.5), without
/// anti-aliasing, so results match the Python reference the models were validated with.
pub fn resize_normalize_chw(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize, mean: f32, std: f32) -> Vec<f32> {
    let mut out = vec![0f32; 3 * dw * dh];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return out;
    }
    let (xs, ys) = (sw as f32 / dw as f32, sh as f32 / dh as f32);
    let scale = 1.0 / (255.0 * std);
    let shift = mean / std;
    for y in 0..dh {
        let fy = ((y as f32 + 0.5) * ys - 0.5).max(0.0);
        let y0 = (fy.floor() as usize).min(sh - 1);
        let y1 = (y0 + 1).min(sh - 1);
        let wy = fy - y0 as f32;
        for x in 0..dw {
            let fx = ((x as f32 + 0.5) * xs - 0.5).max(0.0);
            let x0 = (fx.floor() as usize).min(sw - 1);
            let x1 = (x0 + 1).min(sw - 1);
            let wx = fx - x0 as f32;
            for c in 0..3 {
                let p = |yy: usize, xx: usize| src[(yy * sw + xx) * 4 + c] as f32;
                let top = p(y0, x0) * (1.0 - wx) + p(y0, x1) * wx;
                let bot = p(y1, x0) * (1.0 - wx) + p(y1, x1) * wx;
                let v = top * (1.0 - wy) + bot * wy;
                out[c * dw * dh + y * dw + x] = v * scale - shift;
            }
        }
    }
    out
}

/// Copies the region `[x0, x1) x [y0, y1)` (already clamped to the image) into its own buffer.
pub fn crop(src: &[u8], sw: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for y in y0..y1 {
        out.extend_from_slice(&src[(y * sw + x0) * 4..(y * sw + x1) * 4]);
    }
    out
}

/// The image with `pad` pixels of `color` (B, G, R) added on every side.
pub fn pad(src: &[u8], w: usize, h: usize, pad: usize, color: [u8; 3]) -> (Vec<u8>, usize, usize) {
    let (nw, nh) = (w + 2 * pad, h + 2 * pad);
    let mut out = vec![255u8; nw * nh * 4];
    for px in out.chunks_exact_mut(4) {
        px[..3].copy_from_slice(&color);
    }
    for y in 0..h {
        let dst = ((y + pad) * nw + pad) * 4;
        out[dst..dst + w * 4].copy_from_slice(&src[y * w * 4..(y + 1) * w * 4]);
    }
    (out, nw, nh)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: usize, h: usize, v: u8) -> Vec<u8> {
        let mut px = vec![v; w * h * 4];
        for p in px.chunks_exact_mut(4) {
            p[3] = 255;
        }
        px
    }

    #[test]
    fn a_solid_image_stays_solid_at_any_size_and_is_normalized() {
        // (255/255 - 0.5) / 0.5 = 1.0 ; (0/255 - 0.5) / 0.5 = -1.0
        for (w, h) in [(8, 8), (13, 5), (3, 40)] {
            let white = resize_normalize_chw(&solid(w, h, 255), w, h, 32, 64, 0.5, 0.5);
            assert!(white.iter().all(|v| (v - 1.0).abs() < 1e-5));
            let black = resize_normalize_chw(&solid(w, h, 0), w, h, 7, 9, 0.5, 0.5);
            assert!(black.iter().all(|v| (v + 1.0).abs() < 1e-5));
        }
    }

    #[test]
    fn output_is_planar_bgr() {
        // one pixel B=0, G=128, R=255 -> three planes in that order
        let px = [0u8, 128, 255, 255];
        let out = resize_normalize_chw(&px, 1, 1, 2, 2, 0.0, 1.0);
        assert_eq!(out.len(), 12);
        assert!((out[0] - 0.0).abs() < 1e-5); // B plane
        assert!((out[4] - 128.0 / 255.0).abs() < 1e-5); // G plane
        assert!((out[8] - 1.0).abs() < 1e-5); // R plane
    }

    #[test]
    fn upscaling_interpolates_between_neighbours() {
        // 2x1 image: black, white. Resized to 4x1 the values must rise monotonically.
        let px = [0, 0, 0, 255, 255, 255, 255, 255];
        let out = resize_normalize_chw(&px, 2, 1, 4, 1, 0.0, 1.0);
        let row = &out[0..4];
        assert!(row.windows(2).all(|w| w[0] <= w[1]), "{row:?}");
        assert!(row[0] < 0.1 && row[3] > 0.9, "{row:?}");
    }

    #[test]
    fn identity_resize_reproduces_the_pixels() {
        let px: Vec<u8> = (0..4 * 4 * 4).map(|i| (i * 3 % 256) as u8).collect();
        let out = resize_normalize_chw(&px, 4, 4, 4, 4, 0.0, 1.0);
        for y in 0..4 {
            for x in 0..4 {
                for c in 0..3 {
                    let want = px[(y * 4 + x) * 4 + c] as f32 / 255.0;
                    assert!((out[c * 16 + y * 4 + x] - want).abs() < 1e-4);
                }
            }
        }
    }

    #[test]
    fn crop_takes_the_requested_rectangle() {
        let mut px = vec![0u8; 4 * 3 * 4];
        for y in 0..3 {
            for x in 0..4 {
                px[(y * 4 + x) * 4] = (y * 10 + x) as u8;
            }
        }
        let c = crop(&px, 4, 1, 1, 3, 3);
        assert_eq!(c.len(), 2 * 2 * 4);
        let firsts: Vec<u8> = c.chunks_exact(4).map(|p| p[0]).collect();
        assert_eq!(firsts, vec![11, 12, 21, 22]);
    }

    #[test]
    fn pad_adds_a_border_and_keeps_the_pixels() {
        let img = [10u8, 20, 30, 255, 40, 50, 60, 255]; // 2 x 1
        let (out, w, h) = pad(&img, 2, 1, 2, [7, 8, 9]);
        assert_eq!((w, h), (6, 5));
        assert_eq!(&out[0..4], &[7, 8, 9, 255]); // corner is background
        let at = |x: usize, y: usize| &out[(y * w + x) * 4..(y * w + x) * 4 + 3];
        assert_eq!(at(2, 2), &[10, 20, 30]);
        assert_eq!(at(3, 2), &[40, 50, 60]);
        assert_eq!(at(4, 2), &[7, 8, 9]);
    }
}
