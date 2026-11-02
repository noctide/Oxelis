//! Engine-independent OCR post-processing: word boxes -> text that keeps the screenshot's layout.
//!
//! This is the Rust port of the layout idea validated in the Python prototype (prototype/layout.py),
//! reduced to what one selection needs: rows by vertical position, indentation and column gaps by
//! horizontal position, blank lines between separated blocks. Any engine can feed it.

/// What the engine's boxes are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutMode {
    /// Boxes are single words (Windows OCR). Punctuation arrives as tiny separate boxes that belong
    /// to the line they sit on, and words that nearly touch are separated by one ordinary space.
    Words,
    /// Boxes are whole lines (PP-OCR). A small box is a line of its own (a lone `{`), and boxes in
    /// the same row are columns or icons, so their horizontal position is kept as it is.
    Lines,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// How sure the engine is about the text (0..1); engines that do not say report 1.
    pub score: f32,
}

/// Display width in character cells: CJK / fullwidth characters take two.
pub fn is_cjk(c: char) -> bool {
    (c as u32) >= 0x2E80 || c == ICON
}

/// Stands in for a picture (a menu icon, a glyph the engine can only guess at). It is two cells
/// wide, like a CJK character, so the text next to it keeps its column whether it is shown or not.
pub const ICON: char = '\u{25A2}';

/// The line as it is displayed or copied: the icon placeholder either shown or blanked out
/// (two spaces, so every other character stays in its column).
/// One piece of a grid line to draw: where it starts (in cells) and what it is.
#[derive(Debug, PartialEq, Eq)]
pub struct GridRun {
    pub col: i32,
    pub text: String,
    /// A wide character (two cells), drawn with the CJK font.
    pub wide: bool,
}

/// Cuts a grid line into pieces that are each positioned by their own cell column: words (runs of
/// narrow characters without spaces) and single wide characters. Spaces are not drawn at all, so
/// indentation and gaps are exact whatever the font does with a space (a line that starts with eight
/// spaces and one that starts with four must differ by four cells).
pub fn grid_runs(line: &str) -> Vec<GridRun> {
    let mut out: Vec<GridRun> = Vec::new();
    let mut col = 0i32;
    let mut word: Option<(i32, String)> = None;
    for ch in line.chars() {
        if is_cjk(ch) {
            if let Some((c, t)) = word.take() {
                out.push(GridRun { col: c, text: t, wide: false });
            }
            out.push(GridRun { col, text: ch.to_string(), wide: true });
            col += 2;
        } else if ch == ' ' || ch == '\t' {
            if let Some((c, t)) = word.take() {
                out.push(GridRun { col: c, text: t, wide: false });
            }
            col += 1;
        } else {
            match word.as_mut() {
                Some((_, t)) => t.push(ch),
                None => word = Some((col, ch.to_string())),
            }
            col += 1;
        }
    }
    if let Some((c, t)) = word {
        out.push(GridRun { col: c, text: t, wide: false });
    }
    out
}

pub fn show_icons(line: &str, show: bool) -> String {
    if show {
        line.to_string()
    } else {
        line.replace(ICON, "  ")
    }
}

fn is_marker(text: &str) -> bool {
    // bullets, dashes and list numbers are text, not pictures
    text.chars().all(|c| matches!(c, '•' | '·' | '-' | '*' | '–' | '—' | '>' | '<' | '›' | '»' | '‹' | '«' | '.' | ')' | '(') || c.is_ascii_digit())
}

/// Turns boxes that are pictures rather than text into the `ICON` placeholder (whole-line boxes
/// only, see `LayoutMode::Lines`):
///  - a one or two character box standing left of a label on the same row, roughly square; a
///    letter or CJK character only counts if another such box sits in the same column (a menu
///    icon column), because on its own it may well be a real one-letter word;
///  - a one or two character box of symbols or noise far right of a label (the arrow of a submenu
///    that the recognizer read as `.M`).
pub fn mark_icons(words: &mut [Word]) {
    let typ = typical_height(words);
    if typ <= 0.0 {
        return;
    }
    let tiny = |w: &Word| {
        let t = w.text.trim();
        let n = t.chars().count();
        (1..=2).contains(&n) && w.w <= 3.5 * w.h.max(typ * 0.6) && !is_marker(t)
    };
    let is_label = |w: &Word| cells(w.text.trim()) >= 3 && w.h >= 0.6 * typ;
    let same_row = |a: &Word, b: &Word| (center(a) - center(b)).abs() <= 0.5 * typ;
    // an arrow is often boxed half a line off its row; it still belongs to the nearest label
    let near_row = |a: &Word, b: &Word| (center(a) - center(b)).abs() <= 0.95 * typ;

    // (index, needs a partner in its column)
    let mut left: Vec<(usize, bool)> = Vec::new();
    let mut right: Vec<(usize, f32)> = Vec::new();
    for (i, w) in words.iter().enumerate() {
        if !tiny(w) {
            continue;
        }
        let t = w.text.trim();
        let after = words.iter().enumerate().any(|(j, l)| {
            j != i && is_label(l) && same_row(w, l) && l.x >= w.x + w.w - 0.2 * typ && l.x - (w.x + w.w) <= 3.0 * typ
        });
        if after {
            // a label right beside it decides: this is the icon of that label, whatever stands to its left
            if w.w <= 1.8 * w.h.max(typ * 0.6) {
                let plain = t.chars().all(|c| c.is_ascii_alphanumeric()) || t.chars().any(|c| (c as u32) >= 0x2E80);
                left.push((i, plain));
            }
            continue;
        }
        let before = words
            .iter()
            .enumerate()
            .filter(|(j, l)| *j != i && is_label(l) && near_row(w, l) && l.x + l.w <= w.x + 0.2 * typ && w.x - (l.x + l.w) >= 1.5 * typ)
            .min_by(|a, b| (center(a.1) - center(w)).abs().total_cmp(&(center(b.1) - center(w)).abs()))
            .map(|(_, l)| center(l));
        if let Some(row_center) = before {
            // only noise or symbols count as a picture there
            if t.chars().any(|c| !c.is_alphanumeric()) {
                right.push((i, row_center));
            }
            continue;
        }
    }
    for (i, row_center) in right {
        words[i].y = row_center - words[i].h / 2.0; // join the row of its label
        words[i].text = ICON.to_string();
    }
    let mut icons: Vec<usize> = Vec::new();
    for &(i, needs_partner) in &left {
        let partner = left.iter().any(|&(j, _)| j != i && (words[j].x - words[i].x).abs() <= 0.6 * typ && (center(&words[j]) - center(&words[i])).abs() > 0.5 * typ);
        if !needs_partner || partner {
            icons.push(i);
        }
    }
    for i in icons {
        words[i].text = ICON.to_string();
    }
}

