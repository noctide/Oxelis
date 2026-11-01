//! Telling a run of `/` from `1`, `|`, `l`, `I`, by the slant of its strokes.
//!
//! The recognizer sometimes reads the `///` that opens a comment as `1|`, `III` or `|//`: at a
//! dozen pixels high a slash and a vertical bar differ by a few pixels. Their geometry does not
//! leave room for doubt, though: every stroke of a slash leans right (its top is to the right of its
//! bottom), a `1`, `|`, `l` and `I` stand upright. So when the first glyphs of a line were read as
//! upright-looking characters, the ink itself is asked how it leans.

use crate::gaps::is_ink;

/// Characters the recognizer returns for a slash it could not make out.
fn confusable(c: char) -> bool {
    matches!(c, '1' | '|' | 'l' | 'I' | '!' | 'i' | '/' | '\'' | '`')
}

/// Mean `dx/dy` of the ink in columns `x0..x1` of rows `y0..y1`: how far the stroke's center moves
/// to the right per pixel going *down*. A slash leans so that going down moves left (negative).
fn lean(bgra: &[u8], w: usize, bg: [u8; 3], x0: usize, x1: usize, y0: usize, y1: usize) -> Option<f32> {
    let mut pts: Vec<(f32, f32)> = Vec::new();
    for y in y0..y1 {
        let xs: Vec<usize> = (x0..x1).filter(|&x| is_ink(bgra, y * w + x, bg)).collect();
        if !xs.is_empty() {
            pts.push((y as f32, xs.iter().sum::<usize>() as f32 / xs.len() as f32));
        }
    }
    if pts.len() < 6 {
        return None;
    }
    let n = pts.len() as f32;
    let (my, mx) = (pts.iter().map(|p| p.0).sum::<f32>() / n, pts.iter().map(|p| p.1).sum::<f32>() / n);
    let cov: f32 = pts.iter().map(|p| (p.0 - my) * (p.1 - mx)).sum();
    let var: f32 = pts.iter().map(|p| (p.0 - my).powi(2)).sum();
    (var > 0.0).then_some(cov / var)
}

