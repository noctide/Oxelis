//! Engine-independent OCR post-processing: word boxes -> text that keeps the screenshot's layout.
//!
//! This is the Rust port of the layout idea validated in the Python prototype (prototype/layout.py),
//! reduced to what one selection needs: rows by vertical position, indentation and column gaps by
//! horizontal position, blank lines between separated blocks. Any engine can feed it.

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Display width in character cells: CJK / fullwidth characters take two.
pub fn cells(s: &str) -> usize {
    s.chars().map(|c| if (c as u32) >= 0x2E80 { 2 } else { 1 }).sum()
}

fn median(v: &mut [f32]) -> Option<f32> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    Some(v[v.len() / 2])
}

fn center(w: &Word) -> f32 {
    w.y + w.h / 2.0
}

/// Groups words into visual rows: same row when the vertical centers agree within 0.4 of the text
/// height. (Overlap-based grouping merges tightly spaced lines; this does not.)
fn rows(words: &[Word]) -> Vec<Vec<Word>> {
    let mut ws: Vec<Word> = words.iter().filter(|w| !w.text.trim().is_empty()).cloned().collect();
    ws.sort_by(|a, b| center(a).total_cmp(&center(b)));
    let mut out: Vec<Vec<Word>> = Vec::new();
    for w in ws {
        if let Some(row) = out.last_mut() {
            let mut cs: Vec<f32> = row.iter().map(center).collect();
            let mut hs: Vec<f32> = row.iter().map(|r| r.h).collect();
            let (rc, rh) = (median(&mut cs).unwrap_or(0.0), median(&mut hs).unwrap_or(0.0));
            if (center(&w) - rc).abs() <= 0.4 * rh.min(w.h) {
                row.push(w);
                continue;
            }
        }
        out.push(vec![w]);
    }
    for r in &mut out {
        r.sort_by(|a, b| a.x.total_cmp(&b.x));
    }
    out
}

/// Rebuilds the text with the original indentation, column gaps and block separation.
pub fn layout(words: &[Word]) -> Vec<String> {
    let rows = rows(words);
    if rows.is_empty() {
        return Vec::new();
    }
    // average character width, from words long enough to be representative
    let mut per_char: Vec<f32> =
        rows.iter().flatten().filter(|w| cells(&w.text) >= 3).map(|w| w.w / cells(&w.text) as f32).collect();
    let cw = median(&mut per_char).unwrap_or_else(|| {
        let mut hs: Vec<f32> = rows.iter().flatten().map(|w| w.h * 0.55).collect();
        median(&mut hs).unwrap_or(8.0)
    });
    let cw = cw.max(1.0);
    let x_min = rows.iter().flatten().map(|w| w.x).fold(f32::INFINITY, f32::min);

    // line pitch: typical distance between consecutive rows
    let centers: Vec<f32> = rows
        .iter()
        .map(|r| {
            let mut c: Vec<f32> = r.iter().map(center).collect();
            median(&mut c).unwrap_or(0.0)
        })
        .collect();
    // The *normal* spacing, not the overall median: with a few rows the median can land on a
    // block gap. Take the typical value among the spacings close to the smallest one.
    let diffs: Vec<f32> = centers.windows(2).map(|p| p[1] - p[0]).filter(|d| *d > 0.0).collect();
    let smallest = diffs.iter().cloned().fold(f32::INFINITY, f32::min);
    let mut normal: Vec<f32> = diffs.iter().cloned().filter(|d| *d <= 1.5 * smallest).collect();
    let pitch = median(&mut normal);

    let mut out: Vec<String> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        if let (Some(pitch), true) = (pitch, i > 0) {
            // a gap of about two pitches or more means a separate block: keep one blank line
            if centers[i] - centers[i - 1] >= 1.8 * pitch {
                out.push(String::new());
            }
        }
        let mut line = String::new();
        let mut prev_end: Option<f32> = None;
        for w in row {
            let text = w.text.trim();
            let used = cells(&line);
            let want = ((w.x - x_min) / cw).round().max(0.0) as usize;
            match prev_end {
                // close to the previous word: an ordinary space, however the columns round
                Some(end) if w.x - end <= 1.6 * cw => line.push(' '),
                // far away: reproduce the gap (a column, an indent), at least one space
                _ => {
                    let col = if want > used { want } else if line.is_empty() { 0 } else { used + 1 };
                    line.extend(std::iter::repeat_n(' ', col - used));
                }
            }
            line.push_str(text);
            prev_end = Some(w.x + w.w);
        }
        out.push(line);
    }
    out
}

