//! Post-processing of recognized text.

fn is_han_or_kana_or_hangul(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x9FFF | 0xAC00..=0xD7AF)
}

/// Full-width punctuation to its ASCII form, but only on lines without any Chinese, Japanese or
/// Korean letters. The model often reads a code comma as "，"; on a line of real Chinese text the
/// full-width marks are correct and are left alone.
pub fn ascii_punctuation(text: &str) -> String {
    if text.chars().any(is_han_or_kana_or_hangul) {
        return text.to_string();
    }
    text.chars()
        .map(|c| match c {
            '，' => ',',
            '。' => '.',
            '：' => ':',
            '；' => ';',
            '！' => '!',
            '？' => '?',
            '（' => '(',
            '）' => ')',
            '［' => '[',
            '］' => ']',
            '｛' => '{',
            '｝' => '}',
            '／' => '/',
            '＼' => '\\',
            '｜' => '|',
            '＜' => '<',
            '＞' => '>',
            '＝' => '=',
            '＋' => '+',
            '＊' => '*',
            '＆' => '&',
            '％' => '%',
            '＃' => '#',
            '＠' => '@',
            '～' => '~',
            c => c,
        })
        .collect()
}

/// Only structural code symbols: a lone `>` is far more often a menu's submenu arrow, and a lone `?`
/// or `-` is usually an icon or a divider.
const SYMBOLS: [char; 7] = ['{', '}', '[', ']', '(', ')', ';'];

/// A recognition that is just one bracket or semicolon. Such results get a lower
/// confidence (little context for the model) yet are usually right, and they matter in code.
pub fn is_lone_symbol(text: &str) -> bool {
    let t = text.trim();
    let mut it = t.chars();
    match (it.next(), it.next()) {
        (Some(c), None) => SYMBOLS.contains(&c),
        _ => false,
    }
}

/// What the engine emits instead of text for a picture (a menu icon): the placeholder character.
pub const ICON: &str = "\u{25A2}";

/// A rejected reading that still looks like real text (a line number the keep rules dropped as a
/// lone character): such a region is not a picture.
pub fn reads_as_text(text: &str, score: f32) -> bool {
    let t = text.trim();
    score >= 0.85 && !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Is the rejected region `r` (x0, y0, x1, y1) a picture standing next to a line of text: roughly
/// as big as a glyph, on the row of a label that is within three text heights of it (to its left,
/// a menu icon, or to its right, a submenu arrow)?
pub fn icon_like(r: (f32, f32, f32, f32), typ: f32, labels: &[RowItem]) -> bool {
    let (w, h) = (r.2 - r.0, r.3 - r.1);
    if w < 0.35 * typ || h < 0.35 * typ || w > 2.0 * typ || h > 1.6 * typ {
        return false;
    }
    let cy = (r.1 + r.3) / 2.0;
    // a character between two pieces of text on the same row belongs to the line (a `/` between
    // words), it is no picture at the edge of a row
    let near = |l: &RowItem, left: bool| {
        let ly = (l.y0 + l.y1) / 2.0;
        (cy - ly).abs() <= 0.6 * typ && if left { r.0 - l.x1 } else { l.x0 - r.2 } >= -0.2 * typ && if left { r.0 - l.x1 } else { l.x0 - r.2 } <= 1.5 * typ
    };
    if labels.iter().any(|l| near(l, true)) && labels.iter().any(|l| near(l, false)) {
        return false;
    }
    labels.iter().any(|l| {
        let ly = (l.y0 + l.y1) / 2.0;
        let long = l.text.chars().filter(|c| !c.is_whitespace()).count() >= 3;
        let gap = if l.x0 >= r.2 - 0.2 * typ { l.x0 - r.2 } else if r.0 >= l.x1 - 0.2 * typ { r.0 - l.x1 } else { f32::INFINITY };
        long && (cy - ly).abs() <= 0.6 * typ && gap <= 3.0 * typ
    })
}

/// One recognized box, for judging what a lone symbol next to other text is.
pub struct RowItem<'a> {
    pub x0: f32,
    pub x1: f32,
    pub y0: f32,
    pub y1: f32,
    pub text: &'a str,
}

/// How far to the right of a text label (in heights of the symbol) a symbol must be to count as a
/// UI element. Measured: a submenu arrow sits about 3.7 heights after the end of its label; the
/// `}` of `} else {` is at the start of its row or within a character of its neighbour.
const UI_GAP: f32 = 2.5;

