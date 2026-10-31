//! Text recognition (CRNN + CTC) pre- and post-processing.
use crate::image::resize_normalize_chw;

/// Character table in the order the model's output channels use: index 0 is the CTC blank, then the
/// dictionary file line by line, then the space character at the end.
pub fn load_chars(dict: &str) -> Vec<String> {
    let mut chars = vec!["blank".to_string()];
    chars.extend(dict.lines().map(|l| l.trim_end_matches('\r').to_string()));
    chars.push(" ".to_string());
    chars
}

/// Greedy CTC decoding of one sample (`steps x classes`, row-major probabilities).
/// Returns the text and the mean probability of the characters kept.
pub fn ctc_decode(probs: &[f32], steps: usize, classes: usize, chars: &[String]) -> (String, f32) {
    let mut text = String::new();
    let (mut sum, mut n) = (0.0f32, 0u32);
    let mut prev = usize::MAX;
    for t in 0..steps {
        let row = &probs[t * classes..(t + 1) * classes];
        let (mut best, mut best_p) = (0usize, f32::MIN);
        for (i, &p) in row.iter().enumerate() {
            if p > best_p {
                best = i;
                best_p = p;
            }
        }
        if best != prev && best != 0 {
            if let Some(c) = chars.get(best) {
                text.push_str(c);
                sum += best_p;
                n += 1;
            }
        }
        prev = best;
    }
    (text, if n == 0 { 0.0 } else { sum / n as f32 })
}

/// One recognition batch: which crops go in, and the padded width they share.
#[derive(Debug, PartialEq)]
pub struct Batch {
    pub indices: Vec<usize>,
    pub width: usize,
}

/// Groups crops by aspect ratio (narrow to wide) into batches of at most `size`, and starts a new
/// batch when the next crop is much wider than the first one in the current batch. Every batch is
/// padded to its widest member, but never narrower than `min_width`, as the model expects.
/// Keeping widths close matters for speed: padding a short line to the width of a long one makes
/// the recognizer compute over mostly empty columns.
pub fn plan_batches(ratios: &[f32], height: usize, min_width: usize, size: usize) -> Vec<Batch> {
    const WIDTH_SPREAD: f32 = 1.5;
    let base = min_width as f32 / height as f32;
    let mut order: Vec<usize> = (0..ratios.len()).collect();
    order.sort_by(|&a, &b| ratios[a].total_cmp(&ratios[b]));

    let mut batches: Vec<Batch> = Vec::new();
    let mut limit = 0.0f32;
    let mut widest = base;
    for i in order {
        let r = ratios[i];
        let start_new = match batches.last() {
            None => true,
            Some(b) => b.indices.len() >= size.max(1) || r > limit,
        };
        if start_new {
            if let Some(b) = batches.last_mut() {
                b.width = (height as f32 * widest) as usize;
            }
            batches.push(Batch { indices: Vec::new(), width: 0 });
            limit = r.max(base) * WIDTH_SPREAD;
            widest = base;
        }
        batches.last_mut().expect("a batch was just pushed").indices.push(i);
        widest = widest.max(r);
    }
    if let Some(b) = batches.last_mut() {
        b.width = (height as f32 * widest) as usize;
    }
    batches
}

/// A crop to recognize: BGRA pixels and size.
pub struct Crop<'a> {
    pub bgra: &'a [u8],
    pub w: usize,
    pub h: usize,
}