/// Box-averages a BGRA image down by an integer factor (engines cap the image size).
pub fn downscale(bgra: &[u8], w: usize, h: usize, factor: usize) -> (Vec<u8>, usize, usize) {
    if factor <= 1 {
        return (bgra.to_vec(), w, h);
    }
    let (nw, nh) = (w.div_ceil(factor), h.div_ceil(factor));
    let mut out = vec![0u8; nw * nh * 4];
    for y in 0..nh {
        for x in 0..nw {
            let mut sum = [0u32; 4];
            let mut n = 0u32;
            for yy in (y * factor)..((y + 1) * factor).min(h) {
                for xx in (x * factor)..((x + 1) * factor).min(w) {
                    let i = (yy * w + xx) * 4;
                    for c in 0..4 {
                        sum[c] += bgra[i + c] as u32;
                    }
                    n += 1;
                }
            }
            let o = (y * nw + x) * 4;
            for c in 0..4 {
                out[o + c] = (sum[c] / n) as u8;
            }
        }
    }
    (out, nw, nh)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, x: f32, y: f32) -> Word {
        // 10 px per character, 20 px tall
        Word { text: text.to_string(), x, y, w: 10.0 * text.chars().count() as f32, h: 20.0 }
    }

    #[test]
    fn empty_input_gives_no_lines() {
        assert!(layout(&[]).is_empty());
        assert!(layout(&[word("  ", 0.0, 0.0)]).is_empty());
    }

    #[test]
    fn keeps_indentation_in_code() {
        let words = [
            word("fn", 100.0, 0.0),
            word("main()", 130.0, 0.0),
            word("let", 140.0, 30.0),
            word("x", 180.0, 30.0),
            word("=", 200.0, 30.0),
            word("1;", 220.0, 30.0),
            word("if", 180.0, 60.0),
            word("x", 210.0, 60.0),
        ];
        let out = layout(&words);
        assert_eq!(out[0], "fn main()");
        assert_eq!(out[1], "    let x = 1;"); // 40 px = 4 columns of indentation
        assert_eq!(out[2], "        if x"); // 80 px = 8 columns
    }

    #[test]
    fn ordinary_sentence_keeps_single_spaces_despite_rounding() {
        // proportional text: gaps of 5-8 px between words, which are less than one char width
        let words = [word("Press", 10.0, 0.0), word("the", 67.0, 0.0), word("global", 98.0, 0.0), word("hotkey", 163.0, 0.0)];
        assert_eq!(layout(&words), vec!["Press the global hotkey"]);
    }

    #[test]
    fn wide_gap_becomes_a_column() {
        // a menu label and its right-aligned shortcut
        let words = [word("New", 0.0, 0.0), word("tab", 40.0, 0.0), word("Ctrl+T", 300.0, 0.0)];
        let out = layout(&words);
        assert_eq!(out.len(), 1);
        assert!(out[0].starts_with("New tab"));
        assert!(out[0].ends_with("Ctrl+T"));
        assert_eq!(out[0].find("Ctrl+T"), Some(30)); // 300 px / 10 px per column
    }

    #[test]
    fn rows_are_split_by_vertical_position_not_by_overlap() {
        // two lines only 22 px apart (text height 20): must stay two lines
        let words = [word("first", 0.0, 0.0), word("second", 0.0, 22.0)];
        assert_eq!(layout(&words), vec!["first", "second"]);
    }

    #[test]
    fn separated_blocks_keep_one_blank_line() {
        let words = [word("one", 0.0, 0.0), word("two", 0.0, 30.0), word("three", 0.0, 120.0)];
        assert_eq!(layout(&words), vec!["one", "two", "", "three"]);
    }

    #[test]
    fn side_by_side_columns_share_a_row() {
        let words = [
            word("Home", 0.0, 0.0),
            word("Getting", 300.0, 2.0),
            word("Settings", 0.0, 30.0),
            word("Started", 380.0, 32.0),
        ];
        let out = layout(&words);
        assert_eq!(out.len(), 2);
        assert!(out[0].starts_with("Home") && out[0].contains("Getting"));
        assert!(out[1].starts_with("Settings"));
    }

    #[test]
    fn cjk_counts_two_cells() {
        assert_eq!(cells("abc"), 3);
        assert_eq!(cells("参数"), 4);
        assert_eq!(cells("a参"), 3);
    }

    #[test]
    fn downscale_averages_blocks_and_keeps_odd_edges() {
        // 3x2 image, factor 2 -> 2x1; the last column has a single source pixel
        let img = vec![
            10, 10, 10, 255, 30, 30, 30, 255, 50, 50, 50, 255, //
            20, 20, 20, 255, 40, 40, 40, 255, 70, 70, 70, 255,
        ];
        let (out, w, h) = downscale(&img, 3, 2, 2);
        assert_eq!((w, h), (2, 1));
        assert_eq!(&out[0..4], &[25, 25, 25, 255]);
        assert_eq!(&out[4..8], &[60, 60, 60, 255]);
    }

    #[test]
    fn downscale_factor_one_is_a_copy() {
        let img = vec![1, 2, 3, 4];
        assert_eq!(downscale(&img, 1, 1, 1), (img, 1, 1));
    }
}