pub fn cells(s: &str) -> usize {
    s.chars().map(|c| if is_cjk(c) { 2 } else { 1 }).sum()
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

/// A box much smaller than the text around it: punctuation, a dot, an accent. Engines emit these as
/// separate tiny boxes whose centers sit low or high in the line, so they must not decide where
/// rows are.
fn is_small(w: &Word, typical_h: f32) -> bool {
    w.h < 0.6 * typical_h
}

fn typical_height(words: &[Word]) -> f32 {
    let mut hs: Vec<f32> = words.iter().filter(|w| cells(&w.text) >= 2).map(|w| w.h).collect();
    if hs.is_empty() {
        hs = words.iter().map(|w| w.h).collect();
    }
    median(&mut hs).unwrap_or(10.0)
}

/// Groups words into visual rows.
///
/// 1. Words of normal size are grouped by vertical center (within 0.4 of the text height). Overlap
///    based grouping would merge tightly spaced lines; this does not.
/// 2. Small boxes (punctuation) then join the row whose vertical extent contains their center, or
///    the nearest row within one text height, and only form a row of their own when nothing is near.
fn rows(words: &[Word], mode: LayoutMode) -> Vec<Vec<Word>> {
    let ws: Vec<Word> = words.iter().filter(|w| !w.text.trim().is_empty()).cloned().collect();
    if ws.is_empty() {
        return Vec::new();
    }
    let typ = typical_height(&ws);
    let (mut anchors, smalls): (Vec<Word>, Vec<Word>) = match mode {
        LayoutMode::Words => ws.into_iter().partition(|w| !is_small(w, typ)),
        LayoutMode::Lines => (ws, Vec::new()),
    };

    anchors.sort_by(|a, b| center(a).total_cmp(&center(b)));
    let mut out: Vec<Vec<Word>> = Vec::new();
    for w in anchors {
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

    for w in smalls {
        let c = center(&w);
        let spans: Vec<(f32, f32)> = out
            .iter()
            .map(|r| {
                (
                    r.iter().map(|x| x.y).fold(f32::INFINITY, f32::min),
                    r.iter().map(|x| x.y + x.h).fold(f32::NEG_INFINITY, f32::max),
                )
            })
            .collect();
        let inside = spans.iter().position(|(top, bottom)| c >= *top - 0.1 * typ && c <= *bottom + 0.1 * typ);
        let nearest = || {
            out.iter()
                .enumerate()
                .map(|(i, r)| {
                    let mut cs: Vec<f32> = r.iter().map(center).collect();
                    (i, (c - median(&mut cs).unwrap_or(0.0)).abs())
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .filter(|(_, d)| *d <= typ)
                .map(|(i, _)| i)
        };
        match inside.or_else(nearest) {
            Some(i) => out[i].push(w),
            None => out.push(vec![w]),
        }
    }

    out.sort_by(|a, b| row_center(a, typ).total_cmp(&row_center(b, typ)));
    for r in &mut out {
        r.sort_by(|a, b| a.x.total_cmp(&b.x));
    }
    if mode == LayoutMode::Lines {
        out = merge_interleaved(out, typ);
    }
    out
}

/// Two side-by-side columns whose lines are out of step (a menu next to a paragraph, each with its
/// own line pitch) form rows that alternate: paragraph, menu item, paragraph, menu item. Copied out
/// of the original they would stand on the same lines.
///
/// The columns are found as bands of left edges: lines that start at about the same x belong
/// together, and a jump of `BAND_GAP` text heights between neighbouring left edges starts a new
/// band. Code and prose have no such jump, or if they do, no half-line offset to repair. A row joins the output row before it when the two have no band
/// in common and their centres lie within half of the row's own band pitch (the spacing of its
/// column's lines), so the n-th menu item lands on the line of the n-th paragraph line and never
/// two lines of one column share a row.
/// Distance between the left edges of two columns, in text heights, from which they count as separate.
const BAND_GAP: f32 = 5.0;

fn merge_interleaved(rows: Vec<Vec<Word>>, typ: f32) -> Vec<Vec<Word>> {
    // Bands from the left edges of the words: the lines of a column start at about the same x, and
    // another column starts far from them. (Looking at where words *end* does not work: a
    // paragraph line that runs up to a menu beside it would join the two.)
    let mut lefts: Vec<f32> = rows.iter().flatten().map(|w| w.x).collect();
    lefts.sort_by(|a, b| a.total_cmp(b));
    let cuts: Vec<f32> = lefts.windows(2).filter(|p| p[1] - p[0] > BAND_GAP * typ).map(|p| p[1] - 0.5 * typ).collect();
    if cuts.is_empty() {
        return rows;
    }
    let band_of = |w: &Word| cuts.iter().filter(|c| w.x >= **c).count();
    let bands = cuts.len() + 1;
    let center_of = |r: &[Word]| -> f32 {
        let mut cs: Vec<f32> = r.iter().map(center).collect();
        median(&mut cs).unwrap_or(0.0)
    };
    let row_bands = |r: &[Word]| -> Vec<usize> {
        let mut v: Vec<usize> = r.iter().map(&band_of).collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    // line pitch of each band: the median spacing of its own rows
    let pitch_of = |band: usize| -> f32 {
        let cs: Vec<f32> = rows.iter().filter(|r| row_bands(r).contains(&band)).map(|r| center_of(r)).collect();
        let mut d: Vec<f32> = cs.windows(2).map(|p| p[1] - p[0]).filter(|d| *d > 0.2 * typ).collect();
        median(&mut d).unwrap_or(1.3 * typ)
    };
    let pitches: Vec<f32> = (0..bands).map(pitch_of).collect();

    // Walk down the rows; a row joins the output row before it when they share no band and their
    // centres are within three quarters of the line pitch of the row's own column. Pairing in
    // reading order keeps the n-th menu item with the n-th paragraph line, however the half-line
    // offsets round (a nearest-first matching drifts by one line in the middle of the list).
    let mut out: Vec<Vec<Word>> = Vec::new();
    let mut anchor_center = 0.0;
    for row in rows {
        let mine = row_bands(&row);
        if let Some(prev) = out.last_mut() {
            let theirs = row_bands(prev);
            let disjoint = mine.iter().all(|b| !theirs.contains(b));
            let pitch = mine.iter().map(|&b| pitches[b]).fold(0.0, f32::max);
            if disjoint && (center_of(&row) - anchor_center).abs() <= 0.75 * pitch {
                prev.extend(row);
                // the row's words must stay in reading order, whichever of the two came first
                prev.sort_by(|a, b| a.x.total_cmp(&b.x));
                continue;
            }
        }
        anchor_center = center_of(&row);
        out.push(row);
    }
    out
}

/// Vertical center of a row, taken from its normal-sized words only.
fn row_center(row: &[Word], typical_h: f32) -> f32 {
    let mut cs: Vec<f32> = row.iter().filter(|w| !is_small(w, typical_h)).map(center).collect();
    if cs.is_empty() {
        cs = row.iter().map(center).collect();
    }
    median(&mut cs).unwrap_or(0.0)
}

/// Where a box is anchored on the column grid.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Anchor {
    /// Its left edge sits at this x.
    Left(f32),
    /// Its right edge sits at this x (a right-aligned column such as menu shortcuts).
    Right(f32),
}

/// Chains values that are no further apart than `tol` into groups; returns, for every input index, the
/// size of its group and the group's median.
fn cluster(values: &[f32], tol: f32) -> Vec<(usize, f32)> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|&a, &b| values[a].total_cmp(&values[b]));
    let mut out = vec![(1usize, 0.0f32); values.len()];
    let mut start = 0;
    while start < order.len() {
        let mut end = start + 1;
        while end < order.len() && values[order[end]] - values[order[end - 1]] <= tol {
            end += 1;
        }
        let mut group: Vec<f32> = order[start..end].iter().map(|&i| values[i]).collect();
        let med = median(&mut group).unwrap_or(0.0);
        for &i in &order[start..end] {
            out[i] = (end - start, med);
        }
        start = end;
    }
    out
}

/// Snaps boxes onto a grid of columns. The detector's boxes jitter by a few pixels (measured: the
/// labels of one menu column start anywhere between x = 1243 and 1247) while a character is about
/// 9 px wide, so rounding every box on its own puts neighbours in a column on different cells.
/// Boxes whose left edges are close share one column; a column of at least three boxes with the
/// same right edge (shortcuts, prices) is aligned by that edge instead.
fn anchors(rows: &[Vec<Word>], cw: f32, mode: LayoutMode) -> Vec<Vec<Anchor>> {
    if mode == LayoutMode::Words {
        return rows.iter().map(|r| r.iter().map(|w| Anchor::Left(w.x)).collect()).collect();
    }
    let tol = (0.6 * cw).max(3.0);
    let flat: Vec<&Word> = rows.iter().flatten().collect();
    let left = cluster(&flat.iter().map(|w| w.x).collect::<Vec<_>>(), tol);
    let right = cluster(&flat.iter().map(|w| w.x + w.w).collect::<Vec<_>>(), tol);
    let mut k = 0;
    rows.iter()
        .map(|r| {
            r.iter()
                .map(|w| {
                    let (l, rt) = (left[k], right[k]);
                    k += 1;
                    if l.0 >= 2 && l.0 >= rt.0 {
                        Anchor::Left(l.1)
                    } else if rt.0 >= 3 {
                        Anchor::Right(rt.1)
                    } else {
                        Anchor::Left(w.x)
                    }
                })
                .collect()
        })
        .collect()
}

/// A stretch of a line the engine was not sure about: first cell, end cell (exclusive), score.
pub type Mark = (usize, usize, f32);

/// Scores below this are shown as uncertain.
pub const DOUBTFUL: f32 = 0.93;

/// Rebuilds the text with the original indentation, column gaps and block separation.
pub fn layout(words: &[Word], mode: LayoutMode) -> Vec<String> {
    layout_marked(words, mode).0
}

/// Like `layout`, and says per line which stretches (in character cells) were read with a score
/// below `DOUBTFUL`, so the display can colour them.
pub fn layout_marked(words: &[Word], mode: LayoutMode) -> (Vec<String>, Vec<Vec<Mark>>) {
    let rows = rows(words, mode);
    if rows.is_empty() {
        return (Vec::new(), Vec::new());
    }
    // average character width, from words long enough to be representative
    let mut per_char: Vec<f32> =
        rows.iter().flatten().filter(|w| cells(&w.text) >= 3).map(|w| w.w / cells(&w.text) as f32).collect();
    let cw = median(&mut per_char).unwrap_or_else(|| {
        let mut hs: Vec<f32> = rows.iter().flatten().map(|w| w.h * 0.55).collect();
        median(&mut hs).unwrap_or(8.0)
    });
    let cw = cw.max(1.0);
    let grid = anchors(&rows, cw, mode);
    let x_min = rows
        .iter()
        .zip(&grid)
        .flat_map(|(r, a)| r.iter().zip(a))
        .map(|(w, a)| match a {
            Anchor::Left(x) => *x,
            Anchor::Right(xe) => xe - w.w,
        })
        .fold(f32::INFINITY, f32::min);

    // line pitch: the spacing of ordinary consecutive lines
    let typ = typical_height(&rows.iter().flatten().cloned().collect::<Vec<_>>());
    let centers: Vec<f32> = rows.iter().map(|r| row_center(r, typ)).collect();
    let diffs: Vec<f32> = centers.windows(2).map(|p| p[1] - p[0]).filter(|d| *d > 0.0).collect();
    let pitch = if diffs.len() >= 2 {
        // The *normal* spacing, not the overall median: with a few rows the median can land on a
        // block gap. Take the typical value among the spacings close to the smallest one.
        let smallest = diffs.iter().cloned().fold(f32::INFINITY, f32::min);
        let mut normal: Vec<f32> = diffs.iter().cloned().filter(|d| *d <= 1.5 * smallest).collect();
        // Whole-line boxes (Lines) are as tall as the glyphs, not the line pitch, so the guard
        // against jittery tiny spacings must be looser there than for word boxes.
        let floor = if mode == LayoutMode::Lines { 0.85 * typ } else { typ };
        median(&mut normal).unwrap_or(1.3 * typ).max(floor)
    } else {
        1.3 * typ // too few rows to measure: derive it from the text height
    };
    let pitch = Some(pitch);

    let mut out: Vec<String> = Vec::new();
    let mut marks: Vec<Vec<Mark>> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        if let (Some(pitch), true) = (pitch, i > 0) {
            // a gap of about two pitches or more means a separate block: keep one blank line
            if centers[i] - centers[i - 1] >= 1.8 * pitch {
                out.push(String::new());
                marks.push(Vec::new());
            }
        }
        let mut line_marks: Vec<Mark> = Vec::new();
        let mut line = String::new();
        let mut prev_end: Option<f32> = None;
        for (w, anchor) in row.iter().zip(&grid[i]) {
            let text = w.text.trim();
            let used = cells(&line);
            let want = match anchor {
                Anchor::Left(x) => ((x - x_min) / cw).round().max(0.0) as usize,
                // right-aligned: the end column is shared, the start follows from the text's own width
                Anchor::Right(xe) => (((xe - x_min) / cw).round().max(0.0) as usize).saturating_sub(cells(text)),
            };
            match prev_end {
                // close to the previous word: an ordinary space, however the columns round.
                // Chinese characters touch each other: no space between two of them.
                Some(end) if mode == LayoutMode::Words && w.x - end <= 1.6 * cw => {
                    let both_cjk = line.chars().last().is_some_and(is_cjk) && text.chars().next().is_some_and(is_cjk);
                    if !both_cjk {
                        line.push(' ');
                    }
                }
                // far away: reproduce the gap (a column, an indent), at least one space
                _ => {
                    let col = if want > used { want } else if line.is_empty() { 0 } else { used + 1 };
                    line.extend(std::iter::repeat_n(' ', col - used));
                }
            }
            let start = cells(&line);
            line.push_str(text);
            if w.score < DOUBTFUL && text != ICON.to_string() {
                line_marks.push((start, cells(&line), w.score));
            }
            prev_end = Some(w.x + w.w);
        }
        out.push(line);
        marks.push(line_marks);
    }
    (out, marks)
}

fn overlaps(a: &Word, b: &Word) -> bool {
    let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    if w <= 0.0 || h <= 0.0 {
        return false;
    }
    let smaller = (a.w * a.h).min(b.w * b.h).max(1.0);
    w * h / smaller > 0.3
}

/// Combines a Latin-script engine (English) with a Chinese engine, because an engine reads only its
/// own language: the English one skips Chinese, the Chinese one garbles English.
///
/// Everything the English engine returns without CJK characters is kept. A word from the Chinese
/// engine is kept only if it contains CJK characters *and* does not sit on a word the English
/// engine already read: where English is really there, a stray "毛" from the Chinese engine must
/// not replace "4.6%". Latin words from the Chinese engine are ignored.
pub fn merge_languages(en: Vec<Word>, zh: Vec<Word>) -> Vec<Word> {
    let mut out: Vec<Word> = en.into_iter().filter(|w| !w.text.chars().any(is_cjk)).collect();
    let latin = out.len();
    let extra: Vec<Word> = zh
        .into_iter()
        .filter(|w| w.text.chars().any(is_cjk))
        .filter(|w| !out[..latin].iter().any(|e| overlaps(e, w)))
        .collect();
    out.extend(extra);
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
        Word { text: text.to_string(), x, y, w: 10.0 * text.chars().count() as f32, h: 20.0, score: 1.0 }
    }

    #[test]
    fn empty_input_gives_no_lines() {
        assert!(layout(&[], LayoutMode::Words).is_empty());
        assert!(layout(&[word("  ", 0.0, 0.0)], LayoutMode::Words).is_empty());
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
        let out = layout(&words, LayoutMode::Words);
        assert_eq!(out[0], "fn main()");
        assert_eq!(out[1], "    let x = 1;"); // 40 px = 4 columns of indentation
        assert_eq!(out[2], "        if x"); // 80 px = 8 columns
    }

    #[test]
    fn ordinary_sentence_keeps_single_spaces_despite_rounding() {
        // proportional text: gaps of 5-8 px between words, which are less than one char width
        let words = [word("Press", 10.0, 0.0), word("the", 67.0, 0.0), word("global", 98.0, 0.0), word("hotkey", 163.0, 0.0)];
        assert_eq!(layout(&words, LayoutMode::Words), vec!["Press the global hotkey"]);
    }

    #[test]
    fn wide_gap_becomes_a_column() {
        // a menu label and its right-aligned shortcut
        let words = [word("New", 0.0, 0.0), word("tab", 40.0, 0.0), word("Ctrl+T", 300.0, 0.0)];
        let out = layout(&words, LayoutMode::Words);
        assert_eq!(out.len(), 1);
        assert!(out[0].starts_with("New tab"));
        assert!(out[0].ends_with("Ctrl+T"));
        assert_eq!(out[0].find("Ctrl+T"), Some(30)); // 300 px / 10 px per column
    }

    #[test]
    fn rows_are_split_by_vertical_position_not_by_overlap() {
        // two lines only 22 px apart (text height 20): must stay two lines
        let words = [word("first", 0.0, 0.0), word("second", 0.0, 22.0)];
        assert_eq!(layout(&words, LayoutMode::Words), vec!["first", "second"]);
    }

    #[test]
    fn separated_blocks_keep_one_blank_line() {
        let words = [word("one", 0.0, 0.0), word("two", 0.0, 30.0), word("three", 0.0, 120.0)];
        assert_eq!(layout(&words, LayoutMode::Words), vec!["one", "two", "", "three"]);
    }

    #[test]
    fn side_by_side_columns_share_a_row() {
        let words = [
            word("Home", 0.0, 0.0),
            word("Getting", 300.0, 2.0),
            word("Settings", 0.0, 30.0),
            word("Started", 380.0, 32.0),
        ];
        let out = layout(&words, LayoutMode::Words);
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

    // --- regressions from the first Windows run -------------------------------------------

    /// Engines emit punctuation as very small boxes whose centers sit low in the line.
    fn tiny(text: &str, x: f32, y: f32) -> Word {
        Word { text: text.to_string(), x, y, w: 5.0, h: 6.0, score: 1.0 }
    }

    #[test]
    fn punctuation_boxes_stay_on_their_text_row() {
        // line height 20; the ';' box (6 px tall) has its center at y = 15, 5 px below the row center
        let words = [word("Draw(device)", 0.0, 0.0), tiny(";", 125.0, 12.0), word("next", 0.0, 25.0)];
        assert_eq!(layout(&words, LayoutMode::Words), vec!["Draw(device) ;", "next"]);
    }

    #[test]
    fn stray_small_boxes_do_not_turn_every_line_gap_into_a_blank_line() {
        // evenly spaced lines (25 px) where every line carries a low punctuation box. With the
        // small boxes counted as rows the "normal" spacing collapsed to ~5 px and every real gap
        // looked like a paragraph break.
        let mut words = Vec::new();
        for i in 0..5 {
            let y = 25.0 * i as f32;
            words.push(word("statement", 0.0, y));
            words.push(tiny(";", 95.0, y + 12.0));
        }
        let out = layout(&words, LayoutMode::Words);
        assert_eq!(out.len(), 5, "{out:?}");
        assert!(out.iter().all(|l| !l.is_empty()), "{out:?}");
    }

    #[test]
    fn a_small_box_far_from_any_row_still_gets_a_row_of_its_own() {
        let words = [word("text", 0.0, 0.0), tiny(".", 0.0, 200.0)];
        assert_eq!(layout(&words, LayoutMode::Words).len(), 3); // text, blank, "."
    }

    fn cjk(text: &str, x: f32, y: f32) -> Word {
        Word { text: text.to_string(), x, y, w: 16.0 * text.chars().count() as f32, h: 20.0, score: 1.0 }
    }

    #[test]
    fn adjacent_chinese_characters_are_not_separated_by_spaces() {
        let words = [cjk("精", 0.0, 0.0), cjk("度", 18.0, 0.0), cjk("提", 36.0, 0.0), cjk("升", 54.0, 0.0)];
        assert_eq!(layout(&words, LayoutMode::Words), vec!["精度提升"]);
    }

    #[test]
    fn chinese_next_to_latin_keeps_one_space() {
        let words = [word("medium", 0.0, 0.0), cjk("档", 66.0, 0.0), cjk("相", 84.0, 0.0)];
        assert_eq!(layout(&words, LayoutMode::Words), vec!["medium 档相"]);
    }

    #[test]
    fn chinese_punctuation_boxes_join_their_line() {
        // a small ideographic comma that sits low, as in the screenshot
        let words = [cjk("精度", 0.0, 0.0), tiny("、", 36.0, 13.0), cjk("速度", 44.0, 0.0), word("next", 0.0, 25.0)];
        assert_eq!(layout(&words, LayoutMode::Words), vec!["精度、速度", "next"]);
    }

    // --- merging the English and the Chinese engine ----------------------------------------

    #[test]
    fn english_text_ignores_the_chinese_engines_garbage() {
        let en = [word("achieves", 0.0, 0.0), word("4.6%", 100.0, 0.0)];
        // the Chinese engine misreads "4.6%" as a stray CJK character on the same spot
        let zh = [Word { text: "毛".into(), x: 100.0, y: 0.0, w: 16.0, h: 20.0, score: 1.0 }];
        assert_eq!(merge_languages(en.to_vec(), zh.to_vec()), en.to_vec());
    }

    #[test]
    fn chinese_text_comes_from_the_chinese_engine() {
        let en: [Word; 0] = []; // the English engine reads nothing where there is only Chinese
        let zh = [cjk("精度", 0.0, 0.0), cjk("提升", 40.0, 0.0)];
        assert_eq!(merge_languages(en.to_vec(), zh.to_vec()), zh.to_vec());
    }

    #[test]
    fn mixed_line_takes_latin_from_one_engine_and_chinese_from_the_other() {
        let en = [word("medium", 0.0, 0.0), word("PP-OCRv5", 100.0, 0.0)];
        let zh = [cjk("档相比", 66.0, 0.0), word("medium", 0.0, 0.0)]; // Latin from zh must be ignored
        let merged = merge_languages(en.to_vec(), zh.to_vec());
        let texts: Vec<&str> = merged.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, vec!["medium", "PP-OCRv5", "档相比"]);
    }

    // --- real Windows.Media.Ocr output (captured on a Windows machine, see prototype/winocr_out) ---

    fn real_words(name: &str, lang: &str) -> Vec<Word> {
        let path = format!("{}/../../prototype/winocr_out/{name}.{lang}.json", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap();
        let mut out = Vec::new();
        for line in v["lines"].as_array().unwrap() {
            // PowerShell's ConvertTo-Json turns a one-element array into a bare object
            let words = match &line["words"] {
                serde_json::Value::Array(a) => a.clone(),
                single => vec![single.clone()],
            };
            for w in words {
                out.push(Word {
                    text: w["t"].as_str().unwrap().to_string(),
                    x: w["x"].as_f64().unwrap() as f32,
                    y: w["y"].as_f64().unwrap() as f32,
                    w: w["w"].as_f64().unwrap() as f32,
                    h: w["h"].as_f64().unwrap() as f32,
                    score: 1.0,
                });
            }
        }
        out
    }

    fn ppocr_words(name: &str) -> Vec<Word> {
        let path = format!("{}/../../prototype/ppocr_out/{name}.json", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        v.as_array()
            .unwrap()
            .iter()
            .map(|b| Word {
                text: b["text"].as_str().unwrap().to_string(),
                x: b["x"].as_f64().unwrap() as f32,
                y: b["y"].as_f64().unwrap() as f32,
                w: b["w"].as_f64().unwrap() as f32,
                h: b["h"].as_f64().unwrap() as f32,
                score: b["score"].as_f64().unwrap_or(1.0) as f32,
            })
            .collect()
    }

    #[test]
    fn real_ppocr_code_keeps_the_blank_line_between_methods() {
        let out = layout(&ppocr_words("user_code"), LayoutMode::Lines);
        println!("{}", out.join("\n"));
        let close = out.iter().position(|l| l == "}").expect("closing brace of Redraw");
        assert!(out[close + 1].is_empty(), "blank line after the first method:\n{}", out.join("\n"));
        assert!(out[close + 2].starts_with("private void Draw"));
    }

    #[test]
    fn real_ppocr_menu_noise_beside_labels_becomes_icon_placeholders() {
        let mut words = ppocr_words("user_menu");
        mark_icons(&mut words);
        let out = layout(&words, LayoutMode::Lines);
        println!("{}", out.join("\n"));
        // the labels survive, in one column
        let col = |label: &str| out.iter().find(|l| l.contains(label)).map(|l| l.find(label).unwrap()).unwrap();
        assert_eq!(col("Search this tab"), col("Translate..."));
        assert_eq!(col("Search this tab"), col("More tools"));
        // the noise to the right of the menu ("· M", ".M", ":8") is no text any more
        assert!(!out.iter().any(|l| l.contains(".M") || l.contains(":8") || l.contains('業')), "{}", out.join("\n"));
    }

    #[test]
    fn real_ppocr_full_menu_has_one_label_column_and_one_icon_column() {
        let mut words = ppocr_words("user_menu_full");
        mark_icons(&mut words);
        let out = layout(&words, LayoutMode::Lines);
        println!("{}", out.join("\n"));
        let col = |label: &str| out.iter().find(|l| l.contains(label)).map(|l| cells(&l[..l.find(label).unwrap()])).unwrap();
        let labels = ["New tab", "New window", "Passwords and autofill", "History", "Downloads", "Bookmarks and lists", "Tab groups", "Extensions", "Zoom", "Print...", "Search this tab"];
        let first = col(labels[0]);
        for l in labels {
            assert_eq!(col(l), first, "{l} is not in the label column:\n{}", out.join("\n"));
        }
        // the icons of those rows stand in front of the labels, in one column
        let icon_cols: Vec<usize> = out.iter().filter_map(|l| l.find(ICON).map(|i| cells(&l[..i]))).collect();
        assert!(icon_cols.len() >= 8, "{} icons", icon_cols.len());
        assert!(icon_cols.iter().filter(|&&c| c == 0).count() >= 8, "icons not in one column: {icon_cols:?}");
    }

    #[test]
    fn real_ppocr_menu_beside_a_paragraph_shares_its_lines() {
        let mut words = ppocr_words("user_wide");
        mark_icons(&mut words);
        let out = layout(&words, LayoutMode::Lines);
        println!("{}", out.join("\n"));
        let line_of = |s: &str| out.iter().position(|l| l.contains(s)).unwrap_or_else(|| panic!("{s} missing:\n{}", out.join("\n")));
        assert_eq!(line_of("Print"), line_of("Capture a scrolling"));
        assert_eq!(line_of("Search this tab"), line_of("Crop pinned"));
        assert!(out.len() <= 8, "{} lines:\n{}", out.len(), out.join("\n"));
    }

    #[test]
    fn a_merged_row_keeps_left_to_right_order_whichever_row_came_first() {
        // the menu item (right) is a little higher than the paragraph line (left): it is the first row
        let w = vec![line("Cast, save, and share", 500.0, 0.0, 150.0, 18.0), line("second line of the bullet", 0.0, 10.0, 300.0, 18.0)];
        let out = layout(&w, LayoutMode::Lines);
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(out[0].find("second").unwrap() < out[0].find("Cast").unwrap(), "{out:?}");
    }

    #[test]
    fn grid_runs_keep_the_indentation_and_never_draw_spaces() {
        let r = grid_runs("        device.Resize(w, h);");
        assert_eq!(r.iter().map(|g| (g.col, g.text.as_str())).collect::<Vec<_>>(), vec![(8, "device.Resize(w,"), (25, "h);")]);
        let four = grid_runs("    return;");
        assert_eq!(four[0].col, 4, "four spaces are four cells, eight are eight");
        let mixed = grid_runs("a 释放b  c");
        assert_eq!(mixed.iter().map(|g| (g.col, g.text.as_str(), g.wide)).collect::<Vec<_>>(), vec![(0, "a", false), (2, "释", true), (4, "放", true), (6, "b", false), (9, "c", false)]);
        assert!(grid_runs("   ").is_empty() && grid_runs("").is_empty());
        // the columns agree with the cell count of the whole line
        let line = "  x 你好  y";
        assert_eq!(grid_runs(line).last().map(|g| g.col + 1), Some(cells(line) as i32));
    }

    #[test]
    fn doubtful_words_are_marked_by_cell_range() {
        let mut sure = line("var x = 1;", 0.0, 0.0, 100.0, 20.0);
        let mut unsure = line("renderTarget", 200.0, 0.0, 120.0, 20.0);
        sure.score = 0.99;
        unsure.score = 0.7;
        let (lines, marks) = layout_marked(&[sure, unsure], LayoutMode::Lines);
        assert_eq!(lines.len(), 1);
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].len(), 1);
        let (c0, c1, score) = marks[0][0];
        assert_eq!(&lines[0][c0..c1], "renderTarget");
        assert_eq!(score, 0.7);
    }

    #[test]
    fn real_ppocr_paragraph_and_menu_share_every_line() {
        for name in ["user_wide2", "user_wide3"] {
            let mut words = ppocr_words(name);
            mark_icons(&mut words);
            let out = layout(&words, LayoutMode::Lines);
            println!("{name}\n{}", out.join("\n"));
            let line_of = |s: &str| out.iter().position(|l| l.contains(s)).unwrap_or_else(|| panic!("{s} missing in {name}:\n{}", out.join("\n")));
            assert_eq!(line_of("Print"), line_of("Capture a scrolling"), "{name}:\n{}", out.join("\n"));
            assert_eq!(line_of("Search this tab"), line_of("Crop pinned"), "{name}:\n{}", out.join("\n"));
            assert_eq!(line_of("Find and edit"), line_of("Open images"), "{name}:\n{}", out.join("\n"));
            // an icon stands on the line of its label, not on the line above
            let label_line = &out[line_of("Search this tab")];
            assert!(label_line.contains(ICON), "{name}: no icon with its label:\n{}", out.join("\n"));
        }
    }

    #[test]
    fn real_ppocr_text_translates_block_by_block_and_lines_up() {
        use oxelis_translate::{translate_lines, EchoEngine};
        for name in ["user_wide2", "user_wide3", "user_code2", "user_menu_full"] {
            let mut words = ppocr_words(name);
            mark_icons(&mut words);
            let lines = layout(&words, LayoutMode::Lines);
            let out = translate_lines(&lines, "zh-CN", &mut EchoEngine, 200).unwrap();
            if std::env::var_os("OXELIS_DEBUG_BLOCKS").is_some() {
                for b in oxelis_translate::split(&lines, "zh-CN") {
                    println!("  block line {} x{} col {} translate={} {:?}", b.first_line, b.lines, b.col, b.translate, b.text.chars().take(60).collect::<String>());
                }
            }
            println!("== {name}\n{}", out.join("\n"));
            assert!(!out.is_empty(), "{name}");
        }
        // the menu next to the paragraph: every entry translated on the row of its original
        let mut words = ppocr_words("user_wide3");
        mark_icons(&mut words);
        let lines = layout(&words, LayoutMode::Lines);
        let out = translate_lines(&lines, "zh-CN", &mut EchoEngine, 200).unwrap();
        let row = |s: &str| out.iter().position(|r| r.contains(s)).unwrap_or_else(|| panic!("{s} missing:\n{}", out.join("\n")));
        assert_eq!(row("Search this tab"), lines.iter().position(|l| l.contains("Search this tab")).unwrap());
        // the Chinese half of the bilingual bullets is not translated again
        assert!(!out.iter().any(|r| r.contains("支持滚动区域截图")), "{}", out.join("\n"));
    }

    #[test]
    fn a_menu_half_a_line_off_a_paragraph_pairs_up_line_by_line() {
        // paragraph lines every 28 px, menu items every 28 px, half a line lower
        let mut w = Vec::new();
        for i in 0..5 {
            w.push(line(&format!("paragraph line number {i}"), 0.0, i as f32 * 28.0, 900.0, 20.0));
            w.push(line(&format!("Menu item {i}"), 1000.0, i as f32 * 28.0 + 14.0, 120.0, 20.0));
        }
        let out = layout(&w, LayoutMode::Lines);
        assert_eq!(out.len(), 5, "{out:?}");
        for (i, l) in out.iter().enumerate() {
            assert!(l.contains(&format!("number {i}")) && l.contains(&format!("Menu item {i}")), "{l}");
        }
    }

    #[test]
    fn code_with_a_short_line_before_a_deep_indent_stays_on_separate_lines() {
        let w = vec![
            line("}", 0.0, 0.0, 10.0, 20.0),
            line("        deep_call(argument);", 80.0, 19.5, 230.0, 20.0),
            line("    other();", 40.0, 39.0, 110.0, 20.0),
        ];
        assert_eq!(layout(&w, LayoutMode::Lines).len(), 3);
    }

    #[test]
    fn a_single_column_is_never_merged_across_lines() {
        // a short line followed by an indented one far to the right must stay two lines
        let w = vec![line("fn f()", 0.0, 0.0, 60.0, 20.0), line("let value = compute(arguments);", 200.0, 20.0, 300.0, 20.0)];
        assert_eq!(layout(&w, LayoutMode::Lines).len(), 2);
    }

    #[test]
    fn a_lone_letter_left_of_a_label_is_an_icon_only_in_an_icon_column() {
        let label = |t: &str, y: f32| line(t, 40.0, y, 120.0, 18.0);
        // two letters in one column left of two labels: icons
        let mut both = vec![line("C", 10.0, 0.0, 14.0, 18.0), label("Cast, save", 0.0), line("F", 10.0, 24.0, 14.0, 18.0), label("Find and edit", 24.0)];
        mark_icons(&mut both);
        assert_eq!((both[0].text.as_str(), both[2].text.as_str()), ("\u{25A2}", "\u{25A2}"));
        // one letter alone could be a word ("A list")
        let mut single = vec![line("A", 10.0, 0.0, 14.0, 18.0), label("list of things", 0.0)];
        mark_icons(&mut single);
        assert_eq!(single[0].text, "A");
    }

    #[test]
    fn bullets_and_numbers_are_never_icons() {
        let mut w = vec![line("•", 10.0, 0.0, 12.0, 18.0), line("Pin a live view", 40.0, 0.0, 200.0, 18.0), line("1.", 10.0, 24.0, 16.0, 18.0), line("Second item", 40.0, 24.0, 120.0, 18.0)];
        mark_icons(&mut w);
        assert_eq!((w[0].text.as_str(), w[2].text.as_str()), ("•", "1."));
    }

    #[test]
    fn hidden_icons_keep_their_two_cells() {
        let line = format!("{}Print", ICON);
        assert_eq!(show_icons(&line, true), line);
        assert_eq!(show_icons(&line, false), "  Print");
        assert_eq!(cells(&line), cells(&show_icons(&line, false)));
    }

    #[test]
    fn real_chrome_menu_keeps_label_and_shortcut_on_one_row() {
        let out = layout(&real_words("chrome", "en-US"), LayoutMode::Words);
        println!("{}", out.join("\n"));
        let new_tab = out.iter().find(|l| l.starts_with("New tab")).expect("New tab row");
        assert!(new_tab.trim_end().ends_with("Ctrl+T"), "{new_tab:?}");
        assert!(out.iter().any(|l| l.starts_with("Tab groups")));
    }

    #[test]
    fn real_code_has_no_blank_line_between_consecutive_lines() {
        let out = layout(&real_words("code", "en-US"), LayoutMode::Words);
        println!("{}", out.join("\n"));
        // the screenshot shows 13 numbered lines; the engine reads most of them. Whatever it
        // misses may leave a gap, but it must not put a blank line between every pair of lines.
        let blanks = out.iter().filter(|l| l.trim().is_empty()).count();
        let texts = out.iter().filter(|l| !l.trim().is_empty()).count();
        assert!(texts >= 8, "{texts} text lines");
        assert!(blanks * 2 <= texts, "{blanks} blank vs {texts} text lines:\n{}", out.join("\n"));
    }

    #[test]
    fn real_chinese_text_has_no_spaces_between_characters() {
        let out = layout(&real_words("params", "zh-Hans-CN"), LayoutMode::Words);
        println!("{}", out.join("\n"));
        let joined = out.join("\n");
        assert!(joined.contains("实现截图"), "{joined}");
        assert!(joined.contains("标准答案图"), "{joined}");
    }

    // --- whole-line engines (PP-OCR) ---------------------------------------------------------

    fn line(text: &str, x: f32, y: f32, w: f32, h: f32) -> Word {
        Word { text: text.to_string(), x, y, w, h, score: 1.0 }
    }

    #[test]
    fn a_small_box_is_a_line_of_its_own_in_line_mode() {
        // a lone "{" (10 x 12 px) between two code lines, as PP-OCR returns it; 9 px per character,
        // the second line indented by four characters
        let boxes = [
            line("public void Resize(GraphicsDevice device)", 2.0, 25.0, 369.0, 22.0),
            line("{", 6.0, 49.0, 10.0, 12.0),
            line("ReleaseDrawResources();", 38.0, 65.0, 207.0, 19.0),
        ];
        assert_eq!(
            layout(&boxes, LayoutMode::Lines),
            vec!["public void Resize(GraphicsDevice device)", "{", "    ReleaseDrawResources();"]
        );
        // the word mode treats the same box as punctuation of the nearest line: that is the bug
        // this mode exists to avoid
        assert_eq!(layout(&boxes, LayoutMode::Words).len(), 2);
    }

    #[test]
    fn menu_icons_do_not_shift_their_labels_in_line_mode() {
        // every label starts at x = 56; some rows also have an icon box at x = 25..45
        let boxes = [
            line("New tab", 56.0, 20.0, 60.0, 18.0),
            line("Downloads", 56.0, 50.0, 80.0, 18.0),
            line("C", 25.0, 49.0, 20.0, 20.0), // the icon of that row
            line("Extensions", 56.0, 80.0, 90.0, 18.0),
        ];
        let out = layout(&boxes, LayoutMode::Lines);
        let col = |s: &str, needle: &str| s.find(needle).unwrap();
        assert_eq!(col(&out[0], "New tab"), col(&out[1], "Downloads"));
        assert_eq!(col(&out[0], "New tab"), col(&out[2], "Extensions"));
        assert!(out[1].starts_with('C'), "{:?}", out[1]);
    }

    #[test]
    fn nearby_boxes_in_line_mode_keep_their_gap() {
        // 5 px per character; the second box starts 8 px (1.6 characters) after the first ends.
        // Word mode treats that as an ordinary space, line mode keeps the position: column 6.
        let boxes = [line("Name", 0.0, 0.0, 20.0, 20.0), line("Version", 28.0, 0.0, 35.0, 20.0)];
        assert_eq!(layout(&boxes, LayoutMode::Lines), vec!["Name  Version"]);
        assert_eq!(layout(&boxes, LayoutMode::Words), vec!["Name Version"]);
    }

    // --- the grid: boxes that are in one column share one ---------------------------------------

    /// The right-hand menu of the user's bilingual screenshot, as the detector returned it
    /// (x, y, w, h): the left edges of the labels jitter between 1243 and 1247.
    fn menu_boxes() -> Vec<Word> {
        vec![
            line("Print..", 1244.0, 12.0, 46.0, 22.0),
            line("Ctrl+P", 1472.0, 12.0, 43.0, 22.0),
            line("Search this tab with Search Mode", 1244.0, 39.0, 188.0, 24.0),
            line("Translate.", 1247.0, 67.0, 65.0, 24.0),
            line("回", 1217.0, 93.0, 30.0, 27.0), // the icon of the row below, overlapping its label
            line("Find and edit", 1243.0, 95.0, 87.0, 24.0),
            line("Cast, save, and share", 1245.0, 123.0, 124.0, 24.0),
        ]
    }

    #[test]
    fn labels_of_one_menu_column_start_in_the_same_cell() {
        let out = layout(&menu_boxes(), LayoutMode::Lines);
        let starts: Vec<usize> = ["Print..", "Search", "Translate.", "Find", "Cast"]
            .iter()
            .map(|label| {
                let row = out.iter().find(|l| l.contains(label)).unwrap_or_else(|| panic!("{label} in {out:?}"));
                // in cells, not characters: the icon "回" is one character but two cells wide
                cells(&row[..row.find(label).unwrap()])
            })
            .collect();
        assert!(starts.iter().all(|s| *s == starts[0]), "{starts:?}\n{}", out.join("\n"));
    }

    #[test]
    fn right_aligned_shortcuts_end_in_the_same_cell() {
        let boxes = [
            line("New tab", 60.0, 0.0, 60.0, 20.0),
            line("Ctrl+T", 300.0, 0.0, 54.0, 20.0),
            line("New incognito window", 60.0, 30.0, 180.0, 20.0),
            line("Ctrl+Shift+N", 282.0, 30.0, 72.0, 20.0),
            line("Downloads", 60.0, 60.0, 81.0, 20.0),
            line("Ctrl+J", 311.0, 60.0, 43.0, 20.0),
        ];
        let out = layout(&boxes, LayoutMode::Lines);
        let ends: Vec<usize> = out.iter().map(|l| l.chars().count()).collect();
        assert!(ends.iter().all(|e| *e == ends[0]), "{ends:?}\n{}", out.join("\n"));
    }

    #[test]
    fn different_indents_are_not_merged_into_one_column() {
        // code with a 4-character indent (36 px at 9 px per character) must keep its levels
        let boxes = [
            line("fn main() {", 0.0, 0.0, 99.0, 20.0),
            line("let x = 1;", 36.0, 30.0, 90.0, 20.0),
            line("if x {", 36.0, 60.0, 54.0, 20.0),
            line("y();", 72.0, 90.0, 36.0, 20.0),
        ];
        let out = layout(&boxes, LayoutMode::Lines);
        assert_eq!(out, vec!["fn main() {", "    let x = 1;", "    if x {", "        y();"]);
    }

    #[test]
    fn a_box_with_no_partner_keeps_its_own_position() {
        let boxes = [line("alone", 100.0, 0.0, 45.0, 20.0), line("other row", 0.0, 30.0, 81.0, 20.0)];
        let out = layout(&boxes, LayoutMode::Lines);
        assert_eq!(out[0].find("alone"), Some(11)); // 100 px / 9 px per character
    }

    #[test]
    fn clustering_chains_close_values_and_reports_the_median() {
        let c = cluster(&[10.0, 12.0, 14.0, 40.0, 100.0, 101.0], 3.0);
        assert_eq!(c[0], (3, 12.0));
        assert_eq!(c[2], (3, 12.0));
        assert_eq!(c[3], (1, 40.0));
        assert_eq!(c[4], (2, 101.0)); // the upper of the two middle values
    }
}