/// If the line `text`, whose box is `(x0, y0, x1, y1)`, opens with a run of slashes that was read
/// as something else (or not completely), returns the corrected text.
pub fn fix_slash_prefix(bgra: &[u8], w: usize, h: usize, bg: [u8; 3], b: (f32, f32, f32, f32), text: &str) -> Option<String> {
    let (bx0, by0, bx1, by1) = (b.0.max(0.0) as usize, b.1.max(0.0) as usize, (b.2 as usize).min(w), (b.3 as usize).min(h));
    let bh = by1.saturating_sub(by0);
    if bh < 8 || bx1 <= bx0 {
        return None;
    }
    let trimmed = text.trim_start();
    let token: Vec<char> = trimmed.chars().take_while(|&c| confusable(c)).collect();
    let token_len = token.len();
    // `i`, `l` and `I` alone start real words ("if", "int", "Item"); and a token that runs into a
    // letter ("if (hover)", "Item") is a word, not a comment prefix: slashes are followed by a space
    // or by `<`
    let next = trimmed.chars().nth(token_len);
    let alone_ok = token_len != 1 || matches!(token[0], '1' | '|' | '!' | '/' | '\'' | '`');
    if token_len > 0 && (!alone_ok || next.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '(')) {
        return None;
    }
    // a line that opens with a letter or digit run longer than this is something else
    // (a prefix the recognizer dropped altogether leaves a line that starts with `<`)
    if token_len > 4 || (token_len == 0 && !trimmed.starts_with('<')) {
        return None;
    }
    // width of one character cell, from the whole line
    let cw = (b.2 - b.0) / (text.chars().count().max(1) as f32);
    if cw < 3.0 {
        return None;
    }
    // the first run of ink columns, ended by a gap of more than half a cell
    let (top, bottom) = (by0 + bh / 5, by1 - bh / 5);
    let col_ink = |x: usize| (top..bottom).any(|y| is_ink(bgra, y * w + x, bg));
    let max_gap = (0.6 * cw) as usize;
    let mut x = bx0;
    while x < bx1 && !col_ink(x) {
        x += 1;
    }
    let run_start = x;
    let (mut run_end, mut gap) = (x, 0usize);
    while x < bx1 {
        if col_ink(x) {
            run_end = x + 1;
            gap = 0;
        } else {
            gap += 1;
            if gap > max_gap {
                break;
            }
        }
        x += 1;
    }
    let run_w = run_end.saturating_sub(run_start) as f32;
    // one to four slashes: a slash is about a cell wide, and the run is short of the full cells by the gaps
    if run_w < 0.5 * cw || run_w > 4.2 * cw {
        return None;
    }
    let slope = lean(bgra, w, bg, run_start, run_end, top, bottom)?;
    // `/` leans by about 0.25-0.5 of its height per pixel row ... measured as a negative slope
    let n = ((run_w + 0.35 * cw) / cw).round().clamp(1.0, 4.0) as usize;
    // a single upright glyph has a slope near zero; a slash run has a clearly negative one
    let leaning = slope < -0.12 * (n as f32).min(1.0);
    if !leaning {
        return None;
    }
    let rest: String = trimmed.chars().skip(token_len).collect();
    // text that already starts with exactly these slashes needs no fix
    let fixed = format!("{}{}", "/".repeat(n), if rest.starts_with(' ') || rest.is_empty() || rest.starts_with('<') { rest } else { format!(" {rest}") });
    (fixed != trimmed).then_some(fixed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BGRA image `w x h`, dark text colour on a light background; `strokes` are (x_top, x_bottom)
    /// of one-pixel-thick (2 px wide) lines running from y=4 to y=19.
    fn render(w: usize, h: usize, strokes: &[(f32, f32)]) -> Vec<u8> {
        let mut img = vec![255u8; w * h * 4];
        for &(xt, xb) in strokes {
            for y in 4..20 {
                let t = (y - 4) as f32 / 15.0;
                let x = (xt + (xb - xt) * t).round() as usize;
                for dx in 0..2 {
                    let i = (y * w + x + dx) * 4;
                    img[i..i + 3].fill(30);
                }
            }
        }
        // a wide dark block later in the line, so the box is wider than the prefix
        for y in 6..18 {
            for x in 60..90 {
                let i = (y * w + x) * 4;
                img[i..i + 3].fill(30);
            }
        }
        img
    }

    const BG: [u8; 3] = [255, 255, 255];

    #[test]
    fn a_run_of_slashes_read_as_ones_is_put_right() {
        // three slashes: top x + 6 to the right of bottom x, 10 px apart
        let img = render(140, 24, &[(10.0, 4.0), (20.0, 14.0), (30.0, 24.0)]);
        let fixed = fix_slash_prefix(&img, 140, 24, BG, (2.0, 2.0, 132.0, 22.0), "1|1 <summary>");
        assert_eq!(fixed.as_deref(), Some("/// <summary>"));
    }

    #[test]
    fn words_that_start_with_i_or_l_are_not_taken_for_slashes() {
        // "if (hover)": the f leans like a slash; the text must stay as it was
        let img = render(140, 24, &[(10.0, 4.0), (20.0, 14.0)]);
        let b = (2.0, 2.0, 132.0, 22.0);
        assert_eq!(fix_slash_prefix(&img, 140, 24, BG, b, "if (hover)"), None);
        assert_eq!(fix_slash_prefix(&img, 140, 24, BG, b, "i"), None);
        assert_eq!(fix_slash_prefix(&img, 140, 24, BG, b, "Item list"), None);
    }

    #[test]
    fn upright_strokes_stay_what_they_were() {
        let img = render(140, 24, &[(10.0, 10.0), (20.0, 20.0), (30.0, 30.0)]);
        assert_eq!(fix_slash_prefix(&img, 140, 24, BG, (2.0, 2.0, 132.0, 22.0), "III <summary>"), None);
    }

    #[test]
    fn a_line_that_starts_with_a_word_is_left_alone() {
        let img = render(140, 24, &[(10.0, 4.0), (20.0, 14.0)]);
        assert_eq!(fix_slash_prefix(&img, 140, 24, BG, (2.0, 2.0, 132.0, 22.0), "Release the draw"), None);
    }
}