/// Is item `i` a symbol standing far to the right of a text label on the same row, like the
/// submenu arrow of a menu entry? Digit-only boxes (a gutter's line numbers) do not count as
/// labels: they sit beside every code line.
pub fn beside_label(items: &[RowItem], i: usize) -> bool {
    let me = &items[i];
    let own = me.y1 - me.y0;
    items.iter().enumerate().any(|(j, o)| {
        let t = o.text.trim();
        let line_number = !t.is_empty() && t.chars().all(|c| c.is_ascii_digit());
        let same_row = me.y1.min(o.y1) - me.y0.max(o.y0) > 0.5 * own.min(o.y1 - o.y0);
        j != i && !t.is_empty() && !line_number && same_row && me.x0 - o.x1 >= UI_GAP * own
    })
}

/// Whether a recognized line is kept.
///
/// - Normal text: `text_score` (0.5).
/// - A single character is shaky evidence: menu icons come out as `品`, `☆`, `C` (mostly with low
///   scores, a few at 0.9+), so it must reach `single_char_score`.
/// - Exception: a lone `{ } [ ] ( ) ;` is code, and only needs `lone_symbol_score`, unless it is a
///   UI element (`ui_symbol`: far right of a text label, like a submenu arrow that reads as `)`),
///   which is dropped whatever its score.
pub fn keep_result(text: &str, score: f32, ui_symbol: bool, text_score: f32, lone_symbol_score: f32, single_char_score: f32) -> bool {
    let t = text.trim();
    // no letter or digit, but a non-ASCII symbol (`□`, `□$`, `☆`): an icon, not text
    if !t.is_empty() && !t.chars().any(char::is_alphanumeric) && !t.is_ascii() {
        return false;
    }
    match t.chars().count() {
        0 => false,
        1 if is_lone_symbol(t) => !ui_symbol && score >= lone_symbol_score,
        // a symbol that is no letter or digit (`☆`, `□`, `+`) is an icon, however sure the model is
        1 => t.chars().all(char::is_alphanumeric) && score >= single_char_score,
        _ => score >= text_score,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_punctuation_becomes_ascii() {
        assert_eq!(ascii_punctuation("device.ResizeBuffers(width， height, log)；"), "device.ResizeBuffers(width, height, log);");
        assert_eq!(ascii_punctuation("Draw(device，dpi，log);"), "Draw(device,dpi,log);");
        assert_eq!(ascii_punctuation("run-en.bat／run-zh.bat"), "run-en.bat/run-zh.bat");
    }

    #[test]
    fn chinese_lines_keep_their_full_width_punctuation() {
        let s = "图像像素/逻辑像素，默认2（golden为2×）；";
        assert_eq!(ascii_punctuation(s), s);
        assert_eq!(ascii_punctuation("原因：引擎把标点切成小框。"), "原因：引擎把标点切成小框。");
    }

    #[test]
    fn japanese_and_korean_lines_are_left_alone_too() {
        assert_eq!(ascii_punctuation("これは、テストです。"), "これは、テストです。");
        assert_eq!(ascii_punctuation("안녕하세요，세계"), "안녕하세요，세계");
    }

    #[test]
    fn plain_ascii_is_unchanged() {
        assert_eq!(ascii_punctuation("let x = 1;"), "let x = 1;");
    }

    #[test]
    fn lone_symbols_are_recognized() {
        for s in ["}", "{", " ] ", "(", ")", "[", ";"] {
            assert!(is_lone_symbol(s), "{s:?}");
        }
        // arrows, dividers and icons that the model reads as punctuation must not qualify
        for s in [">", "<", "|", "-", "?", ".", "", "a", "1", "{}", "--", "ab", "中"] {
            assert!(!is_lone_symbol(s), "{s:?}");
        }
    }

    fn item<'a>(x0: f32, x1: f32, y0: f32, y1: f32, text: &'a str) -> RowItem<'a> {
        RowItem { x0, x1, y0, y1, text }
    }

    #[test]
    fn a_submenu_arrow_far_right_of_its_label_is_a_ui_symbol() {
        // measured: label "Bookmarks and lists" ends at x=236, its arrow is at 303-315, 14 px tall
        let items = [item(56.0, 236.0, 250.0, 268.0, "Bookmarks and lists"), item(303.0, 315.0, 253.0, 267.0, ")")];
        assert!(beside_label(&items, 1));
    }

    #[test]
    fn a_closing_brace_before_else_is_not_a_ui_symbol() {
        // "} else {" split into two boxes: the brace is first on its row, with a short gap to the next box
        let items = [item(6.0, 16.0, 49.0, 63.0, "}"), item(24.0, 90.0, 47.0, 65.0, "else {")];
        assert!(!beside_label(&items, 0));
    }

    #[test]
    fn a_brace_just_after_a_condition_is_not_a_ui_symbol() {
        // K&R style, split into two boxes with a one-character gap
        let items = [item(10.0, 120.0, 10.0, 30.0, "if (x == 1)"), item(128.0, 138.0, 12.0, 28.0, "{")];
        assert!(!beside_label(&items, 1));
    }

    #[test]
    fn a_closing_brace_beside_a_line_number_is_not_a_ui_symbol() {
        // the code image: "10", "11" are the gutter's numbers on the rows of the braces
        let items = [item(30.0, 55.0, 300.0, 326.0, "10"), item(120.0, 130.0, 305.0, 325.0, "}")];
        assert!(!beside_label(&items, 1));
    }

    #[test]
    fn neighbours_on_other_rows_do_not_count() {
        let items = [item(10.0, 90.0, 10.0, 30.0, "fn main()"), item(300.0, 310.0, 40.0, 56.0, ")")];
        assert!(!beside_label(&items, 1));
    }

    #[test]
    fn a_lone_symbol_alone_is_not_a_ui_symbol() {
        assert!(!beside_label(&[item(0.0, 10.0, 0.0, 10.0, "}")], 0));
    }

    // numbers below were measured on a Chrome menu (see docs/design.md, section 25)
    const T: f32 = 0.5;
    const L: f32 = 0.3;
    const S: f32 = 0.95;

    #[test]
    fn ordinary_text_needs_the_normal_score() {
        assert!(keep_result("Settings", 0.97, false, T, L, S));
        assert!(!keep_result("Setings", 0.42, false, T, L, S));
        assert!(!keep_result("   ", 0.99, true, T, L, S));
        assert!(!keep_result("", 0.99, true, T, L, S));
    }

    #[test]
    fn menu_icons_read_as_single_characters_are_dropped() {
        // (text, score) as measured: letters and kanji by score, pure symbols whatever the score
        for (t, score) in [("□", 0.77), ("C", 0.44), ("☆", 0.99), ("品", 0.90), ("回", 0.62), ("5", 0.67), ("中", 0.68), ("+", 0.90), ("$", 0.9)] {
            assert!(!keep_result(t, score, false, T, L, S), "{t} {score}");
        }
    }

    #[test]
    fn a_two_character_icon_is_dropped_too() {
        assert!(!keep_result("□$", 0.9, false, T, L, S)); // "Cast, save, and share" in Chrome
        assert!(!keep_result("①", 0.9, false, T, L, S));
        // plain ASCII punctuation lines are code, not icons
        assert!(keep_result(");", 0.9, false, T, L, S));
        assert!(keep_result("});", 0.8, false, T, L, S));
    }

    #[test]
    fn a_clean_single_character_is_kept() {
        assert!(keep_result("是", 0.98, true, T, L, S));
        assert!(keep_result("7", 0.97, false, T, L, S));
    }

    #[test]
    fn a_lone_brace_on_its_own_line_is_kept_even_with_a_low_score() {
        assert!(keep_result("}", 0.44, false, T, L, S)); // the closing brace of the C# sample
        assert!(keep_result("{", 0.80, false, T, L, S));
        assert!(keep_result(";", 0.35, false, T, L, S));
        assert!(!keep_result("}", 0.20, false, T, L, S)); // too unsure even for a code symbol
    }

    #[test]
    fn a_ui_symbol_is_dropped_whatever_its_score() {
        // the submenu arrow of a menu row, read as ")" at 0.33 or even 0.9
        assert!(!keep_result(")", 0.33, true, T, L, S));
        assert!(!keep_result(")", 0.90, true, T, L, S));
    }

    #[test]
    fn a_character_between_two_words_is_no_icon() {
        let left = RowItem { x0: 10.0, x1: 100.0, y0: 10.0, y1: 28.0, text: "outer 24" };
        let right = RowItem { x0: 115.0, x1: 200.0, y0: 10.0, y1: 28.0, text: "inner 18." };
        let slash = (103.0, 12.0, 112.0, 28.0);
        assert!(!icon_like(slash, 18.0, &[left, right]));
        // the same glyph at the start of a row, left of a label, is one
        let label = RowItem { x0: 52.0, x1: 200.0, y0: 10.0, y1: 28.0, text: "New window" };
        assert!(icon_like((20.0, 10.0, 40.0, 28.0), 18.0, &[label]));
    }
}