/// Fills the `n x 3 x height x width` input of one batch: each crop is scaled to `height` keeping
/// its aspect ratio, normalized to [-1, 1], and left-aligned on a zero background.
pub fn fill_batch(crops: &[Crop], height: usize, width: usize) -> Vec<f32> {
    let plane = height * width;
    let mut out = vec![0f32; crops.len() * 3 * plane];
    for (n, c) in crops.iter().enumerate() {
        let ratio = c.w as f32 / c.h as f32;
        let rw = ((height as f32 * ratio).ceil() as usize).clamp(1, width);
        let scaled = resize_normalize_chw(c.bgra, c.w, c.h, rw, height, 0.5, 0.5);
        for ch in 0..3 {
            for y in 0..height {
                let dst = n * 3 * plane + ch * plane + y * width;
                let src = ch * rw * height + y * rw;
                out[dst..dst + rw].copy_from_slice(&scaled[src..src + rw]);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars_abc() -> Vec<String> {
        load_chars("a\nb\nc\n")
    }

    /// Probabilities that make the argmax sequence `seq` (one-hot rows).
    fn onehot(seq: &[usize], classes: usize) -> Vec<f32> {
        let mut v = vec![0.0f32; seq.len() * classes];
        for (t, &i) in seq.iter().enumerate() {
            v[t * classes + i] = 0.9;
        }
        v
    }

    #[test]
    fn character_table_has_blank_first_and_space_last() {
        let c = load_chars("a\nb\r\n");
        assert_eq!(c, vec!["blank", "a", "b", " "]);
    }

    #[test]
    fn ctc_collapses_repeats_and_drops_blanks() {
        let chars = chars_abc(); // blank a b c ' '
        let (t, s) = ctc_decode(&onehot(&[0, 1, 1, 0, 2, 2, 0], 5), 7, 5, &chars);
        assert_eq!(t, "ab");
        assert!((s - 0.9).abs() < 1e-6);
    }

    #[test]
    fn ctc_keeps_a_repeated_character_separated_by_a_blank() {
        let (t, _) = ctc_decode(&onehot(&[1, 0, 1], 5), 3, 5, &chars_abc());
        assert_eq!(t, "aa");
    }

    #[test]
    fn ctc_maps_the_last_class_to_a_space() {
        let (t, _) = ctc_decode(&onehot(&[1, 4, 2], 5), 3, 5, &chars_abc());
        assert_eq!(t, "a b");
    }

    #[test]
    fn ctc_of_only_blanks_is_empty_with_zero_score() {
        assert_eq!(ctc_decode(&onehot(&[0, 0, 0], 5), 3, 5, &chars_abc()), (String::new(), 0.0));
    }

    #[test]
    fn batches_are_sorted_by_ratio_and_padded_to_the_widest_member() {
        // height 48, min width 320 (ratio 6.67)
        let ratios = [10.0, 2.0, 4.0, 30.0, 1.0];
        let b = plan_batches(&ratios, 48, 320, 2);
        assert_eq!(b.len(), 3);
        assert_eq!(b[0].indices, vec![4, 1]); // ratios 1.0 and 2.0
        assert_eq!(b[0].width, 320); // all narrower than the minimum
        assert_eq!(b[1].indices, vec![2, 0]); // 4.0 and 10.0
        assert_eq!(b[1].width, 480); // 48 * 10
        assert_eq!(b[2].indices, vec![3]);
        assert_eq!(b[2].width, 1440); // 48 * 30
    }

    #[test]
    fn a_short_line_is_not_padded_to_the_width_of_a_much_longer_one() {
        // five lines in one size-6 batch used to share the widest width; now the long ones separate
        let ratios = [6.0, 7.0, 8.0, 40.0, 41.0];
        let b = plan_batches(&ratios, 48, 320, 6);
        assert_eq!(b.len(), 2, "{b:?}");
        assert_eq!(b[0].indices, vec![0, 1, 2]);
        assert_eq!(b[0].width, 384); // 48 * 8
        assert_eq!(b[1].indices, vec![3, 4]);
        assert_eq!(b[1].width, 1968); // 48 * 41
    }

    #[test]
    fn every_crop_lands_in_exactly_one_batch() {
        let ratios: Vec<f32> = (0..23).map(|i| 1.0 + i as f32 * 1.7).collect();
        let b = plan_batches(&ratios, 48, 320, 6);
        let mut all: Vec<usize> = b.iter().flat_map(|x| x.indices.clone()).collect();
        all.sort_unstable();
        assert_eq!(all, (0..23).collect::<Vec<_>>());
        assert!(b.iter().all(|x| x.indices.len() <= 6));
        for batch in &b {
            let widest = batch.indices.iter().map(|&i| ratios[i]).fold(0.0, f32::max);
            assert!(batch.width as f32 >= 48.0 * widest - 1.0, "{batch:?}");
        }
    }

    #[test]
    fn no_crops_no_batches() {
        assert!(plan_batches(&[], 48, 320, 6).is_empty());
    }

    #[test]
    fn fill_batch_left_aligns_and_pads_with_zeros() {
        // 2 px wide, 1 px tall white crop at ratio 2 -> scaled to 96 x 48 in a 128-wide batch
        let white = [255u8; 8];
        let out = fill_batch(&[Crop { bgra: &white, w: 2, h: 1 }], 48, 128);
        assert_eq!(out.len(), 3 * 48 * 128);
        assert!((out[0] - 1.0).abs() < 1e-5); // first pixel: white -> 1.0
        assert!((out[95] - 1.0).abs() < 1e-5); // last pixel of the crop
        assert_eq!(out[96], 0.0); // padding
        assert_eq!(out[127], 0.0);
    }

    #[test]
    fn a_crop_wider_than_the_batch_is_squeezed_to_fit() {
        let white = [255u8; 4 * 10];
        let out = fill_batch(&[Crop { bgra: &white, w: 10, h: 1 }], 48, 100); // wants 480 wide
        assert!((out[99] - 1.0).abs() < 1e-5); // fills the whole row, nothing overflows
    }
}
