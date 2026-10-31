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
}
