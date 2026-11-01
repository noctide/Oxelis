//! Small text helpers shared by the modules: character cells and script detection.

/// The placeholder the OCR step puts where a picture (a menu icon) was.
pub const ICON: char = '\u{25A2}';

/// Wide characters (CJK, full-width forms, the icon placeholder) take two cells of the text grid.
pub fn is_wide(c: char) -> bool {
    (c as u32) >= 0x2E80 || c == ICON
}

pub fn cells(s: &str) -> usize {
    s.chars().map(|c| if is_wide(c) { 2 } else { 1 }).sum()
}

/// The longest prefix of `s` that fits into `n` cells.
pub fn take_cells(s: &str, n: usize) -> &str {
    let mut used = 0;
    for (i, c) in s.char_indices() {
        let w = if is_wide(c) { 2 } else { 1 };
        if used + w > n {
            return &s[..i];
        }
        used += w;
    }
    s
}

/// Share of the letters of `s` that are CJK (0 when there are no letters).
pub fn cjk_ratio(s: &str) -> f32 {
    let (mut cjk, mut letters) = (0u32, 0u32);
    for c in s.chars() {
        if c == ICON {
            continue;
        }
        if (c as u32) >= 0x2E80 && c.is_alphanumeric() {
            cjk += 1;
            letters += 1;
        } else if c.is_alphabetic() {
            letters += 1;
        }
    }
    if letters == 0 {
        0.0
    } else {
        cjk as f32 / letters as f32
    }
}

/// Does the text already look like it is written in the target language? Only the languages
/// where this is cheap to tell from the script are judged; anything else is translated.
pub fn already_in(text: &str, target: &str) -> bool {
    let ratio = cjk_ratio(text);
    let t = target.to_ascii_lowercase();
    if t.starts_with("zh") || t.starts_with("ja") || t.starts_with("ko") {
        // also a line that carries its own translation ("English / 中文"): a few CJK letters are enough
        let cjk = text.chars().filter(|c| (*c as u32) >= 0x2E80 && c.is_alphanumeric()).count();
        ratio >= 0.3 || (cjk >= 4 && ratio >= 0.15) || longest_cjk_run(text) >= 6
    } else if t.starts_with("en") {
        ratio < 0.02 && text.chars().filter(|c| c.is_ascii_alphabetic()).count() >= 3 && looks_english(text)
    } else {
        false
    }
}

/// The longest stretch of consecutive CJK characters (punctuation of the same stretch included).
pub fn longest_cjk_run(s: &str) -> usize {
    let (mut best, mut cur) = (0, 0);
    for c in s.chars() {
        if (c as u32) >= 0x2E80 && c != ICON {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

/// A rough test for English: mostly ASCII letters and at least one common English word.
fn looks_english(text: &str) -> bool {
    const COMMON: [&str; 16] = ["the", "and", "of", "to", "is", "in", "for", "with", "on", "that", "this", "are", "you", "it", "a", "be"];
    text.split(|c: char| !c.is_ascii_alphabetic()).any(|w| COMMON.contains(&w.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_count_wide_characters_twice() {
        assert_eq!(cells("ab"), 2);
        assert_eq!(cells("贴图ab"), 6);
        assert_eq!(cells("\u{25A2}x"), 3);
    }

    #[test]
    fn take_cells_never_splits_a_wide_character() {
        assert_eq!(take_cells("贴图支持", 5), "贴图");
        assert_eq!(take_cells("abc", 2), "ab");
        assert_eq!(take_cells("abc", 9), "abc");
    }

    #[test]
    fn text_in_the_target_script_is_recognized() {
        assert!(already_in("支持滚动区域截图", "zh-CN"));
        assert!(!already_in("Pin a live view of a window", "zh-CN"));
        assert!(already_in("Pin a live view of a window", "en"));
        assert!(!already_in("支持滚动区域截图", "en"));
        assert!(!already_in("Hallo Welt", "fr"));
        // an English line followed by its own Chinese translation
        assert!(already_in("Pin a live view of a window, and manage multiple pinned images together. / 支持滚动区域截图，并可批量管理贴图。", "zh-CN"));
        // a long English line whose Chinese half is short next to it
        assert!(already_in("Translate into Hindi, Thai, and Vietnamese; enjoy clearer tooltips and more reliable capture, recording controls, and updates. / 翻译新增印地语、泰语和越南语", "zh-CN"));
        // a single Chinese word inside an English sentence does not make it Chinese
        assert!(!already_in("Open the 设置 page and press the button to continue with the rest", "zh-CN"));
    }
}
